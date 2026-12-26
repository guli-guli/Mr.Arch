use super::*;
use NodeKind::*;
use PortValue as V;
#[test]
fn cycle_and_missing_nodes_are_explicit_errors() {
    let mut graph = NodeGraph::new("Two");
    let a = graph.add_node(NumberSlider);
    let b = graph.add_node(NumberSlider);
    graph.connect(a, b, "value").unwrap();
    graph.connect(b, a, "value").unwrap();
    assert!(matches!(graph.evaluate(), Err(GraphError::Cycle)));
    graph.nodes.remove(&b);
    assert!(matches!(graph.evaluate(), Err(GraphError::MissingNode(_))));
}
#[test]
fn lacing_empty_inputs_are_absorbing() {
    for mode in [
        LacingMode::Shortest,
        LacingMode::Longest,
        LacingMode::CrossReference,
    ] {
        assert!(lace_inputs(
            &[V::List(vec![]), V::Number(1.), V::List(vec![V::Int(7)])],
            mode
        )
        .unwrap()
        .is_empty())
    }
}
#[test]
fn lacing_repeats_last_and_orders_cartesian_rows() {
    let l = [
        V::List(vec![V::Int(1), V::Int(2)]),
        V::Int(10),
        V::List(vec![V::Int(3), V::Int(4), V::Int(5)]),
    ];
    assert_eq!(lace_inputs(&l, LacingMode::Shortest).unwrap().len(), 2);
    assert_eq!(
        lace_inputs(&l, LacingMode::Longest).unwrap()[2],
        vec![V::Int(2), V::Int(10), V::Int(5)]
    );
    let rows = lace_inputs(&l, LacingMode::CrossReference).unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[3], vec![V::Int(2), V::Int(10), V::Int(3)]);
}
#[test]
fn incremental_cache_recomputes_only_affected_branch() {
    let mut graph = NodeGraph::new("Area");
    let slider = graph.add_node(NumberSlider);
    let rect = graph.add_node(Rect2D);
    let area = graph.add_node(AreaMeasureNode);
    graph.add_node(Grid2D);
    graph.connect(slider, rect, "width").unwrap();
    graph.connect(rect, area, "curve").unwrap();
    graph.set_slider(slider, 1000.).unwrap();
    assert_eq!(graph.evaluate().unwrap().stats.recomputed_nodes, 4);
    assert_eq!(graph.evaluate().unwrap().stats.cached_nodes, 4);
    graph.set_slider(slider, 2000.).unwrap();
    let result = graph.evaluate().unwrap();
    assert_eq!(
        result.stats,
        EvalStats {
            cached_nodes: 1,
            recomputed_nodes: 3,
            total_nodes: 4
        }
    );
    assert_eq!(result.outputs[&area], V::Number(0.6));
}
#[test]
fn preset_is_clean_and_all_hosts_resolve_with_existing_document_ids() {
    let g = preset_courtyard_pavilion_graph();
    let mut d = Document::default();
    d.next_element_id = 800;
    let report = g.bake_to_document(&mut d).unwrap();
    assert!(report.warnings.is_empty());
    assert_eq!(report.added_ids.len(), 28);
    assert!((report.gross_floor_area_m2 - 143.14).abs() < 1e-8);
    assert_eq!(
        d.elements
            .values()
            .filter(|e| matches!(e, BimElement::Column { circular: true, .. }))
            .count(),
        12
    );
    assert_eq!(
        d.elements
            .values()
            .filter(|e| matches!(
                e,
                BimElement::Roof {
                    roof_kind: RoofKind::Gable { .. },
                    ..
                }
            ))
            .count(),
        1
    );
    for e in d.elements.values() {
        if let BimElement::Opening { host_wall_id, .. } = e {
            assert!(matches!(
                d.elements.get(host_wall_id),
                Some(BimElement::Wall { .. })
            ));
        }
    }
}
#[test]
fn rebaking_preserves_ids_and_undo_redo_restores_manifest() {
    let mut g = preset_courtyard_pavilion_graph();
    let mut d = Document::default();
    g.bake_to_document(&mut d).unwrap();
    let manifest = d.bake_manifest.clone();
    let report = g.bake_to_document(&mut d).unwrap();
    assert_eq!(report.revision, 1);
    assert!(report.modified_ids.is_empty());
    g.set_slider(1, 3800.).unwrap();
    let report = g.bake_to_document(&mut d).unwrap();
    assert!(report.added_ids.is_empty());
    assert_eq!(report.modified_ids.len(), 16);
    assert_eq!(d.bake_manifest, manifest);
    d.undo().unwrap();
    d.undo().unwrap();
    assert!(d.bake_manifest.entries.is_empty());
    d.redo().unwrap();
    assert_eq!(d.bake_manifest, manifest);
}
#[test]
fn deleting_owned_rows_does_not_remove_other_graphs() {
    let mut g = NodeGraph::new("Grid");
    let id = g.add_node(ColumnGridNode);
    let mut other = NodeGraph::new("Other");
    other.add_node(WallNode);
    let mut d = Document::default();
    other.bake_to_document(&mut d).unwrap();
    g.set_input(id, "nx", V::Int(4)).unwrap();
    g.bake_to_document(&mut d).unwrap();
    g.set_input(id, "nx", V::Int(0)).unwrap();
    let r = g.bake_to_document(&mut d).unwrap();
    assert_eq!(r.removed_ids.len(), 4);
    assert_eq!(d.elements.len(), 1);
    assert_eq!(d.bake_manifest.entries[0].graph_id, "Other")
}
#[test]
fn validation_rolls_back_elements_and_manifest() {
    let mut g = preset_courtyard_pavilion_graph();
    let mut d = Document::default();
    g.bake_to_document(&mut d).unwrap();
    let snapshot = d.clone();
    g.set_slider(1, -1.).unwrap();
    assert!(g.bake_to_document(&mut d).is_err());
    assert_eq!(d.elements, snapshot.elements);
    assert_eq!(d.bake_manifest, snapshot.bake_manifest);
    assert_eq!(d.revision, snapshot.revision)
}
#[test]
fn json_round_trip_excludes_cache() {
    let g = preset_courtyard_pavilion_graph();
    let first = g.evaluate().unwrap();
    let json = g.to_json().unwrap();
    assert!(!json.contains("cache"));
    let loaded = NodeGraph::from_json(&json).unwrap();
    let second = loaded.evaluate().unwrap();
    assert_eq!(first.outputs, second.outputs);
    assert_eq!(second.stats.cached_nodes, 0)
}
#[test]
fn concave_extrusion_is_a_bakeable_direct_solid() {
    let mut g = NodeGraph::new("Solid");
    let id = g.add_node(ExtrudeSolidNode);
    let profile = vec![
        (0., 0.),
        (200., 0.),
        (200., 100.),
        (100., 100.),
        (100., 200.),
        (0., 200.),
    ];
    g.set_input(
        id,
        "curve",
        V::Polyline(profile.into_iter().map(Vec2d::from).collect()),
    )
    .unwrap();
    g.set_input(id, "height", V::Number(120.)).unwrap();
    let mut d = Document::default();
    g.bake_to_document(&mut d).unwrap();
    let BimElement::DirectSolid { id, mesh, .. } = &d.elements[&1] else {
        panic!()
    };
    assert_eq!(*id, mesh.element_id);
    assert_eq!(mesh.faces.len(), 8);
    assert!((mesh.volume_mm3() - 3600000.).abs() < 1e-6)
}
#[test]
fn typed_inputs_and_lists_flow_into_columns() {
    let mut graph = NodeGraph::new("Grid");
    let point = graph.add_node(Point2D);
    let array = graph.add_node(PolarArray);
    let post = graph.add_node(ColumnGridNode);
    graph.set_input(point, "x", V::Number(1200.)).unwrap();
    graph.set_input(array, "count", V::Int(6)).unwrap();
    graph.connect(point, array, "origin").unwrap();
    graph.connect(array, post, "origin").unwrap();
    let mut d = Document::default();
    graph.bake_to_document(&mut d).unwrap();
    assert_eq!(d.elements.len(), 6);
    graph.set_input(point, "x", V::Bool(false)).unwrap();
    assert!(matches!(graph.evaluate(), Err(GraphError::Input(_))));
}
#[test]
fn story_repeater_creates_missing_levels_in_same_undo_step() {
    let mut g = NodeGraph::new("Floors");
    let wall = g.add_node(WallNode);
    let repeat = g.add_node(StoryRepeaterNode);
    g.connect(wall, repeat, "element").unwrap();
    g.set_input(repeat, "count", V::Int(2)).unwrap();
    let mut doc = Document::default();
    assert_eq!(g.bake_to_document(&mut doc).unwrap().added_ids.len(), 3);
    assert_eq!(doc.story_elevation(3), 6600.);
    assert!(matches!(
        doc.elements[&3],
        BimElement::Wall { story_id: 3, .. }
    ));
    assert_eq!(g.bake_to_document(&mut doc).unwrap().revision, 1);
    doc.undo().unwrap();
    assert_eq!(doc.stories.len(), 1);
    assert!(doc.elements.is_empty())
}
#[test]
fn failed_bake_does_not_cascade_into_a_manual_opening() {
    let mut g = NodeGraph::new("Walls");
    let wall = g.add_node(WallNode);
    let mut d = Document::default();
    g.bake_to_document(&mut d).unwrap();
    d.apply_op(Op::AddElement {
        element: BimElement::Opening {
            id: 2,
            name: "Manual".into(),
            host_wall_id: 1,
            opening_kind: OpeningKind::Door,
            offset_along_mm: 1500.,
            width_mm: 900.,
            height_mm: 2100.,
            sill_height_mm: 0.,
            swing_positive: true,
        },
    })
    .unwrap();
    g.nodes.remove(&wall);
    assert!(matches!(
        g.bake_to_document(&mut d),
        Err(GraphError::Conflict(_))
    ));
    assert_eq!(d.elements.len(), 2);
    assert_eq!(d.revision, 2)
}

#[test]
fn non_finite_inputs_are_rejected_before_storage() {
    let mut g = NodeGraph::new("finite");
    let n = g.add_node(NumberSlider);
    g.set_slider(n, 42.).unwrap();
    let before = g.to_json().unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(g.set_slider(n, bad).is_err());
        for value in [
            V::Number(bad),
            V::Vec3(Vec3d::splat(bad)),
            V::Polyline(vec![Vec2d::splat(bad)]),
            V::List(vec![V::Vec2(Vec2d::splat(bad))]),
        ] {
            assert!(g.set_input(n, "value", value).is_err());
        }
    }
    assert_eq!(g.to_json().unwrap(), before);
    g.nodes
        .get_mut(&n)
        .unwrap()
        .inputs
        .insert("value".into(), V::Number(f64::NAN));
    assert!(g.evaluate().is_err() && g.to_json().is_err());
}

#[test]
fn polygon_points_absorb_empty_grid_and_require_three_vertices() {
    let mut g = NodeGraph::new("polygon");
    let grid = g.add_node(Grid2D);
    let poly = g.add_node(Polygon2D);
    g.connect(grid, poly, "points").unwrap();
    g.set_input(grid, "nx", V::Int(0)).unwrap();
    for mode in [
        LacingMode::Shortest,
        LacingMode::Longest,
        LacingMode::CrossReference,
    ] {
        g.nodes.get_mut(&poly).unwrap().lacing = mode;
        assert_eq!(g.evaluate().unwrap().outputs[&poly], V::List(vec![]));
    }
    for nx in [1, 2] {
        g.set_input(grid, "nx", V::Int(nx)).unwrap();
        assert!(g.evaluate().is_err());
    }
}

#[test]
fn closed_profiles_extrude_and_offset_without_inversion_or_extra_creases() {
    let mut g = NodeGraph::new("profile");
    let off = g.add_node(OffsetCurve);
    let solid = g.add_node(ExtrudeSolidNode);
    let mut ring = Document::rect_loop(0., 0., 1000., 1000.);
    ring.insert(1, Vec2d::new(500., 0.));
    ring.push(ring[0]);
    for n in [off, solid] {
        g.set_input(n, "curve", V::Polyline(ring.clone())).unwrap();
    }
    g.set_input(off, "delta", V::Number(100.)).unwrap();
    let out = g.evaluate().unwrap();
    let V::Polyline(p) = &out.outputs[&off] else {
        panic!()
    };
    assert_eq!(polygon_area_2d(p), 1440000.);
    let V::Mesh(m) = &out.outputs[&solid] else {
        panic!()
    };
    assert!(m.normals.iter().all(|n| n.is_finite()));
    assert_eq!(m.edges.iter().filter(|e| e.a.z != e.b.z).count(), 4);
    for delta in [-500., -600.] {
        g.set_input(off, "delta", V::Number(delta)).unwrap();
        assert!(g.evaluate().is_err());
    }
    let crossing = vec![(0., 0.), (300., 200.), (0., 200.), (200., 0.)]
        .into_iter()
        .map(Vec2d::from)
        .collect();
    g.set_input(off, "curve", V::Polyline(crossing)).unwrap();
    g.set_input(off, "delta", V::Number(0.)).unwrap();
    assert!(g.evaluate().is_err());
}

#[test]
fn mesh_wires_use_cached_revisions_and_story_elevations() {
    let mut g = NodeGraph::new("repeat");
    let rect = g.add_node(Rect2D);
    let solid = g.add_node(ExtrudeSolidNode);
    let roof = g.add_node(RoofNode);
    for source in [solid, roof] {
        let repeat = g.add_node(StoryRepeaterNode);
        g.connect(rect, source, "curve").unwrap();
        g.connect(source, repeat, "element").unwrap();
        g.set_input(repeat, "count", V::Int(2)).unwrap();
    }
    let slider = g.add_node(NumberSlider);
    g.evaluate().unwrap();
    g.set_slider(slider, 3.).unwrap();
    assert_eq!(g.evaluate().unwrap().stats.recomputed_nodes, 1);
    g.set_input(rect, "width", V::Number(600.)).unwrap();
    assert_eq!(g.evaluate().unwrap().stats.recomputed_nodes, 5);
    let mut doc = Document::default();
    doc.stories.get_mut(&1).unwrap().height_mm = 4200.;
    doc.stories.insert(
        2,
        Story {
            id: 2,
            name: "2F".into(),
            elevation_mm: 4200.,
            height_mm: 3700.,
        },
    );
    g.bake_to_document(&mut doc).unwrap();
    assert_eq!(doc.elements.len(), 6);
    for e in doc.elements.values() {
        match e {
            BimElement::DirectSolid {
                mesh, id, story_id, ..
            } => {
                let base = doc.story_elevation(*story_id);
                assert_eq!(*id, mesh.element_id);
                assert_eq!(mesh.bbox().unwrap().min.z, base);
                assert!(mesh
                    .faces
                    .iter()
                    .flat_map(|f| &f.outer_loop)
                    .all(|p| p.z >= base));
                assert!(mesh.edges.iter().all(|e| e.a.z >= base && e.b.z >= base));
            }
            BimElement::Roof {
                story_id,
                base_elevation_mm,
                ..
            } => assert_eq!(*base_elevation_mm, 3200. + doc.story_elevation(*story_id)),
            _ => panic!(),
        }
    }
    assert_eq!(doc.story_elevation(3), 7900.);
}

#[test]
fn deleted_and_reassigned_manifest_ids_are_not_reused_or_removed() {
    let mut g = NodeGraph::new("grid");
    let n = g.add_node(ColumnGridNode);
    g.set_input(n, "nx", V::Int(4)).unwrap();
    let mut d = Document::default();
    g.bake_to_document(&mut d).unwrap();
    d.apply_op(Op::RemoveElement { id: 4 }).unwrap();
    let rev = d.revision;
    g.set_input(n, "nx", V::Int(3)).unwrap();
    assert_eq!(g.bake_to_document(&mut d).unwrap().revision, rev);
    assert_eq!(d.bake_manifest.entries.len(), 3);
    d.undo().unwrap();
    assert!(d.elements.contains_key(&4));
    let mut manual = d.elements[&2].clone();
    if let BimElement::Column { center, .. } = &mut manual {
        center.x += 123.;
    }
    d.apply_op(Op::RemoveElement { id: 2 }).unwrap();
    d.apply_op(Op::AddElement {
        element: manual.clone(),
    })
    .unwrap();
    let mut g = NodeGraph::from_json(&g.to_json().unwrap()).unwrap();
    let report = g.bake_to_document(&mut d).unwrap();
    assert_eq!(report.added_ids, vec![5]);
    assert_eq!(d.elements[&2], manual);
    d.apply_op(Op::RemoveElement { id: 5 }).unwrap();
    assert_eq!(g.bake_to_document(&mut d).unwrap().added_ids, vec![6]);
    g.set_input(n, "nx", V::Int(0)).unwrap();
    g.bake_to_document(&mut d).unwrap();
    assert_eq!(d.elements[&2], manual);
}

#[test]
fn slider_drag_amends_one_transaction_and_rejects_stale_revision() {
    let mut g = NodeGraph::new("drag");
    let n = g.add_node(WallNode);
    let mut doc = Document::default();
    g.bake_to_document(&mut doc).unwrap();
    for height in [3500., 3900.] {
        g.set_input(n, "height", V::Number(height)).unwrap();
        let rev = doc.revision;
        g.amend_bake_to_document(&mut doc, rev).unwrap();
        assert!(matches!(doc.elements[&1],BimElement::Wall{height_mm,..} if height_mm==height));
    }
    assert!(g.amend_bake_to_document(&mut doc, 1).is_err());
    doc.undo().unwrap();
    assert!(doc.elements.is_empty() && doc.bake_manifest.entries.is_empty());
}

#[test]
fn persisted_bake_evidence_allows_parametric_updates_after_reload() {
    let g = preset_courtyard_pavilion_graph();
    let mut doc = Document::default();
    g.bake_to_document(&mut doc).unwrap();
    let mut graph = NodeGraph::from_json(&g.to_json().unwrap()).unwrap();
    let mut doc: Document = serde_json::from_str(&serde_json::to_string(&doc).unwrap()).unwrap();
    graph.set_slider(1, 3500.).unwrap();
    let delta = graph.bake_to_document(&mut doc).unwrap();
    assert!(delta.added_ids.is_empty());
    assert_eq!(delta.modified_ids.len(), 16);
}

#[test]
fn repeated_direct_element_keeps_explicit_spacing_and_validates_nested_mesh() {
    let mut g = NodeGraph::new("copies");
    let n = g.add_node(StoryRepeaterNode);
    let mut mesh = BodyMesh::from_box(
        8,
        "Solid",
        ElementCategory::DirectSolid,
        [255; 4],
        Vec3d::ZERO,
        Vec3d::splat(200.),
    );
    let value = |mesh| {
        V::Element(BimElement::DirectSolid {
            id: 8,
            name: "Solid".into(),
            story_id: 1,
            layer: "Solids".into(),
            mesh,
        })
    };
    g.set_input(n, "element", value(mesh.clone())).unwrap();
    g.set_input(n, "spacing", V::Number(5100.)).unwrap();
    mesh.edges[0].normal_a = Some(Vec3d::splat(f64::INFINITY));
    assert!(g.set_input(n, "element", value(mesh)).is_err());
    let mut d = Document::default();
    g.bake_to_document(&mut d).unwrap();
    let BimElement::DirectSolid { story_id, mesh, .. } = &d.elements[&1] else {
        panic!()
    };
    assert_eq!(*story_id, 2);
    assert_eq!(mesh.bbox().unwrap().min.z, 5100.);
}

#[test]
fn vault_bakes_without_warnings_and_updates_in_place() {
    let mut g = preset_nurbs_vault_pavilion_graph();
    let mut doc = Document::default();
    let report = g.bake_to_document(&mut doc).unwrap();
    assert!(report.warnings.is_empty());
    assert_eq!(report.added_ids.len(), 13);
    let (&id, BimElement::NurbsSurface { surface, .. }) = doc
        .elements
        .iter()
        .find(|(_, e)| matches!(e, BimElement::NurbsSurface { .. }))
        .unwrap()
    else {
        unreachable!()
    };
    assert!(surface.is_valid_shape() && surface.thickness_mm > 0.);
    assert!(surface.weight_grid.iter().flatten().any(|w| *w < 1.));
    assert!(surface.control_grid[2][6].z > surface.control_grid[2][0].z);
    assert!(g.bake_to_document(&mut doc).unwrap().added_ids.is_empty());
    g.set_slider(2, 1300.).unwrap();
    assert_eq!(g.bake_to_document(&mut doc).unwrap().modified_ids, vec![id]);
}
#[test]
fn circle_list_laces_into_loft_and_roundtrips() {
    let mut g = NodeGraph::new("rings");
    let c = g.add_node(NodeKind::NurbsCircleNode);
    g.set_input(
        c,
        "center",
        PortValue::List(vec![
            PortValue::Vec3(Vec3d::ZERO),
            PortValue::Vec3(Vec3d::Z * 3000.),
        ]),
    )
    .unwrap();
    let loft = g.add_node(NodeKind::NurbsLoftNode);
    g.connect(c, loft, "curves").unwrap();
    let g = NodeGraph::from_json(&g.to_json().unwrap()).unwrap();
    let mut doc = Document::default();
    assert_eq!(g.bake_to_document(&mut doc).unwrap().added_ids.len(), 1);
    assert!(
        matches!(&doc.elements[&1],BimElement::NurbsSurface{surface,..} if surface.control_grid.len()==9)
    );
}
#[test]
fn arc_and_interpolation_are_curve_values() {
    let mut g = NodeGraph::new("profiles");
    let arc = g.add_node(NodeKind::NurbsArcNode);
    let curve = g.add_node(NodeKind::NurbsInterpCrvNode);
    g.set_input(
        curve,
        "points",
        PortValue::List(
            [Vec3d::X, Vec3d::ZERO, Vec3d::Y]
                .map(PortValue::Vec3)
                .to_vec(),
        ),
    )
    .unwrap();
    let ev = g.evaluate().unwrap();
    for (id, degree) in [(arc, 2), (curve, 3)] {
        assert!(matches!(&ev.outputs[&id],PortValue::NurbsCurve(c) if c.degree==degree))
    }
    g.set_input(arc, "radius", PortValue::Number(-2.)).unwrap();
    assert!(g.evaluate().is_err());
}

#[test]
fn vault_drag_crosses_initial_value_and_remains_one_undo_step() {
    let mut g = preset_nurbs_vault_pavilion_graph();
    let mut doc = Document::default();
    g.bake_to_document(&mut doc).unwrap();
    let initial = doc.elements.clone();
    for e in initial.values() {
        if let BimElement::Column {
            center, width_mm, ..
        } = e
        {
            assert!(center.y >= width_mm / 2. && center.y + width_mm / 2. <= 9000.);
        }
    }
    g.set_slider(1, 3500.).unwrap();
    g.bake_to_document(&mut doc).unwrap();
    for h in [3600., 3300., 3400.] {
        g.set_slider(1, h).unwrap();
        let rev = doc.revision;
        g.amend_bake_to_document(&mut doc, rev).unwrap();
        assert_eq!(doc.elements == initial, h == 3300.);
    }
    let final_state = doc.elements.clone();
    doc.undo().unwrap();
    assert_eq!(doc.elements, initial);
    doc.redo().unwrap();
    assert_eq!(doc.elements, final_state);
}

#[test]
fn empty_nurbs_aggregates_absorb_inputs() {
    let mut g = NodeGraph::new("empty");
    let c = g.add_node(NurbsInterpCrvNode);
    g.set_input(c, "points", V::List(vec![])).unwrap();
    let loft = g.add_node(NurbsLoftNode);
    g.connect(c, loft, "curves").unwrap();
    let result = g.evaluate().unwrap();
    for id in [c, loft] {
        assert_eq!(result.outputs[&id], V::List(vec![]));
    }
}
