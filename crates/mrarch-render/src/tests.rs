use crate::{
    clip_bodies_for_render, clip_segment_near_plane_f32, clip_segment_near_plane_f64, render_png,
    render_png_with_dims, render_svg, CameraState, RenderError, RenderOptions, StylePalette,
};
use glam::{DVec4, Vec4};
use mrarch_core::{
    BodyMesh, CameraPreset, CoreError, EdgeKind, ElementCategory, FeatureEdge, NprStyle,
    SectionPlane, Vec3d,
};
use std::collections::HashSet;

fn sample_pavilion_meshes() -> Vec<BodyMesh> {
    vec![
        // Floor slab
        BodyMesh::from_box(
            1,
            "Floor Slab",
            ElementCategory::Slab,
            [225, 220, 212, 255],
            Vec3d::new(0.0, 0.0, -200.0),
            Vec3d::new(6000.0, 4500.0, 0.0),
        ),
        // South wall
        BodyMesh::from_box(
            2,
            "South Wall",
            ElementCategory::Wall,
            [236, 232, 224, 255],
            Vec3d::new(0.0, 0.0, 0.0),
            Vec3d::new(6000.0, 240.0, 3300.0),
        ),
        // West wall
        BodyMesh::from_box(
            3,
            "West Wall",
            ElementCategory::Wall,
            [236, 232, 224, 255],
            Vec3d::new(0.0, 240.0, 0.0),
            Vec3d::new(240.0, 4500.0, 3300.0),
        ),
        // North wall
        BodyMesh::from_box(
            4,
            "North Wall",
            ElementCategory::Wall,
            [236, 232, 224, 255],
            Vec3d::new(240.0, 4260.0, 0.0),
            Vec3d::new(6000.0, 4500.0, 3300.0),
        ),
        // East glazing curtain wall
        BodyMesh::from_box(
            5,
            "East Glazing",
            ElementCategory::Glazing,
            [180, 212, 232, 160],
            Vec3d::new(5880.0, 600.0, 400.0),
            Vec3d::new(5960.0, 3900.0, 2900.0),
        ),
        // Timber roof canopy with generous overhang
        BodyMesh::from_box(
            6,
            "Timber Roof",
            ElementCategory::Roof,
            [201, 167, 125, 255],
            Vec3d::new(-800.0, -800.0, 3300.0),
            Vec3d::new(6800.0, 5300.0, 3600.0),
        ),
    ]
}

#[test]
fn png_alignment_exact_padded_square_and_invalid_rejected() {
    let bodies = sample_pavilion_meshes();

    // Exact landscape 1024x768
    let opts_exact = RenderOptions {
        width: 1024,
        height: 768,
        ..Default::default()
    };
    let (dims, png) = render_png_with_dims(&bodies, &opts_exact).unwrap();
    assert_eq!((dims.canvas_w, dims.canvas_h), (1024, 768));
    assert_eq!((dims.content_x, dims.content_y), (0, 0));
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!((img.width(), img.height()), (1024, 768));
    assert_eq!(img.width() % 64, 0);
    assert_eq!(img.height() % 64, 0);

    // Non-multiple 1000x750 -> padded to 1024x768 with centered viewport & paper border
    let opts_padded = RenderOptions {
        width: 1000,
        height: 750,
        style: NprStyle::TechnicalPen,
        ..Default::default()
    };
    let (dims_p, png_p) = render_png_with_dims(&bodies, &opts_padded).unwrap();
    assert_eq!((dims_p.canvas_w, dims_p.canvas_h), (1024, 768));
    assert_eq!((dims_p.content_x, dims_p.content_y), (12, 9));
    let img_p = image::load_from_memory(&png_p).unwrap().to_rgba8();
    assert_eq!((img_p.width(), img_p.height()), (1024, 768));
    let corner = img_p.get_pixel(0, 0);
    let bg = StylePalette::for_style(NprStyle::TechnicalPen).background;
    assert_eq!([corner[0], corner[1], corner[2]], bg);

    // Square 768x768
    let png_sq = render_png(&bodies, &RenderOptions::square(NprStyle::ClayStudio)).unwrap();
    let img_sq = image::load_from_memory(&png_sq).unwrap();
    assert_eq!((img_sq.width(), img_sq.height()), (768, 768));

    // Zero & overflow dimensions rejected
    let zero_err = render_png(
        &bodies,
        &RenderOptions {
            width: 0,
            height: 768,
            ..Default::default()
        },
    );
    assert!(matches!(
        zero_err,
        Err(RenderError::Core(CoreError::InvalidDimensions { .. }))
    ));

    let big_err = render_png(
        &bodies,
        &RenderOptions {
            width: 5000,
            height: 768,
            ..Default::default()
        },
    );
    assert!(matches!(
        big_err,
        Err(RenderError::Core(CoreError::InvalidDimensions { .. }))
    ));
}

#[test]
fn all_four_npr_styles_decode_with_distinct_histograms() {
    let bodies = sample_pavilion_meshes();
    let mut signatures: Vec<(NprStyle, [f64; 3], usize)> = Vec::new();

    for &style in NprStyle::all() {
        let opts = RenderOptions {
            width: 512,
            height: 384,
            style,
            ..Default::default()
        };
        let bytes = render_png(&bodies, &opts).unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (512, 384));

        let mut sum = [0.0_f64; 3];
        let mut unique: HashSet<[u8; 3]> = HashSet::new();
        for p in img.pixels() {
            sum[0] += f64::from(p[0]);
            sum[1] += f64::from(p[1]);
            sum[2] += f64::from(p[2]);
            unique.insert([p[0] / 4, p[1] / 4, p[2] / 4]);
        }
        let n = (img.width() * img.height()) as f64;
        let mean = [sum[0] / n, sum[1] / n, sum[2] / n];
        assert!(
            unique.len() > 15,
            "Style {style:?} produced nearly uniform image ({} buckets)",
            unique.len()
        );
        signatures.push((style, mean, unique.len()));
    }

    // Blueprint must be blue-dominant; paper styles must be bright
    let bp = signatures
        .iter()
        .find(|(s, _, _)| *s == NprStyle::Blueprint)
        .unwrap()
        .1;
    assert!(
        bp[2] > bp[0] + 25.0,
        "Blueprint should be blue-dominant, got RGB {bp:?}"
    );

    // Every pair of styles must have measurably distinct mean RGB histograms
    for i in 0..signatures.len() {
        for j in (i + 1)..signatures.len() {
            let a = signatures[i].1;
            let b = signatures[j].1;
            let dist = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2))
                .sqrt();
            assert!(
                dist > 5.0,
                "Styles {:?} and {:?} are too similar (mean RGB dist = {dist:.2})",
                signatures[i].0,
                signatures[j].0
            );
        }
    }
}

#[test]
fn section_plane_produces_poche_caps_and_clips_roof_shadow() {
    // Wall box (0..4000, 0..3000, 0..3000) + huge overhanging roof at z=3200..3500
    // spanning (-5000..9000, -5000..8000) that would cast a giant shadow if unclipped!
    let bodies = vec![
        BodyMesh::from_box(
            1,
            "Core Wall",
            ElementCategory::Wall,
            [232, 228, 220, 255],
            Vec3d::new(0.0, 0.0, 0.0),
            Vec3d::new(1200.0, 4000.0, 3000.0),
        ),
        BodyMesh::from_box(
            2,
            "Giant Roof",
            ElementCategory::Roof,
            [200, 170, 130, 255],
            Vec3d::new(-6000.0, -6000.0, 3200.0),
            Vec3d::new(10_000.0, 10_000.0, 3500.0),
        ),
    ];

    let section = SectionPlane {
        enabled: true,
        origin: Vec3d::new(0.0, 0.0, 1500.0),
        normal: Vec3d::Z,
        poche_rgb: [190, 36, 36], // Crimson Poché for clear pixel verification
    };

    let clipped = clip_bodies_for_render(&bodies, &section);
    assert!(
        !clipped.poche_triangles.is_empty(),
        "Expected watertight earcutr Poché cap triangles"
    );
    assert!(
        clipped
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::SectionCut),
        "Expected bold SectionCut outline edges"
    );
    // All shadow caster vertices must respect z <= 1500 (giant roof at z=3200..3500 is completely clipped!)
    for tri in &clipped.shadow_triangles {
        for v in tri {
            assert!(
                v.z <= 1500.1,
                "Shadow caster above section plane leaked: z = {}",
                v.z
            );
        }
    }

    let opts = RenderOptions {
        width: 512,
        height: 512,
        style: NprStyle::TechnicalPen,
        camera: CameraPreset::TopPlan,
        section,
        show_grid: false,
        show_shadows: true,
        show_title_block: false,
        ..Default::default()
    };
    let png = render_png(&bodies, &opts).unwrap();
    let img = image::load_from_memory(&png).unwrap().to_rgba8();

    let crimson_pixels = img
        .pixels()
        .filter(|p| p[0] > 160 && p[1] < 70 && p[2] < 70)
        .count();
    assert!(
        crimson_pixels > 200,
        "Expected crimson Poché pixels in Z-Cut Plan, found {crimson_pixels}"
    );
}

#[test]
fn internal_contact_faces_are_skipped_by_section_clipper() {
    let mut wall = BodyMesh::from_box(
        1,
        "Mitered Wall",
        ElementCategory::Wall,
        [232, 228, 220, 255],
        Vec3d::ZERO,
        Vec3d::new(3000.0, 240.0, 3000.0),
    );
    assert_eq!(wall.faces.len(), 6);
    wall.faces[4].internal_contact = true; // East miter face concealed

    let scene = clip_bodies_for_render(&[wall], &SectionPlane::default());
    // 5 visible quad faces * 2 triangles = 10 triangles (concealed miter face skipped!)
    assert_eq!(scene.triangles.len(), 10);
}

#[test]
fn layered_svg_is_valid_across_all_four_styles_with_required_groups() {
    let bodies = sample_pavilion_meshes();
    let section = SectionPlane {
        enabled: true,
        origin: Vec3d::new(0.0, 0.0, 1500.0),
        normal: Vec3d::Z,
        poche_rgb: [42, 42, 44],
    };

    for &style in NprStyle::all() {
        let opts = RenderOptions {
            width: 1024,
            height: 768,
            style,
            section,
            ..Default::default()
        };
        let svg = render_svg(&bodies, &opts).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains(r#"viewBox="0 0 1024 768""#));
        assert!(svg.contains(r#"width="100%""#));
        for group in [
            r#"<g id="background""#,
            r#"<g id="grid""#,
            r#"<g id="shadow""#,
            r#"<g id="surfaces""#,
            r#"<g id="poche-cut""#,
            r#"<g id="creases""#,
            r#"<g id="silhouettes""#,
            r#"<g id="annotations""#,
        ] {
            assert!(
                svg.contains(group),
                "SVG for {style:?} missing required layer {group}"
            );
        }
        assert!(svg.contains("<polygon "));
        assert!(svg.contains("<line "));
        assert!(svg.trim_end().ends_with("</svg>"));
    }
}

#[test]
fn floating_origin_camera_relative_math_preserves_1mm_gap_at_50km() {
    let far = Vec3d::new(50_000_000.0, 50_000_000.0, 0.0); // 50 km from world zero
    let p1 = far + Vec3d::new(1000.0, 500.0, 0.0);
    let p2 = far + Vec3d::new(1001.0, 500.0, 0.0); // exact 1 mm gap!

    // Confirm raw f32 world coords would lose the 1 mm gap (demonstrating why floating origin matters)
    assert_eq!(p1.x as f32, p2.x as f32);

    let cam = CameraState {
        eye: far + Vec3d::new(3000.0, -3000.0, 2500.0),
        target: far + Vec3d::new(1000.0, 500.0, 0.0),
        up_hint: Vec3d::Z,
        fov_deg: 35.0,
        orthographic: false,
        ortho_half_height: 2000.0,
        near: 50.0,
        far: 100_000.0,
    };
    let frame = cam.build_frame(4.0 / 3.0, Some(far));

    // Exact f64 camera-space distance R*(p - origin) - R*(eye - origin)
    let c1 = frame.world_to_camera_f64(p1);
    let c2 = frame.world_to_camera_f64(p2);
    assert!(((c2 - c1).length() - 1.0).abs() < 1e-9);

    // Packed f32 relative coordinates & f32 GPU clip-space projection preserve the 1 mm gap!
    let r1 = frame.world_to_relative_f32(p1);
    let r2 = frame.world_to_relative_f32(p2);
    assert!(((r2 - r1).length() - 1.0).abs() < 1e-4);

    let clip1 = frame.world_to_clip_f32(p1);
    let clip2 = frame.world_to_clip_f32(p2);
    let ndc1 = clip1.truncate() / clip1.w;
    let ndc2 = clip2.truncate() / clip2.w;
    assert!(
        (ndc2 - ndc1).length() > 1e-5,
        "1 mm gap at 50 km collapsed in f32 clip space"
    );
}

#[test]
fn near_plane_segment_clipping_produces_finite_endpoints_without_streaks() {
    // Segment crossing from behind eye (w = -500) to in front (w = +1000)
    let a = DVec4::new(-200.0, 100.0, -800.0, -500.0);
    let b = DVec4::new(400.0, 200.0, 600.0, 1000.0);
    let (ca, cb) = clip_segment_near_plane_f64(a, b, 1e-3).expect("crossing segment kept");
    assert!(ca.w >= 1e-3 && cb.w >= 1e-3);
    assert!(ca.z + ca.w >= -1e-6 && cb.z + cb.w >= -1e-6);
    let ndc_a = ca.truncate() / ca.w;
    let ndc_b = cb.truncate() / cb.w;
    assert!(ndc_a.is_finite() && ndc_b.is_finite());

    // f32 companion matches
    let (fa, fb) = clip_segment_near_plane_f32(
        Vec4::new(-200.0, 100.0, -800.0, -500.0),
        Vec4::new(400.0, 200.0, 600.0, 1000.0),
        1e-3,
    )
    .expect("f32 crossing segment kept");
    assert!(fa.w >= 1e-3 && fb.w >= 1e-3);
    assert!((fa.truncate() / fa.w).is_finite());
    assert!((fb.truncate() / fb.w).is_finite());

    // Segment completely behind near plane is discarded cleanly
    let behind_a = DVec4::new(10.0, 10.0, -50.0, -20.0);
    let behind_b = DVec4::new(20.0, 20.0, -90.0, -40.0);
    assert!(clip_segment_near_plane_f64(behind_a, behind_b, 1e-3).is_none());
}

#[test]
fn camera_guards_singular_view_dir_and_top_plan_vertical_up() {
    let singular = CameraState::from_preset(
        CameraPreset::Custom {
            eye: Vec3d::new(100.0, 200.0, 300.0),
            target: Vec3d::new(100.0, 200.0, 300.0),
            fov_deg: f64::NAN,
            orthographic: false,
        },
        None,
        0.0,
    );
    let frame = singular.build_frame(0.0, None);
    assert!(frame.vp_rel_f64.is_finite());
    assert!(frame.vp_rel_f32.is_finite());
    assert!((frame.right.dot(frame.up)).abs() < 1e-9);
    assert!((frame.right.cross(frame.up) + frame.forward).length() < 1e-9);

    let top = CameraState::from_preset(CameraPreset::TopPlan, None, 1.0);
    let top_frame = top.build_frame(1.0, None);
    assert!(top_frame.vp_rel_f64.is_finite());
    assert!((top_frame.right.dot(top_frame.up)).abs() < 1e-9);
    assert!((top_frame.right.cross(top_frame.up) + top_frame.forward).length() < 1e-9);
}

#[test]
fn camera_orbit_pan_zoom_keep_valid_orthonormal_frame() {
    let mut cam = CameraState::from_preset(CameraPreset::SectionPerspective, None, 16.0 / 9.0);
    let orig_eye = cam.eye;
    cam.orbit(0.45, 0.2);
    assert_ne!(cam.eye, orig_eye);
    cam.pan(80.0, -40.0, 768.0);
    cam.zoom(0.75);
    let frame = cam.build_frame(16.0 / 9.0, None);
    assert!(frame.vp_rel_f64.is_finite());
    assert!((frame.eye - frame.target).length() > 100.0);
}

#[test]
fn hidden_edge_behind_opaque_wall_does_not_bleed_through() {
    // Large front opaque wall at y = 0..200 spanning x = -2000..2000, z = 0..3000
    let front_wall = BodyMesh::from_box(
        1,
        "Front Wall",
        ElementCategory::Wall,
        [240, 238, 234, 255],
        Vec3d::new(-2000.0, 0.0, 0.0),
        Vec3d::new(2000.0, 200.0, 3000.0),
    );
    // Hidden back element with bold SectionCut edge far behind at y = 2500
    let mut back_marker = BodyMesh::from_box(
        2,
        "Hidden Back Marker",
        ElementCategory::Wall,
        [20, 20, 20, 255],
        Vec3d::new(-500.0, 2500.0, 500.0),
        Vec3d::new(500.0, 2700.0, 2500.0),
    );
    back_marker.edges.push(FeatureEdge {
        a: Vec3d::new(0.0, 2500.0, 500.0),
        b: Vec3d::new(0.0, 2500.0, 2500.0),
        kind: EdgeKind::SectionCut,
        normal_a: None,
        normal_b: None,
    });

    let opts = RenderOptions {
        width: 256,
        height: 256,
        style: NprStyle::TechnicalPen,
        camera: CameraPreset::SouthElevation,
        section: SectionPlane::default(),
        show_grid: false,
        show_shadows: false,
        show_title_block: false,
        ..Default::default()
    };
    let png = render_png(&[front_wall, back_marker], &opts).unwrap();
    let img = image::load_from_memory(&png).unwrap().to_rgba8();

    // Center pixel lies squarely on the front wall directly in front of the hidden back line
    let center = img.get_pixel(128, 128);
    assert!(
        center[0] > 180 && center[1] > 180 && center[2] > 180,
        "Hidden line bled through opaque front wall! Center pixel = {:?}",
        center
    );
}
