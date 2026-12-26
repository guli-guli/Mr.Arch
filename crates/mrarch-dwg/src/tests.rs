use super::*;
fn block() -> BodyMesh {
    BodyMesh::from_box(
        1,
        "Block",
        ElementCategory::Wall,
        [255; 4],
        Vec3d::new(6000., 2000., 100.),
        Vec3d::new(12000., 2200., 3100.),
    )
}
fn example() -> Document {
    let mut doc = Document::default();
    let mut elements = vec![
        BimElement::Wall {
            id: 1,
            name: "Wall".into(),
            story_id: 1,
            layer: String::new(),
            start: Vec2d::new(6000., 2100.),
            end: Vec2d::new(12000., 2100.),
            height_mm: 3000.,
            base_offset_mm: 100.,
            thickness_mm: 200.,
            justification: WallJustification::Center,
            exterior_side_left: true,
            material: String::new(),
        },
        BimElement::Room {
            id: 2,
            name: "茶室, \"A\"".into(),
            story_id: 1,
            category: String::new(),
            boundary: Document::rect_loop(6000., 2200., 6000., 4000.),
        },
        BimElement::Column {
            id: 3,
            name: "Post".into(),
            story_id: 1,
            layer: String::new(),
            center: Vec2d::new(8000., 2100.),
            width_mm: 200.,
            depth_mm: 200.,
            height_mm: 3000.,
            circular: true,
            material: String::new(),
        },
        BimElement::Stair {
            id: 4,
            name: "Stair".into(),
            story_id: 1,
            layer: String::new(),
            start: Vec2d::ZERO,
            end: Vec2d::new(3000., 0.),
            width_mm: 1000.,
            total_rise_mm: 1600.,
            riser_count: 10,
            slab_thickness_mm: 150.,
        },
        BimElement::Slab {
            id: 5,
            name: "Slab".into(),
            story_id: 1,
            layer: String::new(),
            outer_loop: Document::rect_loop(0., 0., 10000., 5000.),
            holes: vec![Document::rect_loop(500., 500., 2000., 2000.)],
            offset_mm: 0.,
            thickness_mm: 200.,
            material: String::new(),
        },
    ];
    for (id, opening_kind, offset_along_mm) in [
        (6, OpeningKind::Door, 1000.),
        (7, OpeningKind::Window, 3000.),
        (8, OpeningKind::Archway, 5000.),
    ] {
        elements.push(BimElement::Opening {
            id,
            name: "Opening".into(),
            host_wall_id: 1,
            opening_kind,
            offset_along_mm,
            width_mm: 1000.,
            height_mm: 2000.,
            sill_height_mm: if id == 7 { 600. } else { 0. },
            swing_positive: false,
        });
    }
    doc.apply_op(Op::Batch {
        ops: elements
            .into_iter()
            .map(|element| Op::AddElement { element })
            .collect(),
    })
    .unwrap();
    doc
}
#[test]
fn horizontal_cut_welds_triangle_halves_at_world_coordinates() {
    let d = slice_horizontal_plan(&Document::default(), &[block()], 1100.);
    assert_eq!(d.polylines.len(), 1);
    let l = &d.polylines[0];
    assert!(l.closed);
    assert_eq!(l.points.len(), 4);
    assert_eq!(l.class, LineClass::Cut);
    assert_eq!(polygon_area_2d(&l.points), 1.2e6);
    assert!(l.points.contains(&Vec2d::new(6000., 2000.)))
}
#[test]
fn vertical_section_ignores_tangential_plane_origin() {
    let p = Plane3d::new(Vec3d::new(5000., 2100., 800.), Vec3d::NEG_Y).unwrap();
    let d = slice_vertical_section(&Document::default(), &[block()], &p);
    assert_eq!(d.polylines.len(), 1);
    let points = &d.polylines[0].points;
    assert!(points.contains(&Vec2d::new(6000., 100.)));
    assert_eq!(polygon_area_2d(points), 18e6)
}
#[test]
fn coplanar_top_bottom_and_duplicate_mesh_do_not_draw_diagonals() {
    for z in [100., 3100.] {
        let d = slice_horizontal_plan(&Document::default(), &[block(), block()], z);
        assert_eq!(d.polylines.len(), 1);
        assert!(d.polylines[0].closed);
        assert_eq!(d.polylines[0].points.len(), 4);
    }
}
#[test]
fn isolated_coplanar_triangles_only_leave_their_shared_boundary() {
    let mut b = block();
    b.triangles.truncate(2);
    b.edges.clear();
    let plan = slice_horizontal_plan(&Document::default(), &[b], 100.);
    assert_eq!(plan.polylines.len(), 1);
    assert_eq!(plan.polylines[0].points.len(), 4)
}
#[test]
fn visible_projection_hides_occluded_and_discarded_objects() {
    let low = BodyMesh::from_box(
        2,
        "Low",
        ElementCategory::Slab,
        [255; 4],
        Vec3d::new(7000., 2020., 0.),
        Vec3d::new(8000., 2180., 50.),
    );
    let d = slice_horizontal_plan(&Document::default(), &[low, block()], 3500.);
    assert_eq!(d.polylines.len(), 1);
    assert_eq!(d.polylines[0].class, LineClass::Projection);
    assert_eq!(d.polylines[0].element_id, 1);
    assert!(slice_horizontal_plan(&Document::default(), &[block()], -1.)
        .polylines
        .is_empty())
}
#[test]
fn plan_includes_door_swing_triple_glass_grid_dimensions_and_area() {
    let d = slice_horizontal_plan(&example(), &[block()], 1150.);
    assert_eq!(d.arcs.len(), 1);
    let arc = &d.arcs[0];
    assert_eq!(arc.center, Vec2d::new(6500., 2100.));
    assert_eq!((arc.start_deg, arc.end_deg), (270., 0.));
    assert!(d
        .lines
        .iter()
        .any(|l| l.layer == "A-OPEN-DOOR" && l.b == Vec2d::new(6500., 1100.)));
    assert_eq!(
        d.lines.iter().filter(|l| l.layer == "A-OPEN-WIND").count(),
        3
    );
    assert_eq!(d.circles.len(), 2);
    assert!(d.lines.iter().any(|l| l.layer == "A-ANNO-DIMS"));
    assert!(d
        .texts
        .iter()
        .any(|t| t.text.contains("茶室") && t.text.contains("24.00 m²")));
    let low = slice_horizontal_plan(&example(), &[block()], 500.);
    assert!(!low.lines.iter().any(|l| l.layer == "A-OPEN-WIND"));
}
#[test]
fn dxf_group_pairs_handles_layer_weights_and_exact_polyline_counts() {
    let text = export_dxf_r2000(&slice_horizontal_plan(&example(), &[block()], 1100.));
    assert!(text.is_ascii());
    assert!(text.ends_with("0\nEOF\n"));
    assert!(text.contains("9\n$INSUNITS\n70\n4\n"));
    assert!(text.contains("9\n$ACADVER\n1\nAC1015\n"));
    assert!(text.contains("\\U+8336\\U+5BA4"));
    assert!(text.contains("100\nAcDbEntity\n"));
    assert!(text.contains("100\nAcDbPolyline\n90\n4\n"));
    for kind in ["LINE", "TEXT", "CIRCLE", "ARC", "LWPOLYLINE"] {
        assert!(text.contains(&format!("0\n{kind}\n")))
    }
    let raw: Vec<_> = text.lines().collect();
    let (pairs, rem) = raw.as_chunks::<2>();
    assert!(rem.is_empty());
    let mut handles = std::collections::BTreeSet::new();
    let mut weights = vec![];
    for &[code, value] in pairs {
        let k = code.parse::<i32>().unwrap();
        if k == 5 {
            assert!(handles.insert(u64::from_str_radix(value, 16).unwrap()))
        }
        if k == 370 {
            let weight = value.parse::<i32>().unwrap();
            assert!(DXF_LINEWEIGHT_TABLE.contains(&weight));
            weights.push(weight);
        }
    }
    assert_eq!(weights.len(), 12);
    assert!(weights.contains(&snap_mm_to_dxf_370(0.50)));
    let idx = pairs
        .iter()
        .position(|p| *p == ["0", "LWPOLYLINE"])
        .unwrap();
    let record: Vec<_> = pairs[idx + 1..]
        .iter()
        .take_while(|p| p[0] != "0")
        .collect();
    assert_eq!(record.iter().filter(|p| p[0] == "10").count(), 4);
    assert_eq!(record.iter().filter(|p| p[0] == "20").count(), 4);
    assert!(record.iter().any(|p| **p == ["70", "1"]))
}
#[test]
fn legal_lineweights_are_snapped() {
    assert_eq!(snap_mm_to_dxf_370(0.249), 25);
    assert_eq!(snap_mm_to_dxf_370(0.529), 53);
    assert_eq!(snap_mm_to_dxf_370(f64::NAN), 0);
}
#[test]
fn schedule_counts_area_glazing_and_comfort() {
    let s = generate_bim_schedule(&example());
    assert_eq!((s.gross_floor_area_m2, s.net_room_area_m2), (46., 24.));
    assert_eq!(
        (s.gross_wall_area_m2, s.net_wall_area_m2, s.glazing_area_m2),
        (18., 12., 2.)
    );
    assert!((s.wwr - 2. / 18.).abs() < 1e-9);
    assert_eq!(s.element_counts["Opening"], 3);
    assert_eq!(s.stair_checks[0].two_r_plus_t_mm, 620.);
    assert!(s.stair_checks[0].comfortable);
    assert!(s.to_csv().contains("\"茶室, \"\"A\"\"\""));
    let json: serde_json::Value = serde_json::from_str(&s.to_ifc_lite_json()).unwrap();
    assert_eq!(json["quantities"]["glazing_area_m2"], 2.);
}
#[test]
fn overlapping_schedule_deductions_are_unioned() {
    let mut doc = example();
    if let BimElement::Opening {
        offset_along_mm, ..
    } = doc.elements.get_mut(&8).unwrap()
    {
        *offset_along_mm = 1000.
    }
    assert_eq!(generate_bim_schedule(&doc).net_wall_area_m2, 14.);
}
#[test]
fn mesh_exports_use_one_based_indices_and_oriented_facets() {
    let obj = export_obj(&[block(), block()]);
    assert!(obj.contains("f 25//25 26//26 27//27"));
    assert_eq!(obj.matches("\nf ").count(), 24);
    let stl = export_stl_ascii(&[block()]);
    assert!(stl.is_ascii());
    assert_eq!(stl.matches("facet normal").count(), 12);
    assert_eq!(stl.matches("vertex ").count(), 36);
    assert!(stl.ends_with("endsolid MrArch\n"))
}
#[test]
fn r2000_table_order_and_model_space_handles_survive_converter_defaults() {
    let raw = export_dxf_r2000(&slice_horizontal_plan(&example(), &[block()], 1100.));
    for name in ["LTYPE", "LAYER", "STYLE", "APPID", "BLOCK_RECORD"] {
        assert!(raw.contains(&format!("0\nTABLE\n2\n{name}\n5\n")));
    }
    assert!(raw.contains("0\nBLOCK_RECORD\n5\n1F\n"));
    let entities = raw
        .split_once("2\nENTITIES\n")
        .unwrap()
        .1
        .split_once("0\nENDSEC")
        .unwrap()
        .0;
    assert!(!entities.contains("\n5\nB\n"));
    assert!(entities.contains("\n330\n1F\n100\nAcDbEntity\n"))
}
#[test]
fn small_coordinate_noise_does_not_split_a_loop() {
    let mut m = block();
    for (i, p) in m.vertices.iter_mut().enumerate() {
        p.x += 1e-7 * i as f64
    }
    let drawing = slice_horizontal_plan(&Document::default(), &[m], 1500.);
    assert_eq!(drawing.polylines.len(), 1);
    assert!(drawing.polylines[0].closed);
    assert_eq!(drawing.polylines[0].points.len(), 4);
}
#[test]
fn projected_sill_yields_to_window_symbol() {
    let sill = BodyMesh::from_box(
        1,
        "Sill",
        ElementCategory::Wall,
        [255; 4],
        Vec3d::new(8500., 2000., 100.),
        Vec3d::new(9500., 2200., 700.),
    );
    let d = slice_horizontal_plan(&example(), &[sill], 1100.);
    assert_eq!(
        d.lines.iter().filter(|l| l.layer == "A-OPEN-WIND").count(),
        3
    );
    assert!(d
        .polylines
        .iter()
        .all(|l| l.points.iter().all(|p| (p.x - l.points[0].x).abs() < 1e-6)))
}
#[test]
fn cut_material_masks_partial_projection_on_both_sides() {
    let low = BodyMesh::from_box(
        2,
        "Low",
        ElementCategory::Slab,
        [255; 4],
        Vec3d::new(5000., 2050., 0.),
        Vec3d::new(13000., 2150., 50.),
    );
    let d = slice_horizontal_plan(&Document::default(), &[low, block()], 1100.);
    let projected: Vec<_> = d
        .polylines
        .iter()
        .filter(|l| l.class == LineClass::Projection)
        .collect();
    assert_eq!(projected.len(), 2);
    for p in projected {
        assert!(
            p.points.iter().all(|p| p.x <= 6000.00001)
                || p.points.iter().all(|p| p.x >= 11999.99999)
        )
    }
}

#[test]
fn missing_story_is_skipped_and_concave_room_tag_stays_inside() {
    let mut d = example();
    if let BimElement::Room {
        story_id, boundary, ..
    } = d.elements.get_mut(&2).unwrap()
    {
        *story_id = 99;
        *boundary = vec![
            (0., 0.),
            (5000., 0.),
            (5000., 5000.),
            (4000., 5000.),
            (4000., 1000.),
            (1000., 1000.),
            (1000., 5000.),
            (0., 5000.),
        ]
        .into_iter()
        .map(Vec2d::from)
        .collect();
    }
    let tags = |doc: &Document| {
        slice_horizontal_plan(doc, &[], 1200.)
            .texts
            .into_iter()
            .find(|t| t.layer == "A-ANNO-ROOM")
    };
    assert!(tags(&d).is_none());
    if let BimElement::Room { story_id, .. } = d.elements.get_mut(&2).unwrap() {
        *story_id = 1;
    }
    let p = tags(&d).unwrap().position;
    assert!(p.x < 1000. || p.x > 4000. || p.y < 1000.);
    assert!(p.min_element() > 0. && p.max_element() < 5000.);
}
#[test]
fn scaled_section_normal_and_smooth_column_project_only_two_shafts() {
    let doc = Document::default();
    let plane = Plane3d::vertical_y_at(2100.);
    let scaled = Plane3d {
        normal: plane.normal * 7.,
        ..plane
    };
    assert_eq!(
        slice_vertical_section(&doc, &[block()], &plane),
        slice_vertical_section(&doc, &[block()], &scaled)
    );
    let mut m = block();
    m.category = ElementCategory::Column;
    m.triangles.clear();
    m.edges.clear();
    for i in 0..24 {
        let t = std::f64::consts::TAU / 24.;
        let angle = f64::from(i) * t;
        let p = Vec2d::from_angle(angle) * 150. + Vec2d::new(0., 3600.);
        m.edges.push(FeatureEdge {
            a: p.extend(0.),
            b: p.extend(3000.),
            normal_a: Some(Vec2d::from_angle(angle - t / 2.).extend(0.)),
            normal_b: Some(Vec2d::from_angle(angle + t / 2.).extend(0.)),
            kind: EdgeKind::SharpCrease,
        });
    }
    let view = slice_vertical_section(&doc, &[m], &scaled);
    assert_eq!(view.polylines.len(), 2);
    assert!(view
        .polylines
        .iter()
        .flat_map(|p| &p.points)
        .all(|p| (p.x.abs() - 150.).abs() < 1e-6));
}
#[test]
fn split_near_plane_contact_removes_entire_seam() {
    let mut m = block();
    m.edges.clear();
    let face = &mut m.faces[2];
    face.internal_contact = true;
    face.outer_loop = vec![
        Vec3d::new(6000., 2000., 1100. + 1e-7),
        Vec3d::new(7500., 2000., 1100. - 1e-7),
        Vec3d::new(12000., 2000., 1100.),
        Vec3d::new(12000., 2000., 3100.),
        Vec3d::new(6000., 2000., 3100.),
    ];
    let d = slice_horizontal_plan(&Document::default(), &[m], 1100.);
    assert_eq!(d.polylines.len(), 1);
    assert!(!d.polylines[0].closed);
    assert_eq!(d.polylines[0].points.len(), 4);
    assert!(d.polylines[0]
        .points
        .windows(2)
        .all(|w| w.iter().any(|p| p.y > 2000.)));
}
#[test]
fn upper_plan_bounds_projections_but_keeps_its_floor_slab() {
    let mut d = example();
    d.stories.insert(
        2,
        Story {
            id: 2,
            name: "2F".into(),
            elevation_mm: 3300.,
            height_mm: 3300.,
        },
    );
    if let BimElement::Slab { story_id, .. } = d.elements.get_mut(&5).unwrap() {
        *story_id = 2;
    }
    let floor = BodyMesh::from_box(
        5,
        "floor",
        ElementCategory::Slab,
        [255; 4],
        Vec3d::new(0., 0., 3100.),
        Vec3d::new(5000., 5000., 3300.),
    );
    let view = slice_horizontal_plan(&d, &[block(), floor], 4500.);
    assert_eq!(view.polylines.len(), 1);
    assert_eq!(view.polylines[0].element_id, 5);
}

#[test]
fn directional_ratios_follow_exterior_normals_and_union_windows() {
    let mut d = example();
    let mut duplicate = d.elements[&7].clone();
    if let BimElement::Opening { id, .. } = &mut duplicate {
        *id = 9;
    }
    d.elements.insert(9, duplicate);
    for (left, dir) in [(true, "N"), (false, "S")] {
        if let BimElement::Wall {
            exterior_side_left, ..
        } = d.elements.get_mut(&1).unwrap()
        {
            *exterior_side_left = left;
        }
        let schedule = generate_bim_schedule(&d);
        assert_eq!(schedule.wwr_by_direction[dir], 2. / 18.);
        assert!(schedule.to_csv().contains(&format!("WWR {dir},")));
    }
}
#[test]
fn group_dictionary_has_root_reference_and_font_metadata() {
    let raw = export_dxf_r2000(&PlanDrawing2D::default());
    let objects = raw.split_once("2\nOBJECTS\n").unwrap().1;
    let root = objects
        .split_once("0\nDICTIONARY\n5\n")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    let child = objects
        .split_once("3\nACAD_GROUP\n350\n")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    assert!(objects.contains(&format!(
        "0\nDICTIONARY\n5\n{child}\n330\n{root}\n100\nAcDbDictionary"
    )));
    assert!(raw.contains("1001\nACAD\n1000\nNoto Sans SC"));
}
#[test]
fn conversion_preserves_old_file_on_error_and_replaces_on_success() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("mrarch-convert-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("plan.dxf");
    let target = dir.join("plan.dwg");
    fs::write(&target, b"previous drawing").unwrap();
    assert!(matches!(
        try_convert_dxf_to_dwg(&source, &target),
        DwgConversionResult::Failed { .. }
    ));
    assert_eq!(fs::read(&target).unwrap(), b"previous drawing");
    fs::write(
        &source,
        export_dxf_r2000(&slice_horizontal_plan(&example(), &[block()], 1150.)),
    )
    .unwrap();
    let result = try_convert_dxf_to_dwg(&source, &target);
    let output = fs::read(&target).unwrap();
    fs::remove_dir_all(dir).unwrap();
    match result {
        DwgConversionResult::Converted { .. } => assert!(output.starts_with(b"AC1015")),
        DwgConversionResult::Unavailable => assert_eq!(output, b"previous drawing"),
        DwgConversionResult::Failed { message } => panic!("{message}"),
    }
}

mod sheets {
    use super::*;

    fn sample() -> Sheet2D {
        let mut doc = example();
        for (i, x) in [6000., 12000.].into_iter().enumerate() {
            let mut c = doc.elements[&3].clone();
            if let BimElement::Column { center, id, .. } = &mut c {
                *id = 10 + i as u64;
                *center = Vec2d::new(x, 6000.);
            }
            doc.elements.insert(c.id(), c);
        }
        let slab = BodyMesh::from_box(
            5,
            "Floor",
            ElementCategory::Slab,
            [255; 4],
            Vec3d::new(0., 0., -200.),
            Vec3d::new(13000., 7000., 0.),
        );
        let roof = BodyMesh::from_box(
            12,
            "Vault",
            ElementCategory::NurbsSurface,
            [255; 4],
            Vec3d::new(1000., 0., 4500.),
            Vec3d::new(13000., 7000., 4700.),
        );
        compose_architectural_sheet(
            &doc,
            &[slab, block(), roof],
            &SheetOptions {
                project_name: "岚 · A&B <Court> (1)".into(),
                section_y_mm: 2100.,
                ..SheetOptions::default()
            },
        )
    }
    #[test]
    fn a3_four_views_and_schedule() {
        let s = sample();
        assert_eq!((s.width_mm, s.height_mm), (420., 297.));
        let d = s.drawing;
        for title in [
            "Floor Plan (+1.500m)",
            "Section A-A",
            "South Elevation",
            "Isometric 3D Technical View",
            "BIM QUANTITY TAKEOFF",
            "A-101",
            "16.80 m³",
            "3 pcs",
            "岚·建筑设计",
        ] {
            assert!(d.texts.iter().any(|t| t.text.contains(title)), "{title}");
        }
        assert!(d.polylines.iter().any(|l| l.layer == "A-ISO"));
        assert!(d
            .polylines
            .iter()
            .flat_map(|l| &l.points)
            .all(|p| p.x >= 0. && p.y >= 0. && p.x <= 420. && p.y <= 297.));
    }
    #[test]
    fn paper_grids_have_bubbles_and_two_dimension_tiers() {
        let d = sample().drawing;
        assert_eq!(d.circles.len(), 5);
        assert_eq!(d.lines.iter().filter(|l| l.layer == "A-GRID").count(), 5);
        for label in ["1", "2", "3", "A", "B"] {
            assert!(d
                .texts
                .iter()
                .any(|t| t.layer == "A-BUBBLE" && t.text == label));
        }
        for dim in ["2000", "4000", "6000", "3900"] {
            assert!(
                d.texts
                    .iter()
                    .any(|t| t.layer == "A-ANNO-DIMS" && t.text == dim),
                "{dim}"
            )
        }
    }
    #[test]
    fn plan_symbols_and_section_levels() {
        let d = sample().drawing;
        assert_eq!(d.arcs.len(), 1);
        assert_eq!(
            d.lines.iter().filter(|l| l.layer == "A-OPEN-WIND").count(),
            3
        );
        assert!(d.texts.iter().any(|t| t.text.contains("茶室")));
        assert!(d
            .polylines
            .iter()
            .any(|p| p.layer == "A-ROOF" && p.closed && p.class == LineClass::Cut));
        assert_eq!(
            d.texts
                .iter()
                .filter(|t| t.layer == "A-MARK" && t.text == "A")
                .count(),
            2
        );
        for value in ["±0.000", "+3.300", "Ridge +4.700"] {
            assert!(d.texts.iter().any(|t| t.text == value))
        }
        assert!(d
            .texts
            .iter()
            .any(|t| t.rotation_deg == 90. && t.text == "3300"));
    }
    #[test]
    fn sheet_svg_escapes_text_and_plots_cut_fills() {
        let svg = export_sheet_svg(&sample());
        assert!(svg.starts_with("<svg xmlns=") && svg.ends_with("</svg>\n"));
        for value in [
            r#"viewBox="0 0 420 297""#,
            "A&amp;B &lt;Court&gt;",
            "<circle ",
            "stroke-dasharray=",
            r##"fill="#22272b""##,
            "<path d=",
        ] {
            assert!(svg.contains(value), "{value}")
        }
        assert!(!svg.contains("NaN"));
        assert_eq!(
            svg.matches("<text ").count(),
            svg.matches("</text>").count()
        );
    }
    #[test]
    fn pdf_font_literals_and_exact_stream_length() {
        let bytes = export_sheet_pdf(&sample());
        assert!(bytes.is_ascii());
        let s = std::str::from_utf8(&bytes).unwrap();
        assert!(s.starts_with("%PDF-1.4\n") && s.ends_with("%%EOF\n"));
        assert!(s.contains("/BaseFont /Helvetica ") && s.contains("/Subtype /Type1"));
        assert!(s.contains(r"\(1\)") && s.contains(r"\2610.000"));
        let length: usize = s
            .split_once("/Length ")
            .unwrap()
            .1
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let content = s
            .split_once("stream\n")
            .unwrap()
            .1
            .split_once("endstream")
            .unwrap()
            .0;
        assert_eq!(length, content.len());
        assert!(content.contains("h B") && content.contains(" c\n"));
    }
    #[test]
    fn pdf_xref_points_at_every_object() {
        let s = String::from_utf8(export_sheet_pdf(&sample())).unwrap();
        let offset: usize = s
            .rsplit_once("startxref\n")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let mut xref = s[offset..].lines();
        assert_eq!(xref.next(), Some("xref"));
        let count: usize = xref
            .next()
            .unwrap()
            .strip_prefix("0 ")
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(xref.next(), Some("0000000000 65535 f "));
        for i in 1..count {
            let line = xref.next().unwrap();
            assert_eq!(line.len(), 19);
            let pos: usize = line[..10].parse().unwrap();
            assert!(s[pos..].starts_with(&format!("{i} 0 obj\n")));
        }
        assert_eq!(xref.next(), Some("trailer"));
        assert!(s.contains(&format!("/Size {count} ")));
    }
    #[test]
    fn dxf_sheet_uses_mm_legal_groups_and_hatches() {
        let text = export_sheet_dxf_r2000(&sample());
        assert!(text.is_ascii() && text.ends_with("0\nEOF\n"));
        assert!(text.contains("9\n$ACADVER\n1\nAC1015\n"));
        assert!(text.contains("9\n$INSUNITS\n70\n4\n"));
        assert!(text.contains("9\n$LIMMAX\n10\n420\n20\n297\n"));
        for entity in ["HATCH", "TEXT", "CIRCLE", "ARC", "LWPOLYLINE"] {
            assert!(text.contains(&format!("0\n{entity}\n")));
        }
        let lines: Vec<_> = text.lines().collect();
        assert!(lines.len().is_multiple_of(2));
        let mut weights = vec![];
        for pair in lines.as_chunks::<2>().0 {
            let code = pair[0].parse::<i32>().unwrap();
            if code == 370 {
                weights.push(pair[1].parse::<i32>().unwrap())
            }
        }
        assert!(weights.contains(&snap_mm_to_dxf_370(0.13)));
        assert!(weights.iter().all(|w| DXF_LINEWEIGHT_TABLE.contains(w)));
    }
    #[test]
    fn sheet_fit_rescales_large_model_and_bar() {
        let mut b = block();
        for v in &mut b.vertices {
            v.x *= 20.
        }
        for edge in &mut b.edges {
            edge.a.x *= 20.;
            edge.b.x *= 20.;
        }
        let sheet =
            compose_architectural_sheet(&Document::default(), &[b], &SheetOptions::default());
        assert_eq!(sheet.scale_denominator, 1000.);
        assert!(sheet.drawing.texts.iter().any(|t| t.text == "1:1000"));
    }
    #[test]
    fn empty_model_is_a_printable_blank_sheet() {
        let sheet =
            compose_architectural_sheet(&Document::default(), &[], &SheetOptions::default());
        for s in [
            export_sheet_svg(&sheet),
            String::from_utf8(export_sheet_pdf(&sheet)).unwrap(),
            export_sheet_dxf_r2000(&sheet),
        ] {
            assert!(!s.contains("NaN") && !s.contains("inf") && !s.contains("-0.00 m"));
        }
    }
    #[test]
    fn hollow_cuts_remain_void_in_all_three_formats() {
        let mut sheet = sample();
        sheet.drawing = PlanDrawing2D::default();
        for inset in [0., 2.] {
            sheet.drawing.polylines.push(Polyline2D {
                points: Document::rect_loop(
                    20. + inset,
                    20. + inset,
                    30. - 2. * inset,
                    30. - 2. * inset,
                ),
                closed: true,
                class: LineClass::Cut,
                element_id: 57,
                layer: "A-ROOF".into(),
            })
        }
        let svg = export_sheet_svg(&sheet);
        assert_eq!(svg.matches("fill-rule=\"evenodd\"").count(), 1);
        assert!(svg.contains("ZM"));
        let pdf = String::from_utf8(export_sheet_pdf(&sheet)).unwrap();
        assert_eq!(pdf.matches("f*\n").count(), 1);
        sheet.drawing.polylines.reverse();
        for l in &mut sheet.drawing.polylines {
            l.points.push(l.points[0]);
        }
        let dxf = export_sheet_dxf_r2000(&sheet);
        assert!(dxf.contains("91\n2\n92\n3\n"));
        assert!(dxf.contains("92\n2\n72\n0\n73\n1\n93\n4\n"));
        assert_eq!(dxf.matches("93\n4\n").count(), 2);
    }
    #[test]
    fn flush_section_retains_fills_and_strokes_contacts_once() {
        let make = |id, kind, x, lo, hi| {
            BodyMesh::from_box(
                id,
                "cut",
                kind,
                [255; 4],
                Vec3d::new(x, 0., lo),
                Vec3d::new(6000. - x, 4000., hi),
            )
        };
        let bodies = [
            make(1, ElementCategory::Slab, 0., -200., 0.),
            make(2, ElementCategory::Wall, 1000., 0., 3300.),
            make(3, ElementCategory::Roof, 0., 3300., 3500.),
        ];
        let mut s = compose_architectural_sheet(
            &Document::default(),
            &bodies,
            &SheetOptions {
                section_y_mm: 9000.,
                cut_z_mm: f64::NAN,
                ..SheetOptions::default()
            },
        );
        assert!(s
            .drawing
            .texts
            .iter()
            .any(|t| t.text.contains("Floor Plan (+1.465m)")));
        assert_eq!(s.drawing.texts.iter().filter(|t| t.text == "A").count(), 2);
        // Keep only the actual model cuts to count their exported fills.
        s.drawing
            .polylines
            .retain(|p| p.class == LineClass::Cut && p.layer != "A-MARK");
        assert_eq!(s.drawing.polylines.len(), 4);
        assert!(s.drawing.polylines.iter().all(|p| p.closed));
        let groups = sheet::cut_groups(&s.drawing);
        assert_eq!(groups.len(), 4);
        assert_eq!(
            groups.iter().filter(|g| g[0].layer == "A-WALL-CUT").count(),
            2
        );
        let length: f64 = sheet::strokes(&s.drawing)
            .iter()
            .map(|p| {
                p.points
                    .iter()
                    .zip(p.points.iter().cycle().skip(1))
                    .take(p.points.len() - usize::from(!p.closed))
                    .map(|(a, b)| a.distance(*b))
                    .sum::<f64>()
            })
            .sum();
        // Plan 160, slab and roof 124 each, wall 146 less two 40 mm contacts.
        assert!((length - 474.).abs() < 1e-8, "{length}");
        assert_eq!(
            export_sheet_svg(&s)
                .matches("fill-rule=\"evenodd\"")
                .count(),
            4
        );
        assert_eq!(
            String::from_utf8(export_sheet_pdf(&s))
                .unwrap()
                .matches("f*\n")
                .count(),
            4
        );
        assert_eq!(export_sheet_dxf_r2000(&s).matches("0\nHATCH\n").count(), 4);
    }

    #[test]
    fn crowded_bubbles_clear_each_other_title_and_section_marker() {
        let mut doc = Document::default();
        for i in 0..4 {
            let mut post = example().elements[&3].clone();
            if let BimElement::Column { center, id, .. } = &mut post {
                *id = i + 1;
                *center = Vec2d::new(2500. + 200. * i as f64, 3600. + 200. * i as f64);
            }
            doc.elements.insert(post.id(), post);
        }
        let m = BodyMesh::from_box(
            10,
            "floor",
            ElementCategory::Slab,
            [255; 4],
            Vec3d::ZERO,
            Vec3d::new(6000., 8800., 3000.),
        );
        let s = compose_architectural_sheet(&doc, &[m], &SheetOptions::default());
        assert_eq!(s.drawing.circles.len(), 8);
        let marker = s
            .drawing
            .texts
            .iter()
            .find(|t| t.text == "A" && t.layer == "A-MARK" && t.position.x > 112.)
            .unwrap();
        for (i, c) in s.drawing.circles.iter().enumerate() {
            assert!(c.center.y + c.radius < 282.);
            assert!(marker.position.x > c.center.x + c.radius);
            for other in &s.drawing.circles[..i] {
                assert!(c.center.distance(other.center) >= c.radius + other.radius);
            }
        }
    }

    #[test]
    fn invalid_primitives_are_skipped_and_full_arcs_are_drawn() {
        let mut s = sample();
        let d = &mut s.drawing;
        *d = PlanDrawing2D::default();
        let bad = Vec2d::splat(f64::NAN);
        d.line(bad, Vec2d::ZERO, "A-NOTE");
        d.text(Vec2d::ZERO, "discard".into(), 1., f64::INFINITY, "A-TITLE");
        d.circles.push(Circle2D {
            center: bad,
            radius: 1.,
            layer: "A-NOTE".into(),
        });
        for points in [vec![], vec![Vec2d::ONE], vec![Vec2d::ZERO, bad]] {
            d.polylines.push(Polyline2D {
                points,
                closed: false,
                layer: "A-ROOF".into(),
                class: LineClass::Projection,
                element_id: 1,
            });
        }
        for end_deg in [0., 360., f64::NAN] {
            d.arcs.push(Arc2D {
                center: Vec2d::ONE,
                radius: 1.,
                start_deg: 0.,
                end_deg,
                layer: "A-NOTE".into(),
            });
        }
        let svg = export_sheet_svg(&s);
        let pdf = String::from_utf8(export_sheet_pdf(&s)).unwrap();
        for out in [&svg, &pdf] {
            for forbidden in ["NaN", "inf", "discard", "<polyline", "<line "] {
                assert!(!out.contains(forbidden));
            }
        }
        assert_eq!(svg.matches("<circle ").count(), 1);
        assert!(!svg.contains("<path "));
        assert_eq!(pdf.matches(" c\n").count(), 4);
        assert_eq!(pdf.matches(" m\n").count(), 1);
        assert!(!pdf.contains(" w\nS\n"));
    }

    #[test]
    fn winansi_and_fallback_labels_fit_original_width() {
        let mut s = sample();
        s.drawing = PlanDrawing2D::default();
        s.drawing
            .text(Vec2d::ONE, "Müller's".into(), 4., 0., "A-TITLE");
        s.drawing.text(Vec2d::ONE, "张工".into(), 4., 0., "A-TITLE");
        assert!(export_sheet_svg(&s).contains("Müller&apos;s"));
        let pdf = String::from_utf8(export_sheet_pdf(&s)).unwrap();
        assert!(pdf.contains(r"M\374ller's"));
        let label = pdf.lines().find(|l| l.contains("[label]")).unwrap();
        let height: f64 = label.split_whitespace().nth(2).unwrap().parse().unwrap();
        assert!(height > 0. && height < 4.);
    }
    #[test]
    fn stitched_wall_hatches_are_scoped_to_the_viewport() {
        let mut walls = vec![];
        for i in 0..2 {
            let x = 3000. * i as f64;
            let mut m = BodyMesh::from_box(
                i + 1,
                "joined",
                ElementCategory::Wall,
                [255; 4],
                Vec3d::new(x, 0., 0.),
                Vec3d::new(x + 3000., 200., 3300.),
            );
            let contact = m
                .faces
                .iter_mut()
                .find(|f| f.outer_loop.iter().all(|p| p.x == 3000.))
                .unwrap();
            contact.internal_contact = true;
            walls.push(m);
        }
        let s = compose_architectural_sheet(&Document::default(), &walls, &SheetOptions::default());
        let cuts: Vec<_> = s
            .drawing
            .polylines
            .iter()
            .filter(|p| p.layer == "A-WALL-CUT")
            .collect();
        assert_eq!(cuts.len(), 2);
        assert!(cuts.iter().all(|p| p.closed && p.points.len() == 4));
        assert_ne!(cuts[0].element_id, cuts[1].element_id);
        let dxf = export_sheet_dxf_r2000(&s);
        assert_eq!(dxf.matches("8\nA-WALL-CUT\n100\nAcDbHatch\n").count(), 2);
    }
}
