use crate::raster::pick_nice_scale_bar;
use crate::svg::xml_escape;
use crate::{
    clip_bodies_for_render, clip_segment_near_plane_f32, clip_segment_near_plane_f64,
    clip_triangle_near_plane_with_attr_f64, render_png, render_png_with_dims,
    render_quad_viewport_png, render_sheet_preview_png, render_sheet_preview_png_with_dims,
    render_svg, CameraState, QuadViewportOptions, RenderError, RenderOptions, SheetPreviewOptions,
    StylePalette, DEFAULT_SHEET_HEIGHT, DEFAULT_SHEET_WIDTH,
};
use glam::{DVec4, Vec4};
use mrarch_core::{
    BimElement, BodyMesh, CameraPreset, CoreError, Document, EdgeKind, ElementCategory,
    FeatureEdge, NprStyle, Op, OpeningKind, RoofKind, SectionPlane, Vec2d, Vec3d,
    WallJustification,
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
            let dist =
                ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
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
        clipped.edges.iter().any(|e| e.kind == EdgeKind::SectionCut),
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

#[test]
fn internal_contact_miter_wall_closes_poche_cap_without_internal_seam() {
    let mut wall = BodyMesh::from_box(
        1,
        "Mitered Wall",
        ElementCategory::Wall,
        [232, 228, 220, 255],
        Vec3d::ZERO,
        Vec3d::new(3000.0, 240.0, 3000.0),
    );
    wall.faces[4].internal_contact = true; // East miter face (x = 3000)

    let section = SectionPlane {
        enabled: true,
        origin: Vec3d::new(0.0, 0.0, 1500.0),
        normal: Vec3d::Z,
        poche_rgb: [42, 42, 44],
    };
    let scene = clip_bodies_for_render(&[wall], &section);

    // Visible triangles must still exclude the internal contact face at x = 3000
    assert!(
        !scene
            .triangles
            .iter()
            .any(|t| t.v.iter().all(|p| (p.x - 3000.0).abs() < 1e-3)),
        "Internal contact face leaked into visible triangles"
    );

    // Poché cap must be closed with exact 3000 × 240 = 720,000 mm² area and +Z normal
    assert!(
        !scene.poche_triangles.is_empty(),
        "Mitered wall with internal_contact face lost its Poché cap"
    );
    let mut total_area = 0.0;
    for cap in &scene.poche_triangles {
        let cross = (cap.v[1] - cap.v[0]).cross(cap.v[2] - cap.v[0]);
        assert!(
            cross.z > 0.0,
            "Poché cap triangle winding should face +Z, got {:?}",
            cross
        );
        total_area += 0.5 * cross.length();
    }
    assert!(
        (total_area - 720_000.0).abs() < 1.0,
        "Expected 720,000 mm² Poché cap area, got {total_area}"
    );

    // Internal miter seam along x = 3000 must NOT emit a visible SectionCut edge
    let seam_edges = scene
        .edges
        .iter()
        .filter(|e| {
            e.kind == EdgeKind::SectionCut
                && (e.a.x - 3000.0).abs() < 1e-3
                && (e.b.x - 3000.0).abs() < 1e-3
        })
        .count();
    assert_eq!(seam_edges, 0, "Internal contact seam should not be drawn");

    // Exterior cut edges (x = 0, y = 0, y = 240) must remain present
    let visible_cut_edges = scene
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::SectionCut)
        .count();
    assert!(
        visible_cut_edges >= 3,
        "Expected >= 3 exterior SectionCut edges, got {visible_cut_edges}"
    );
}

#[test]
fn tight_perspective_and_close_ortho_hidden_edges_do_not_bleed_in_png_or_svg() {
    // Astra N4 exact perspective test: near=100, far=50100, front face 10000mm from eye,
    // hidden edge 10200mm from eye (Δdepth01 ≈ 0.00019647).
    let front_wall = BodyMesh::from_box(
        1,
        "Front Wall",
        ElementCategory::Wall,
        [240, 238, 234, 255],
        Vec3d::new(-2500.0, 0.0, 0.0),
        Vec3d::new(2500.0, 50.0, 3000.0),
    );
    let mut back_marker = BodyMesh::from_box(
        2,
        "Close Back Marker",
        ElementCategory::Wall,
        [15, 15, 15, 255],
        Vec3d::new(-800.0, 200.0, 300.0),
        Vec3d::new(800.0, 300.0, 2700.0),
    );
    back_marker.edges.push(FeatureEdge {
        a: Vec3d::new(0.0, 200.0, 300.0),
        b: Vec3d::new(0.0, 200.0, 2700.0),
        kind: EdgeKind::SectionCut,
        normal_a: None,
        normal_b: None,
    });

    let persp_cam = CameraState {
        eye: Vec3d::new(0.0, -10_000.0, 1500.0),
        target: Vec3d::new(0.0, 0.0, 1500.0),
        up_hint: Vec3d::Z,
        fov_deg: 38.0,
        orthographic: false,
        ortho_half_height: 2000.0,
        near: 100.0,
        far: 50_100.0,
    };

    let opts = RenderOptions {
        width: 256,
        height: 256,
        style: NprStyle::TechnicalPen,
        camera_state: Some(persp_cam),
        section: SectionPlane::default(),
        show_grid: false,
        show_shadows: false,
        show_title_block: false,
        ..Default::default()
    };

    let png_front_only = render_png(std::slice::from_ref(&front_wall), &opts).unwrap();
    let png_with_hidden = render_png(&[front_wall.clone(), back_marker.clone()], &opts).unwrap();
    let img_a = image::load_from_memory(&png_front_only).unwrap().to_rgba8();
    let img_b = image::load_from_memory(&png_with_hidden)
        .unwrap()
        .to_rgba8();

    // Central 64×64 region squarely on the opaque front wall must match pixel-for-pixel!
    for y in 96..160 {
        for x in 96..160 {
            assert_eq!(
                img_a.get_pixel(x, y),
                img_b.get_pixel(x, y),
                "Hidden edge 200mm behind wall bled through in perspective PNG at ({x}, {y})"
            );
        }
    }

    // Close-spaced orthographic PNG & SVG check (front wall occludes back marker 200mm behind)
    let ortho_cam = CameraState {
        eye: Vec3d::new(0.0, -10_000.0, 1500.0),
        target: Vec3d::new(0.0, 0.0, 1500.0),
        up_hint: Vec3d::Z,
        fov_deg: 35.0,
        orthographic: true,
        ortho_half_height: 1800.0,
        near: 100.0,
        far: 50_100.0,
    };
    let ortho_opts = RenderOptions {
        camera_state: Some(ortho_cam),
        ..opts
    };
    let ortho_a = image::load_from_memory(
        &render_png(std::slice::from_ref(&front_wall), &ortho_opts).unwrap(),
    )
    .unwrap()
    .to_rgba8();
    let ortho_b = image::load_from_memory(
        &render_png(&[front_wall.clone(), back_marker.clone()], &ortho_opts).unwrap(),
    )
    .unwrap()
    .to_rgba8();
    for y in 96..160 {
        for x in 96..160 {
            assert_eq!(
                ortho_a.get_pixel(x, y),
                ortho_b.get_pixel(x, y),
                "Hidden edge bled through in orthographic PNG at ({x}, {y})"
            );
        }
    }

    // SVG hidden-line occlusion: back marker's SectionCut edge at x=0 behind front wall must be omitted
    let svg = render_svg(&[front_wall, back_marker], &ortho_opts).unwrap();
    let poche_start = svg.find(r#"<g id="poche-cut""#).unwrap();
    let poche_end = svg[poche_start..].find("</g>").unwrap() + poche_start;
    assert!(
        !svg[poche_start..poche_end].contains("<line "),
        "Hidden SectionCut edge behind opaque wall leaked into SVG: {}",
        &svg[poche_start..poche_end]
    );
}

#[test]
fn svg_all_styles_and_control_chars_are_xml_well_formed_and_clipped() {
    let bodies = sample_pavilion_meshes();
    for &style in NprStyle::all() {
        let opts = RenderOptions {
            width: 1000,
            height: 750,
            style,
            title: "Pavilion <A&B> \"Test\"\x00\x07\x0B\x0C\x1F\u{FFFE}".into(),
            ..Default::default()
        };
        let svg = render_svg(&bodies, &opts).unwrap();

        // Must have AlignedDims content clipPath matching centered 1000×750 inside 1024×768
        assert!(svg.contains(
            r#"<clipPath id="content-clip"><rect x="12.0" y="9.0" width="1000.0" height="750.0"/></clipPath>"#
        ));
        assert!(svg.contains(r#"clip-path="url(#content-clip)""#));

        // Zero XML 1.0 illegal control characters
        for ch in svg.chars() {
            assert!(
                matches!(
                    ch,
                    '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}'
                    | '\u{10000}'..='\u{10FFFF}'
                ),
                "Illegal XML 1.0 character U+{:04X} found in SVG for {style:?}",
                ch as u32
            );
        }

        // Every '&' in the SVG must be a legal XML entity (catches Ink & Wash AO bare '&'!)
        let bytes = svg.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'&' {
                let tail = &svg[i..];
                assert!(
                    tail.starts_with("&amp;")
                        || tail.starts_with("&lt;")
                        || tail.starts_with("&gt;")
                        || tail.starts_with("&quot;")
                        || tail.starts_with("&apos;"),
                    "Unescaped '&' in SVG for {style:?}: {:?}",
                    &tail[..tail.len().min(24)]
                );
            }
        }

        if style == NprStyle::InkWashAo {
            assert!(svg.contains("Ink &amp; Wash AO"));
        }
    }

    // Direct xml_escape check
    assert_eq!(xml_escape("A\x00B&C<D>\x1F"), "AB&amp;C&lt;D&gt;");

    // Tiny viewport omits title block cleanly
    let tiny_svg = render_svg(
        &bodies,
        &RenderOptions {
            width: 128,
            height: 64,
            show_title_block: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!tiny_svg.contains("<text "));
}

#[test]
fn orthographic_zoom_is_preserved_in_png_and_svg_exports() {
    let bar = BodyMesh::from_box(
        1,
        "Test Bar",
        ElementCategory::Wall,
        [20, 20, 20, 255],
        Vec3d::new(-1000.0, 0.0, 0.0),
        Vec3d::new(1000.0, 200.0, 400.0),
    );
    let mut cam = CameraState::from_preset(CameraPreset::SouthElevation, bar.bbox(), 1.0);
    cam.ortho_half_height = 2400.0; // Entire 2000×400 bar fits inside 256×256 even after 2× zoom
    let opts_1x = RenderOptions {
        width: 256,
        height: 256,
        style: NprStyle::TechnicalPen,
        camera_state: Some(cam),
        show_grid: false,
        show_shadows: false,
        show_title_block: false,
        ..Default::default()
    };
    cam.zoom(0.5); // 2× zoom in -> ortho_half_height = 1200.0!
    let opts_2x = RenderOptions {
        camera_state: Some(cam),
        ..opts_1x.clone()
    };

    let bg = StylePalette::for_style(NprStyle::TechnicalPen).background;
    let count_non_bg = |png: &[u8]| -> usize {
        let img = image::load_from_memory(png).unwrap().to_rgba8();
        img.pixels()
            .filter(|p| {
                (i32::from(p[0]) - i32::from(bg[0])).abs() > 8
                    || (i32::from(p[1]) - i32::from(bg[1])).abs() > 8
            })
            .count()
    };

    let px_1x = count_non_bg(&render_png(std::slice::from_ref(&bar), &opts_1x).unwrap());
    let px_2x = count_non_bg(&render_png(std::slice::from_ref(&bar), &opts_2x).unwrap());
    assert!(
        px_2x > px_1x * 3,
        "2× orthographic zoom should ~4× projected area in PNG (1x={px_1x}, 2x={px_2x})"
    );

    let svg_1x = render_svg(std::slice::from_ref(&bar), &opts_1x).unwrap();
    let svg_2x = render_svg(&[bar], &opts_2x).unwrap();
    assert_ne!(svg_1x, svg_2x, "SVG export must reflect orthographic zoom");
}

#[test]
fn metric_scale_bar_is_exact_in_ortho_omitted_in_perspective_and_clipped_on_narrow_canvas() {
    // Astra N9 exact check: world_per_px = 2.0 mm/px -> 200 mm at EXACTLY 100 px (0% error!)
    let (mm, px, label) = pick_nice_scale_bar(2.0, 36.0, 120.0).expect("scale bar fits");
    assert!((mm - 200.0).abs() < 1e-6);
    assert_eq!(px, 100);
    assert_eq!(label, "200MM");
    assert!((f64::from(px) * 2.0 - mm).abs() < 1e-6);

    // Narrow padded canvas (300×240 -> 320×256, content_x=10, content_w=300) with long title
    let bodies = sample_pavilion_meshes();
    let narrow_opts = RenderOptions {
        width: 300,
        height: 240,
        style: NprStyle::TechnicalPen,
        camera: CameraPreset::IsometricNE,
        title: "VERY LONG ARCHITECTURAL PAVILION STUDY TITLE THAT WOULD OVERFLOW".into(),
        show_title_block: true,
        ..Default::default()
    };
    let (dims, png) = render_png_with_dims(&bodies, &narrow_opts).unwrap();
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    let bg = StylePalette::for_style(NprStyle::TechnicalPen).background;
    // Right AlignedDims paper margin outside [content_x .. content_x + content_w] must stay pure bg
    for y in (dims.content_y + dims.content_h - 26)..(dims.content_y + dims.content_h) {
        let margin_px = img.get_pixel(dims.canvas_w - 1, y);
        assert_eq!(
            [margin_px[0], margin_px[1], margin_px[2]],
            bg,
            "Title text spilled into right AlignedDims margin at y={y}"
        );
    }

    // Perspective projection must omit the metric graphic scale bar cleanly
    let persp_opts = RenderOptions {
        width: 384,
        height: 256,
        style: NprStyle::TechnicalPen,
        camera: CameraPreset::SectionPerspective,
        title: "P".into(),
        show_grid: false,
        show_shadows: false,
        show_title_block: true,
        ..Default::default()
    };
    let persp_png = render_png(&bodies, &persp_opts).unwrap();
    let pimg = image::load_from_memory(&persp_png).unwrap().to_rgba8();
    let title_bg = StylePalette::for_style(NprStyle::TechnicalPen).title_bg_rgb;
    // Right-hand side of title bar (where ortho scale bar sits) must remain pure title_bg
    for x in 290..375 {
        let px = pimg.get_pixel(x, 245);
        assert_eq!(
            [px[0], px[1], px[2]],
            title_bg,
            "Perspective view unexpectedly drew a metric scale bar at x={x}"
        );
    }
}

#[test]
fn near_plane_triangle_clipping_rejects_non_finite_and_interpolates_world_z() {
    // Non-finite x with valid z/w must be rejected completely
    let nan_tri = [
        (DVec4::new(f64::NAN, 0.0, 0.0, 1.0), 0.0),
        (DVec4::new(1.0, 0.0, 0.0, 1.0), 100.0),
        (DVec4::new(0.0, 1.0, 0.0, 1.0), 200.0),
    ];
    assert!(clip_triangle_near_plane_with_attr_f64(nan_tri, 1e-4).is_empty());

    // All behind near plane -> 0 triangles
    let behind = [
        (DVec4::new(0.0, 0.0, -5.0, -2.0), 0.0),
        (DVec4::new(1.0, 0.0, -5.0, -2.0), 100.0),
        (DVec4::new(0.0, 1.0, -5.0, -2.0), 200.0),
    ];
    assert!(clip_triangle_near_plane_with_attr_f64(behind, 1e-4).is_empty());

    // 1 inside (z+w = +2, world_z = 1000) & 2 outside (z+w = -2, world_z = 0) -> 1 tri, cut at t=0.5 => world_z = 500
    let one_in = [
        (DVec4::new(0.0, 0.0, 0.0, 2.0), 1000.0),
        (DVec4::new(-2.0, 0.0, -4.0, 2.0), 0.0),
        (DVec4::new(2.0, 0.0, -4.0, 2.0), 0.0),
    ];
    let clipped1 = clip_triangle_near_plane_with_attr_f64(one_in, 1e-4);
    assert_eq!(clipped1.len(), 1);
    assert!((clipped1[0][0].1 - 1000.0).abs() < 1e-6);
    assert!((clipped1[0][1].1 - 500.0).abs() < 1e-6);
    assert!((clipped1[0][2].1 - 500.0).abs() < 1e-6);

    // 2 inside (z+w = +2, world_z = 1000) & 1 outside (z+w = -2, world_z = 0) -> 2 tris with interpolated 500
    let two_in = [
        (DVec4::new(-1.0, 0.0, 0.0, 2.0), 1000.0),
        (DVec4::new(1.0, 0.0, 0.0, 2.0), 1000.0),
        (DVec4::new(0.0, 1.0, -4.0, 2.0), 0.0),
    ];
    let clipped2 = clip_triangle_near_plane_with_attr_f64(two_in, 1e-4);
    assert_eq!(clipped2.len(), 2);
    let mut has_500 = false;
    let mut has_1000 = false;
    for tri in &clipped2 {
        for &(p, z) in tri {
            assert!(p.is_finite() && z.is_finite());
            if (z - 500.0).abs() < 1e-6 {
                has_500 = true;
            }
            if (z - 1000.0).abs() < 1e-6 {
                has_1000 = true;
            }
        }
    }
    assert!(has_500 && has_1000);
}

fn sample_nurbs_with_isocurves(include_isocurves: bool) -> BodyMesh {
    let mut shell = BodyMesh::from_box(
        42,
        "NURBS Canopy",
        ElementCategory::NurbsSurface,
        [235, 232, 224, 255],
        Vec3d::new(0.0, 0.0, 0.0),
        Vec3d::new(4000.0, 3000.0, 2400.0),
    );
    if include_isocurves {
        // Add subtle U/V isoparametric curves across the south & top faces
        for i in 1..=5 {
            let x = f64::from(i) * (4000.0 / 6.0);
            shell.edges.push(FeatureEdge {
                a: Vec3d::new(x, 0.0, 0.0),
                b: Vec3d::new(x, 0.0, 2400.0),
                kind: EdgeKind::Isocurve,
                normal_a: Some(Vec3d::NEG_Y),
                normal_b: Some(Vec3d::NEG_Y),
            });
            shell.edges.push(FeatureEdge {
                a: Vec3d::new(x, 0.0, 2400.0),
                b: Vec3d::new(x, 3000.0, 2400.0),
                kind: EdgeKind::Isocurve,
                normal_a: Some(Vec3d::Z),
                normal_b: Some(Vec3d::Z),
            });
        }
        for j in 1..=4 {
            let z = f64::from(j) * (2400.0 / 5.0);
            shell.edges.push(FeatureEdge {
                a: Vec3d::new(0.0, 0.0, z),
                b: Vec3d::new(4000.0, 0.0, z),
                kind: EdgeKind::Isocurve,
                normal_a: Some(Vec3d::NEG_Y),
                normal_b: Some(Vec3d::NEG_Y),
            });
        }
    }
    shell
}

fn sample_pavilion_document_and_meshes() -> (Document, Vec<BodyMesh>) {
    let mut doc = Document::new("Mist Pavilion Study");
    let ops = vec![
        Op::AddElement {
            element: BimElement::Slab {
                id: 1,
                name: "Floor Slab".into(),
                story_id: 1,
                layer: "Slabs".into(),
                outer_loop: Document::rect_loop(0.0, 0.0, 6000.0, 4500.0),
                holes: Vec::new(),
                thickness_mm: 200.0,
                offset_mm: 0.0,
                material: "Concrete".into(),
            },
        },
        Op::AddElement {
            element: BimElement::Wall {
                id: 2,
                name: "South Wall".into(),
                story_id: 1,
                layer: "Walls".into(),
                start: Vec2d::new(0.0, 0.0),
                end: Vec2d::new(6000.0, 0.0),
                thickness_mm: 240.0,
                height_mm: 3300.0,
                base_offset_mm: 0.0,
                justification: WallJustification::Center,
                exterior_side_left: false,
                material: "Concrete".into(),
            },
        },
        Op::AddElement {
            element: BimElement::Wall {
                id: 3,
                name: "West Wall".into(),
                story_id: 1,
                layer: "Walls".into(),
                start: Vec2d::new(0.0, 0.0),
                end: Vec2d::new(0.0, 4500.0),
                thickness_mm: 240.0,
                height_mm: 3300.0,
                base_offset_mm: 0.0,
                justification: WallJustification::Center,
                exterior_side_left: false,
                material: "Concrete".into(),
            },
        },
        Op::AddElement {
            element: BimElement::Wall {
                id: 4,
                name: "North Wall".into(),
                story_id: 1,
                layer: "Walls".into(),
                start: Vec2d::new(0.0, 4500.0),
                end: Vec2d::new(6000.0, 4500.0),
                thickness_mm: 240.0,
                height_mm: 3300.0,
                base_offset_mm: 0.0,
                justification: WallJustification::Center,
                exterior_side_left: false,
                material: "Concrete".into(),
            },
        },
        Op::AddElement {
            element: BimElement::Opening {
                id: 5,
                name: "South Window".into(),
                host_wall_id: 2,
                opening_kind: OpeningKind::Window,
                offset_along_mm: 3000.0,
                width_mm: 2400.0,
                height_mm: 1800.0,
                sill_height_mm: 900.0,
                swing_positive: true,
            },
        },
        Op::AddElement {
            element: BimElement::Column {
                id: 6,
                name: "Col A1".into(),
                story_id: 1,
                layer: "Columns".into(),
                center: Vec2d::new(3000.0, 2250.0),
                width_mm: 360.0,
                depth_mm: 360.0,
                height_mm: 3300.0,
                circular: true,
                material: "Concrete".into(),
            },
        },
        Op::AddElement {
            element: BimElement::Roof {
                id: 7,
                name: "Timber Canopy".into(),
                story_id: 1,
                layer: "Roofs".into(),
                footprint: Document::rect_loop(0.0, 0.0, 6000.0, 4500.0),
                thickness_mm: 300.0,
                base_elevation_mm: 3300.0,
                roof_kind: RoofKind::Flat,
                material: "Timber".into(),
            },
        },
    ];
    doc.apply_op(Op::Batch { ops }).unwrap();
    (doc, sample_pavilion_meshes())
}

#[test]
fn isocurve_edges_render_thinner_and_lighter_than_creases_in_png_and_svg() {
    for &style in NprStyle::all() {
        let pal = StylePalette::for_style(style);
        assert!(
            pal.isocurve_px < pal.crease_px && pal.crease_px < pal.silhouette_px,
            "Style {style:?} must order isocurve_px < crease_px < silhouette_px"
        );
        assert!(
            pal.isocurve_alpha > 0.3 && pal.isocurve_alpha < 0.75,
            "Style {style:?} isocurve must be subtly translucent"
        );
        if style == NprStyle::Blueprint {
            assert!(
                pal.isocurve_rgb[2] > pal.isocurve_rgb[0] + 50,
                "Blueprint isocurve must be sky cyan"
            );
        } else {
            assert!(
                pal.isocurve_rgb[0] >= pal.isocurve_rgb[2],
                "{style:?} isocurve must be warm graphite"
            );
        }
    }

    let without_iso = vec![sample_nurbs_with_isocurves(false)];
    let with_iso = vec![sample_nurbs_with_isocurves(true)];

    for style in [NprStyle::TechnicalPen, NprStyle::Blueprint] {
        let opts = RenderOptions {
            width: 384,
            height: 256,
            style,
            camera: CameraPreset::SouthElevation,
            show_grid: false,
            show_shadows: false,
            show_title_block: false,
            ..Default::default()
        };
        let png_no = render_png(&without_iso, &opts).unwrap();
        let png_yes = render_png(&with_iso, &opts).unwrap();
        let img_no = image::load_from_memory(&png_no).unwrap().to_rgba8();
        let img_yes = image::load_from_memory(&png_yes).unwrap().to_rgba8();
        let changed_pixels = img_no
            .pixels()
            .zip(img_yes.pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            changed_pixels > 80,
            "Expected visible Isocurve pixels in PNG for {style:?}, found {changed_pixels}"
        );

        let svg = render_svg(&with_iso, &opts).unwrap();
        let iso_start = svg
            .find(r#"<g id="isocurves""#)
            .expect("SVG missing isocurves group");
        let iso_end = svg[iso_start..].find("</g>").unwrap() + iso_start;
        let iso_group = &svg[iso_start..iso_end];
        let pal = StylePalette::for_style(style);
        assert!(
            iso_group.contains("<line "),
            "SVG isocurves layer should contain line elements for {style:?}"
        );
        assert!(
            iso_group.contains(&StylePalette::hex(pal.isocurve_rgb)),
            "SVG isocurves layer should use palette isocurve_rgb for {style:?}"
        );
        assert!(
            iso_group.contains("opacity="),
            "SVG isocurves layer must use group-level opacity"
        );
        assert!(
            !iso_group.contains("stroke-opacity="),
            "SVG isocurves layer must use group opacity rather than per-line stroke-opacity"
        );
    }
}

#[test]
fn isocurve_edges_are_occluded_behind_opaque_walls() {
    let front_wall = BodyMesh::from_box(
        1,
        "Front Wall",
        ElementCategory::Wall,
        [240, 238, 234, 255],
        Vec3d::new(-2500.0, 0.0, 0.0),
        Vec3d::new(2500.0, 200.0, 3000.0),
    );
    let mut back_nurbs = BodyMesh::from_box(
        2,
        "Back NURBS",
        ElementCategory::NurbsSurface,
        [210, 210, 210, 255],
        Vec3d::new(-800.0, 2000.0, 400.0),
        Vec3d::new(800.0, 2200.0, 2600.0),
    );
    back_nurbs.edges.push(FeatureEdge {
        a: Vec3d::new(0.0, 2000.0, 400.0),
        b: Vec3d::new(0.0, 2000.0, 2600.0),
        kind: EdgeKind::Isocurve,
        normal_a: None,
        normal_b: None,
    });

    let fixed_cam = CameraState {
        eye: Vec3d::new(0.0, -8000.0, 1500.0),
        target: Vec3d::new(0.0, 0.0, 1500.0),
        up_hint: Vec3d::Z,
        fov_deg: 35.0,
        orthographic: true,
        ortho_half_height: 1800.0,
        near: 100.0,
        far: 40_000.0,
    };
    let opts = RenderOptions {
        width: 256,
        height: 256,
        style: NprStyle::TechnicalPen,
        camera_state: Some(fixed_cam),
        show_grid: false,
        show_shadows: false,
        show_title_block: false,
        ..Default::default()
    };
    let png_front = render_png(std::slice::from_ref(&front_wall), &opts).unwrap();
    let png_both = render_png(&[front_wall.clone(), back_nurbs.clone()], &opts).unwrap();
    let a = image::load_from_memory(&png_front).unwrap().to_rgba8();
    let b = image::load_from_memory(&png_both).unwrap().to_rgba8();
    for y in 96..160 {
        for x in 96..160 {
            assert_eq!(
                a.get_pixel(x, y),
                b.get_pixel(x, y),
                "Hidden Isocurve bled through front wall at ({x}, {y})"
            );
        }
    }

    let svg = render_svg(&[front_wall, back_nurbs], &opts).unwrap();
    let iso_start = svg.find(r#"<g id="isocurves""#).unwrap();
    let iso_end = svg[iso_start..].find("</g>").unwrap() + iso_start;
    assert!(
        !svg[iso_start..iso_end].contains("<line "),
        "Hidden Isocurve leaked into SVG"
    );
}

#[test]
fn quad_viewport_png_decodes_at_1024x768_with_four_distinct_quadrant_histograms() {
    let mut bodies = sample_pavilion_meshes();
    bodies.push(sample_nurbs_with_isocurves(true));

    let png = render_quad_viewport_png(&bodies, &QuadViewportOptions::default()).unwrap();
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!((img.width(), img.height()), (1024, 768));
    assert_eq!(img.width() % 64, 0);
    assert_eq!(img.height() % 64, 0);

    // Inspect 4 quadrant histograms (Top, Perspective, Front, Right), inset past badges/splitters
    let rects = [
        ("TOP", 40u32, 40u32, 490u32, 360u32),
        ("PERSPECTIVE", 552u32, 40u32, 1004u32, 360u32),
        ("FRONT", 40u32, 424u32, 490u32, 744u32),
        ("RIGHT", 552u32, 424u32, 1004u32, 744u32),
    ];

    let mut quadrant_sigs: Vec<(&str, [u64; 16], usize)> = Vec::new();
    let bg = StylePalette::for_style(NprStyle::TechnicalPen).background;
    for (name, x0, y0, x1, y1) in rects {
        let mut hist = [0u64; 16];
        let mut non_bg = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = img.get_pixel(x, y);
                let lum = (u32::from(p[0]) * 3 + u32::from(p[1]) * 6 + u32::from(p[2])) / 10;
                hist[(lum / 16).min(15) as usize] += 1;
                if (i32::from(p[0]) - i32::from(bg[0])).abs() > 10
                    || (i32::from(p[1]) - i32::from(bg[1])).abs() > 10
                    || (i32::from(p[2]) - i32::from(bg[2])).abs() > 10
                {
                    non_bg += 1;
                }
            }
        }
        assert!(
            non_bg > 2000,
            "Quadrant {name} appears empty (non_bg={non_bg})"
        );
        quadrant_sigs.push((name, hist, non_bg));
    }

    // All 4 quadrants must have distinct histograms (4 distinct camera projections!)
    for i in 0..quadrant_sigs.len() {
        for j in (i + 1)..quadrant_sigs.len() {
            let l1: u64 = quadrant_sigs[i]
                .1
                .iter()
                .zip(quadrant_sigs[j].1.iter())
                .map(|(&a, &b)| a.abs_diff(b))
                .sum();
            assert!(
                l1 > 1000,
                "Quadrants {} and {} have nearly identical histograms (L1={l1})",
                quadrant_sigs[i].0,
                quadrant_sigs[j].0
            );
        }
    }
}

#[test]
fn quad_viewport_png_renders_world_axes_and_blueprint_style() {
    let bodies = sample_pavilion_meshes();
    let opts = QuadViewportOptions {
        width: 1024,
        height: 768,
        style: NprStyle::Blueprint,
        show_grid: true,
        show_axes: true,
        ..Default::default()
    };
    let png = render_quad_viewport_png(&bodies, &opts).unwrap();
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!((img.width(), img.height()), (1024, 768));

    // Verify Red +X and Green +Y world axis pixels exist in Top/Perspective panes
    let red_axis_px = img
        .pixels()
        .filter(|p| p[0] > 160 && p[1] < 100 && p[2] < 100)
        .count();
    let green_axis_px = img
        .pixels()
        .filter(|p| p[1] > 130 && p[0] < 100 && p[2] < 110)
        .count();
    assert!(
        red_axis_px > 40 && green_axis_px > 40,
        "Expected Red +X ({red_axis_px}) and Green +Y ({green_axis_px}) axis pixels"
    );
}

#[test]
fn sheet_preview_png_decodes_at_1536x1088_with_border_grid_bubbles_title_block_and_four_active_viewports(
) {
    let (doc, bodies) = sample_pavilion_document_and_meshes();
    let opts = SheetPreviewOptions::default();
    assert_eq!(opts.width, DEFAULT_SHEET_WIDTH);
    assert_eq!(opts.height, DEFAULT_SHEET_HEIGHT);
    assert_eq!((opts.width, opts.height), (1536, 1088));

    let png = render_sheet_preview_png(&doc, &bodies, &opts).unwrap();
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!((img.width(), img.height()), (1536, 1088));
    assert_eq!(img.width() % 64, 0);
    assert_eq!(img.height() % 64, 0);

    // 1. Archival white outer paper background (#FAF9F5)
    let corner = img.get_pixel(2, 2);
    assert_eq!([corner[0], corner[1], corner[2]], [0xFA, 0xF9, 0xF5]);

    // 2. Dark double border frame present near outer margin (x=19, y=500)
    let has_border = (14..26).any(|x| img.get_pixel(x, 500)[0] < 60);
    assert!(has_border, "Expected crisp dark outer sheet border frame");

    // 3. All 4 coordinated architectural viewports must contain non-empty architectural geometry
    let vp_regions = [
        ("01_FLOOR_PLAN", 45u32, 70u32, 610u32, 515u32),
        ("02_SECTION_AA", 650u32, 70u32, 1215u32, 515u32),
        ("03_SOUTH_ELEV", 45u32, 585u32, 610u32, 1030u32),
        ("04_3D_AXO", 650u32, 585u32, 1215u32, 1030u32),
    ];
    for (label, x0, y0, x1, y1) in vp_regions {
        let mut non_paper = 0usize;
        let mut dark_ink = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = img.get_pixel(x, y);
                if (i32::from(p[0]) - 0xFA).abs() > 8
                    || (i32::from(p[1]) - 0xF9).abs() > 8
                    || (i32::from(p[2]) - 0xF5).abs() > 8
                {
                    non_paper += 1;
                }
                if p[0] < 70 && p[1] < 70 && p[2] < 75 {
                    dark_ink += 1;
                }
            }
        }
        assert!(
            non_paper > 5000 && dark_ink > 300,
            "Viewport {label} missing expected drawing content (non_paper={non_paper}, dark_ink={dark_ink})"
        );
    }

    // 4. Right-hand Architectural Title Block (x in 1260..1510) has dark studio header + ink text/graphics
    let mut tb_dark = 0usize;
    let mut tb_accent = 0usize;
    for y in 30..1055 {
        for x in 1260..1510 {
            let p = img.get_pixel(x, y);
            if p[0] < 60 && p[1] < 60 && p[2] < 65 {
                tb_dark += 1;
            }
            if i32::from(p[2]) > i32::from(p[0]) + 35 {
                tb_accent += 1;
            }
        }
    }
    assert!(
        tb_dark > 8000 && tb_accent > 100,
        "Architectural title block missing studio brand/sheet/quantity graphics (dark={tb_dark}, accent={tb_accent})"
    );
}

#[test]
fn sheet_preview_png_snaps_custom_dimensions_to_64_and_rejects_invalid() {
    let (doc, bodies) = sample_pavilion_document_and_meshes();
    let opts = SheetPreviewOptions {
        width: 1400,
        height: 990,
        ..Default::default()
    };
    let (dims, png) = render_sheet_preview_png_with_dims(&doc, &bodies, &opts).unwrap();
    assert_eq!((dims.canvas_w, dims.canvas_h), (1408, 1024));
    let img = image::load_from_memory(&png).unwrap();
    assert_eq!((img.width(), img.height()), (1408, 1024));
    assert_eq!(img.width() % 64, 0);
    assert_eq!(img.height() % 64, 0);

    let zero_err = render_sheet_preview_png(
        &doc,
        &bodies,
        &SheetPreviewOptions {
            width: 0,
            height: 1088,
            ..Default::default()
        },
    );
    assert!(matches!(
        zero_err,
        Err(RenderError::Core(CoreError::InvalidDimensions { .. }))
    ));
}

#[test]
fn sheet_preview_png_handles_empty_document_gracefully() {
    let empty_doc = Document::new("Empty Architectural Study");
    let png = render_sheet_preview_png(&empty_doc, &[], &SheetPreviewOptions::default()).unwrap();
    let img = image::load_from_memory(&png).unwrap();
    assert_eq!((img.width(), img.height()), (1536, 1088));
}

#[test]
fn isocurve_submillimeter_hidden_edge_is_occluded_in_png_and_svg() {
    let front_wall = BodyMesh::from_box(
        1,
        "Front Wall",
        ElementCategory::Wall,
        [240, 238, 234, 255],
        Vec3d::new(-2500.0, 0.0, 0.0),
        Vec3d::new(2500.0, 200.0, 3000.0),
    );
    // Parallel isocurve placed only 0.25 mm behind the opaque front face (y = 0.0 -> y = 0.25)
    let mut hidden_iso = BodyMesh::from_box(
        2,
        "Back NURBS",
        ElementCategory::NurbsSurface,
        [210, 210, 210, 255],
        Vec3d::new(-800.0, 2000.0, 400.0),
        Vec3d::new(800.0, 2200.0, 2600.0),
    );
    hidden_iso.edges.push(FeatureEdge {
        a: Vec3d::new(0.0, 0.25, 400.0),
        b: Vec3d::new(0.0, 0.25, 2600.0),
        kind: EdgeKind::Isocurve,
        normal_a: Some(Vec3d::NEG_Y),
        normal_b: None,
    });

    for far in [40_000.0_f64, 500_000.0_f64] {
        let fixed_cam = CameraState {
            eye: Vec3d::new(0.0, -8000.0, 1500.0),
            target: Vec3d::new(0.0, 0.0, 1500.0),
            up_hint: Vec3d::Z,
            fov_deg: 35.0,
            orthographic: true,
            ortho_half_height: 1800.0,
            near: 100.0,
            far,
        };
        let opts = RenderOptions {
            width: 256,
            height: 256,
            style: NprStyle::TechnicalPen,
            camera_state: Some(fixed_cam),
            show_grid: false,
            show_shadows: false,
            show_title_block: false,
            ..Default::default()
        };
        let png_front = render_png(std::slice::from_ref(&front_wall), &opts).unwrap();
        let png_both = render_png(&[front_wall.clone(), hidden_iso.clone()], &opts).unwrap();
        let a = image::load_from_memory(&png_front).unwrap().to_rgba8();
        let b = image::load_from_memory(&png_both).unwrap().to_rgba8();
        for y in 96..160 {
            for x in 96..160 {
                assert_eq!(
                    a.get_pixel(x, y),
                    b.get_pixel(x, y),
                    "0.25mm hidden Isocurve bled through front wall at ({x}, {y}) with far={far}"
                );
            }
        }

        let svg = render_svg(&[front_wall.clone(), hidden_iso.clone()], &opts).unwrap();
        let iso_start = svg.find(r#"<g id="isocurves""#).unwrap();
        let iso_end = svg[iso_start..].find("</g>").unwrap() + iso_start;
        assert!(
            !svg[iso_start..iso_end].contains("<line "),
            "0.25mm hidden Isocurve leaked into SVG with far={far}"
        );
    }

    // Coplanar isocurve sitting directly ON the front face (y = 0.0) must remain clearly visible
    let mut visible_wall = front_wall.clone();
    visible_wall.edges.push(FeatureEdge {
        a: Vec3d::new(0.0, 0.0, 400.0),
        b: Vec3d::new(0.0, 0.0, 2600.0),
        kind: EdgeKind::Isocurve,
        normal_a: Some(Vec3d::NEG_Y),
        normal_b: None,
    });
    let cam = CameraState {
        eye: Vec3d::new(0.0, -8000.0, 1500.0),
        target: Vec3d::new(0.0, 0.0, 1500.0),
        up_hint: Vec3d::Z,
        fov_deg: 35.0,
        orthographic: true,
        ortho_half_height: 1800.0,
        near: 100.0,
        far: 40_000.0,
    };
    let opts = RenderOptions {
        width: 256,
        height: 256,
        style: NprStyle::TechnicalPen,
        camera_state: Some(cam),
        show_grid: false,
        show_shadows: false,
        show_title_block: false,
        ..Default::default()
    };
    let png_base = render_png(std::slice::from_ref(&front_wall), &opts).unwrap();
    let png_coplanar = render_png(&[visible_wall.clone()], &opts).unwrap();
    let img_base = image::load_from_memory(&png_base).unwrap().to_rgba8();
    let img_cop = image::load_from_memory(&png_coplanar).unwrap().to_rgba8();
    let diff = img_base
        .pixels()
        .zip(img_cop.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert!(diff > 40, "Coplanar visible isocurve must draw cleanly");
    let svg_cop = render_svg(&[visible_wall], &opts).unwrap();
    let iso_start = svg_cop.find(r#"<g id="isocurves""#).unwrap();
    let iso_end = svg_cop[iso_start..].find("</g>").unwrap() + iso_start;
    assert!(svg_cop[iso_start..iso_end].contains("<line "));
}

#[test]
fn isocurve_backface_culling_and_single_pass_alpha_prevent_beading() {
    let base_wall = BodyMesh::from_box(
        1,
        "Canopy",
        ElementCategory::NurbsSurface,
        [235, 232, 224, 255],
        Vec3d::new(-2000.0, 0.0, 0.0),
        Vec3d::new(2000.0, 200.0, 3000.0),
    );
    let cam = CameraState {
        eye: Vec3d::new(0.0, -8000.0, 1500.0),
        target: Vec3d::new(0.0, 0.0, 1500.0),
        up_hint: Vec3d::Z,
        fov_deg: 35.0,
        orthographic: true,
        ortho_half_height: 1800.0,
        near: 100.0,
        far: 40_000.0,
    };
    let opts = RenderOptions {
        width: 256,
        height: 256,
        style: NprStyle::TechnicalPen,
        camera_state: Some(cam),
        show_grid: false,
        show_shadows: false,
        show_title_block: false,
        ..Default::default()
    };

    // 1. Back-facing single-sided isocurve (normal +Y pointing away from -Y camera) is culled
    let mut back_iso = base_wall.clone();
    back_iso.edges.push(FeatureEdge {
        a: Vec3d::new(0.0, 0.0, 400.0),
        b: Vec3d::new(0.0, 0.0, 2600.0),
        kind: EdgeKind::Isocurve,
        normal_a: Some(Vec3d::Y),
        normal_b: None,
    });
    let png_base = render_png(std::slice::from_ref(&base_wall), &opts).unwrap();
    let png_back = render_png(&[back_iso.clone()], &opts).unwrap();
    assert_eq!(
        png_base, png_back,
        "Back-facing single-sided isocurve must be culled in PNG"
    );
    let svg_back = render_svg(&[back_iso], &opts).unwrap();
    let iso_start = svg_back.find(r#"<g id="isocurves""#).unwrap();
    let iso_end = svg_back[iso_start..].find("</g>").unwrap() + iso_start;
    assert!(
        !svg_back[iso_start..iso_end].contains("<line "),
        "Back-facing single-sided isocurve must be culled in SVG"
    );

    // 2. Single-pass coverage compositing: 1 segment vs 4 stacked/overlapping segments at a shared
    // vertex must produce IDENTICAL pixel values (no 0.52 -> 0.77 compound-alpha beading!)
    let mut single_seg = base_wall.clone();
    single_seg.edges.push(FeatureEdge {
        a: Vec3d::new(0.0, 0.0, 400.0),
        b: Vec3d::new(0.0, 0.0, 2600.0),
        kind: EdgeKind::Isocurve,
        normal_a: Some(Vec3d::NEG_Y),
        normal_b: None,
    });
    let mut stacked_segs = base_wall.clone();
    for _ in 0..4 {
        stacked_segs.edges.push(FeatureEdge {
            a: Vec3d::new(0.0, 0.0, 400.0),
            b: Vec3d::new(0.0, 0.0, 1500.0),
            kind: EdgeKind::Isocurve,
            normal_a: Some(Vec3d::NEG_Y),
            normal_b: None,
        });
        stacked_segs.edges.push(FeatureEdge {
            a: Vec3d::new(0.0, 0.0, 1500.0),
            b: Vec3d::new(0.0, 0.0, 2600.0),
            kind: EdgeKind::Isocurve,
            normal_a: Some(Vec3d::NEG_Y),
            normal_b: None,
        });
    }
    let png_one = render_png(&[single_seg], &opts).unwrap();
    let png_four = render_png(&[stacked_segs], &opts).unwrap();
    let img_one = image::load_from_memory(&png_one).unwrap().to_rgba8();
    let img_four = image::load_from_memory(&png_four).unwrap().to_rgba8();
    for y in 90..170 {
        for x in 120..136 {
            assert_eq!(
                img_one.get_pixel(x, y),
                img_four.get_pixel(x, y),
                "Overlapping isocurves compounded alpha at ({x}, {y})"
            );
        }
    }
}

#[test]
fn sheet_grid_axes_prioritize_real_columns_never_mix_slabs_or_fabricate_bays() {
    // Document mimicking Courtyard Pavilion: wide terrace slab (-1500..13500), walls (-500, 12500),
    // and 4 real column bays at 0, 4000, 8000, 12000 (total 8 distinct X coords if slab were mixed!)
    let mut doc = Document::new("Courtyard Grid Accuracy");
    let mut ops = vec![
        Op::AddElement {
            element: BimElement::Slab {
                id: 1,
                name: "Terrace".into(),
                story_id: 1,
                layer: "Slabs".into(),
                outer_loop: Document::rect_loop(-1500.0, -1500.0, 15_000.0, 10_000.0),
                holes: vec![],
                thickness_mm: 200.0,
                offset_mm: 0.0,
                material: "Stone".into(),
            },
        },
        Op::AddElement {
            element: BimElement::Wall {
                id: 2,
                name: "West Wall".into(),
                story_id: 1,
                layer: "Walls".into(),
                start: Vec2d::new(-500.0, 0.0),
                end: Vec2d::new(-500.0, 7000.0),
                thickness_mm: 240.0,
                height_mm: 3300.0,
                base_offset_mm: 0.0,
                justification: WallJustification::Center,
                exterior_side_left: false,
                material: "Concrete".into(),
            },
        },
        Op::AddElement {
            element: BimElement::Wall {
                id: 3,
                name: "East Wall".into(),
                story_id: 1,
                layer: "Walls".into(),
                start: Vec2d::new(12_500.0, 0.0),
                end: Vec2d::new(12_500.0, 7000.0),
                thickness_mm: 240.0,
                height_mm: 3300.0,
                base_offset_mm: 0.0,
                justification: WallJustification::Center,
                exterior_side_left: false,
                material: "Concrete".into(),
            },
        },
    ];
    let mut next_id = 10;
    for &x in &[0.0, 4000.0, 8000.0, 12_000.0] {
        for &y in &[0.0, 3500.0, 7000.0] {
            ops.push(Op::AddElement {
                element: BimElement::Column {
                    id: next_id,
                    name: format!("Col {next_id}"),
                    story_id: 1,
                    layer: "Columns".into(),
                    center: Vec2d::new(x, y),
                    width_mm: 350.0,
                    depth_mm: 350.0,
                    height_mm: 3300.0,
                    circular: false,
                    material: "Timber".into(),
                },
            });
            next_id += 1;
        }
    }
    doc.apply_op(Op::Batch { ops }).unwrap();

    let (xs, ys) = crate::sheet::extract_structural_grid_axes(&doc, doc.estimate_scene_bbox());
    assert_eq!(xs, vec![0.0, 4000.0, 8000.0, 12_000.0]);
    assert_eq!(ys, vec![0.0, 3500.0, 7000.0]);

    // Overcrowded 8 real columns: subsampling must keep ONLY real column coordinates (never fake bays!)
    let mut dense_doc = Document::new("Dense Columns");
    let real_xs = [
        0.0, 1800.0, 3700.0, 6200.0, 8100.0, 10_900.0, 13_400.0, 16_000.0,
    ];
    let dense_ops: Vec<Op> = real_xs
        .iter()
        .enumerate()
        .map(|(i, &x)| Op::AddElement {
            element: BimElement::Column {
                id: (i + 1) as u64,
                name: format!("C{i}"),
                story_id: 1,
                layer: "Columns".into(),
                center: Vec2d::new(x, 0.0),
                width_mm: 300.0,
                depth_mm: 300.0,
                height_mm: 3300.0,
                circular: false,
                material: "Concrete".into(),
            },
        })
        .collect();
    dense_doc.apply_op(Op::Batch { ops: dense_ops }).unwrap();
    let (sub_xs, _) =
        crate::sheet::extract_structural_grid_axes(&dense_doc, dense_doc.estimate_scene_bbox());
    assert!(sub_xs.len() <= 6 && sub_xs.len() >= 2);
    assert_eq!(*sub_xs.first().unwrap(), 0.0);
    assert_eq!(*sub_xs.last().unwrap(), 16_000.0);
    for x in &sub_xs {
        assert!(
            real_xs.contains(x),
            "Subsampled grid axis {x} is fabricated instead of a real column coordinate"
        );
    }
}

#[test]
fn sheet_scale_label_unicode_fallback_and_nurbs_quantities() {
    // 10m vs 100m auto-fit plans must NOT both falsely claim 1:100
    let s10 = crate::sheet::compute_sheet_scale_label("1:100", 33.2, 1088);
    let s100 = crate::sheet::compute_sheet_scale_label("1:100", 332.0, 1088);
    assert_ne!(s10, s100);
    assert!(s10.contains("NTS / FIT"));
    assert!(s100.contains("NTS / FIT"));
    assert!(s10.contains("1:122"));
    assert!(s100.contains("1:1216"));

    // Distinct Unicode project names must never silently collapse to "MIST PROJECT"
    let tea_house = crate::raster::format_bitmap_label("茶室", "(UNTITLED)");
    let pavilion = crate::raster::format_bitmap_label("云栖亭", "(UNTITLED)");
    assert_ne!(tea_house, pavilion);
    assert!(!tea_house.contains("MIST PROJECT"));
    assert!(!pavilion.contains("MIST PROJECT"));
    assert!(tea_house.contains("U+8336"));

    // BIM QUANTITIES must count BimElement::NurbsSurface under ROOFS/SHELLS
    let mut doc = Document::new("NURBS Roof Pavilion");
    doc.apply_op(Op::AddElement {
        element: BimElement::NurbsSurface {
            id: 1,
            name: "Timber Vault".into(),
            story_id: 1,
            layer: "Roofs".into(),
            surface: mrarch_core::NurbsSurfaceData {
                degree_u: 1,
                degree_v: 1,
                control_grid: vec![
                    vec![
                        Vec3d::new(0.0, 0.0, 3300.0),
                        Vec3d::new(0.0, 4000.0, 3300.0),
                    ],
                    vec![
                        Vec3d::new(6000.0, 0.0, 3300.0),
                        Vec3d::new(6000.0, 4000.0, 3300.0),
                    ],
                ],
                weight_grid: vec![vec![1.0, 1.0], vec![1.0, 1.0]],
                knots_u: vec![0.0, 0.0, 1.0, 1.0],
                knots_v: vec![0.0, 0.0, 1.0, 1.0],
                thickness_mm: 150.0,
            },
            material: "Timber".into(),
        },
    })
    .unwrap();
    let lines = crate::sheet::collect_bim_quantity_lines(&doc);
    assert!(
        lines.iter().any(|l| l.contains("ROOFS/SHELLS: 1")),
        "Expected NURBS surface counted in ROOFS/SHELLS, got {lines:?}"
    );
}

#[test]
fn small_sheets_and_quad_viewport_stay_bounded_non_overlapping_with_title() {
    let (doc, bodies) = sample_pavilion_document_and_meshes();
    for (req_w, req_h) in [
        (64u32, 64u32),
        (220, 180),
        (512, 256),
        (512, 320),
        (1536, 1088),
    ] {
        let dims = mrarch_core::AlignedDims::snap_to_64(req_w, req_h).unwrap();
        let layout = crate::sheet::compute_sheet_layout(dims);
        assert!(
            layout.content.contains_rect(layout.outer),
            "{req_w}x{req_h}: outer overflows content"
        );
        assert!(
            layout.outer.contains_rect(layout.inner),
            "{req_w}x{req_h}: inner overflows outer"
        );
        assert!(
            layout.inner.contains_rect(layout.draw_area),
            "{req_w}x{req_h}: draw_area overflows inner"
        );
        assert!(
            layout.inner.contains_rect(layout.title_block),
            "{req_w}x{req_h}: title_block overflows inner"
        );
        assert!(
            !layout.draw_area.intersects(layout.title_block),
            "{req_w}x{req_h}: draw_area overlaps title_block"
        );
        for (i, &c) in layout.cells.iter().enumerate() {
            assert!(
                layout.draw_area.contains_rect(c),
                "{req_w}x{req_h}: cell {i} overflows draw_area"
            );
            for (j, &other) in layout.cells.iter().enumerate().skip(i + 1) {
                assert!(
                    !c.intersects(other),
                    "{req_w}x{req_h}: cell {i} overlaps cell {j}"
                );
            }
        }

        let opts = SheetPreviewOptions {
            width: req_w,
            height: req_h,
            ..Default::default()
        };
        let (out_dims, png) = render_sheet_preview_png_with_dims(&doc, &bodies, &opts).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(
            (img.width(), img.height()),
            (out_dims.canvas_w, out_dims.canvas_h)
        );
        // Outer AlignedDims padding margin (when padded, e.g. 220x180 -> 256x192) must remain pure paper!
        if out_dims.content_x > 0 {
            let margin_px = img.get_pixel(out_dims.canvas_w - 1, out_dims.canvas_h / 2);
            assert_eq!(
                [margin_px[0], margin_px[1], margin_px[2]],
                [0xFA, 0xF9, 0xF5],
                "{req_w}x{req_h}: sheet graphics spilled into right AlignedDims margin"
            );
        }
    }

    // QuadViewportOptions::title renders cleanly when non-empty and narrow badges stay clamped inside margins
    let narrow_opts = QuadViewportOptions {
        width: 140,
        height: 140,
        title: "Narrow Quad".into(),
        ..Default::default()
    };
    let (ndims, npng) = crate::render_quad_viewport_png_with_dims(&bodies, &narrow_opts).unwrap();
    let nimg = image::load_from_memory(&npng).unwrap().to_rgba8();
    let bg = StylePalette::for_style(narrow_opts.style).background;
    if ndims.content_x > 0 {
        // Right padding margin outside content bounds must remain pure background (no badge spill!)
        for y in 0..nimg.height() {
            let p = nimg.get_pixel(ndims.canvas_w - 1, y);
            assert_eq!([p[0], p[1], p[2]], bg);
        }
    }

    let titled_png = render_quad_viewport_png(
        &bodies,
        &QuadViewportOptions {
            width: 512,
            height: 384,
            title: "Pavilion Study".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let untitled_png = render_quad_viewport_png(
        &bodies,
        &QuadViewportOptions {
            width: 512,
            height: 384,
            title: String::new(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_ne!(
        titled_png, untitled_png,
        "Non-empty QuadViewportOptions::title must render header strip"
    );
}
