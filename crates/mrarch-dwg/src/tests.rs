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
