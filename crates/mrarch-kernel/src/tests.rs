use super::*;

fn wall(id: u64, a: (f64, f64), b: (f64, f64)) -> BimElement {
    BimElement::Wall {
        id,
        name: "Wall".into(),
        story_id: 1,
        layer: "Walls".into(),
        start: a.into(),
        end: b.into(),
        thickness_mm: 200.,
        height_mm: 3000.,
        base_offset_mm: 0.,
        justification: WallJustification::Center,
        exterior_side_left: true,
        material: String::new(),
    }
}
fn opening(
    id: u64,
    opening_kind: OpeningKind,
    offset_along_mm: f64,
    sill_height_mm: f64,
    height_mm: f64,
) -> BimElement {
    BimElement::Opening {
        id,
        name: "Opening".into(),
        host_wall_id: 1,
        opening_kind,
        offset_along_mm,
        width_mm: 1000.,
        height_mm,
        sill_height_mm,
        swing_positive: true,
    }
}
fn build(elements: Vec<BimElement>) -> Vec<BodyMesh> {
    let mut doc = Document::default();
    doc.apply_op(Op::Batch {
        ops: elements
            .into_iter()
            .map(|element| Op::AddElement { element })
            .collect(),
    })
    .unwrap();
    let bodies = DocumentTessellator.try_tessellate_document(&doc).unwrap();
    for m in &bodies {
        assert_eq!(m.vertices.len(), m.normals.len());
        let mut balance = Vec3d::ZERO;
        let mut incidence = BTreeMap::new();
        let key = |p: Vec3d| (p / EPS).round().to_array().map(|x| x as i64);
        for tri in &m.triangles {
            let [a, b, c] = tri.map(|i| m.vertices[i as usize]);
            let n = (b - a).cross(c - a);
            assert!(n.dot(m.normals[tri[0] as usize]) > 0.);
            balance += n;
            for (p, q) in pairs(&[key(a), key(b), key(c)]) {
                let entry = incidence.entry((p.min(q), p.max(q))).or_insert((0, 0));
                entry.0 += 1;
                entry.1 += if p < q { 1 } else { -1 };
            }
        }
        for (edge, count) in incidence {
            assert_eq!(count, (2, 0), "non-manifold edge {edge:?} on {}", m.name)
        }
        assert!(
            balance.length() < 1e-4,
            "{} has an open shell: {balance:?}",
            m.name
        );
    }
    bodies
}
fn approx(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-4, "{a} vs {b}")
}
fn cube() -> BodyMesh {
    BodyMesh::from_box(
        1,
        "Cube",
        ElementCategory::DirectSolid,
        [255; 4],
        Vec3d::ZERO,
        Vec3d::splat(1000.),
    )
}
#[test]
fn miter_has_paired_hidden_contacts_and_no_double_volume() {
    let ms = build(vec![
        wall(1, (0., 0.), (4000., 0.)),
        wall(2, (4000., 0.), (4000., 4000.)),
    ]);
    for m in &ms {
        approx(m.volume_mm3(), 4000. * 200. * 3000.);
        let f = m.faces.iter().find(|f| f.internal_contact).unwrap();
        for p in &f.outer_loop {
            approx(p.x + p.y, 4000.)
        }
    }
    let hit = raycast_bodies(&ms, Vec3d::new(3500., 0., 10.), Vec3d::X).unwrap();
    approx(hit.distance, 600.);
}
#[test]
fn acute_and_short_wings_never_protrude() {
    for end in [(4000., 100.), (0., 50.)] {
        let m = build(vec![wall(1, (0., 0.), (4000., 0.)), wall(2, (0., 0.), end)]);
        for b in m {
            let bounds = b.bbox().unwrap();
            assert!(bounds.min.x >= -100.001 && bounds.max.x <= 4100.001);
            assert!(bounds.max.y <= 200.001);
        }
    }
}
#[test]
fn t_junction_trims_branch_and_splits_the_host_face() {
    let ms = build(vec![
        wall(1, (0., 0.), (4000., 0.)),
        wall(2, (2200., 3000.), (2200., 0.)),
    ]);
    for m in &ms {
        assert_eq!(m.faces.iter().filter(|f| f.internal_contact).count(), 1);
    }
    approx(ms[1].bbox().unwrap().min.y, 100.);
    approx(ms[1].volume_mm3(), 2900. * 200. * 3000.);
}
#[test]
fn justification_does_not_shift_baseline_stations() {
    for (j, lo) in [
        (WallJustification::Left, 0.),
        (WallJustification::Center, -100.),
        (WallJustification::Right, -200.),
    ] {
        let mut w = wall(1, (0., 0.), (5000., 0.));
        if let BimElement::Wall { justification, .. } = &mut w {
            *justification = j;
        }
        let ms = build(vec![w, opening(2, OpeningKind::Window, 1700., 500., 1200.)]);
        approx(ms[0].bbox().unwrap().min.y, lo);
        assert_eq!(
            ms[1].bbox().unwrap().center().truncate(),
            Vec2d::new(1700., lo + 100.)
        )
    }
}
#[test]
fn stacked_windows_full_height_door_and_open_arch() {
    let ms = build(vec![
        wall(1, (0., 0.), (6000., 0.)),
        opening(2, OpeningKind::Window, 4500., 1800., 900.),
        opening(3, OpeningKind::Door, 1000., 0., 3000.),
        opening(4, OpeningKind::Archway, 2700., 0., 2200.),
        opening(5, OpeningKind::Window, 4500., 300., 1100.),
    ]);
    assert_eq!(ms.len(), 4);
    assert_eq!(ms[1].category, ElementCategory::DoorLeaf);
    assert_eq!(ms[2].category, ElementCategory::Glazing);
    approx(ms[0].volume_mm3(), (18. - 3. - 2.2 - 2.) * 1e6 * 200.);
    for (x, z) in [(1000., 1.), (1000., 2999.), (4500., 2000.), (2700., 900.)] {
        assert!(raycast_bodies(&ms[..1], Vec3d::new(x, -500., z), Vec3d::Y).is_none());
    }
    let sill = raycast_bodies(&ms[..1], Vec3d::new(4500., 0., 800.), Vec3d::NEG_Z).unwrap();
    approx(sill.distance, 500.);
    assert_eq!(sill.normal, Vec3d::Z);
}
#[test]
fn overlapping_cuts_subtract_only_their_union() {
    let ms = build(vec![
        wall(1, (0., 0.), (4000., 0.)),
        opening(2, OpeningKind::Archway, 1500., 0., 2500.),
        opening(3, OpeningKind::Archway, 2000., 0., 2500.),
    ]);
    approx(ms[0].volume_mm3(), (12e6 - 1500. * 2500.) * 200.);
}
#[test]
fn stepped_height_creates_contact_only_at_common_elevations() {
    let mut w = wall(2, (4000., 0.), (4000., 3000.));
    if let BimElement::Wall { height_mm, .. } = &mut w {
        *height_mm = 1600.;
    }
    let m = build(vec![wall(1, (0., 0.), (4000., 0.)), w]);
    let step: f64 = m
        .iter()
        .flat_map(|m| &m.edges)
        .filter(|e| {
            [e.a, e.b]
                .iter()
                .all(|p| (p.z - 1600.).abs() < EPS && (p.x - 4000.).abs() < EPS)
        })
        .map(|e| e.a.distance(e.b))
        .sum();
    approx(step, 200.);
    for f in m[0].faces.iter().filter(|f| f.internal_contact) {
        assert!(f.outer_loop.iter().all(|p| p.z <= 1600.))
    }
}
#[test]
fn concave_slab_two_holes_and_outward_rims() {
    let mut outer_loop = Document::rect_loop(0., 0., 6000., 4000.);
    outer_loop.splice(
        2..3,
        [
            Vec2d::new(6000., 3000.),
            Vec2d::new(5000., 3000.),
            Vec2d::new(5000., 4000.),
        ],
    );
    outer_loop.reverse();
    let m = build(vec![BimElement::Slab {
        id: 1,
        name: "Plate".into(),
        layer: String::new(),
        story_id: 1,
        outer_loop,
        holes: vec![
            Document::rect_loop(500., 500., 600., 700.),
            Document::rect_loop(2200., 1200., 1500., 1000.),
        ],
        thickness_mm: 300.,
        offset_mm: 100.,
        material: String::new(),
    }]);
    approx(m[0].volume_mm3(), (23e6 - 420000. - 1.5e6) * 300.);
    assert_eq!(m[0].faces[0].holes.len(), 2);
    assert!(raycast_bodies(&m, Vec3d::new(700., 600., 300.), Vec3d::NEG_Z).is_none());
    let hit = raycast_bodies(&m, Vec3d::new(700., 600., 0.), Vec3d::X).unwrap();
    assert!(hit.normal.distance(Vec3d::NEG_X) < EPS);
}
#[test]
fn circular_sides_share_radial_normals_rectangles_keep_creases() {
    for circular in [false, true] {
        let m = build(vec![BimElement::Column {
            id: 1,
            name: "Post".into(),
            layer: String::new(),
            story_id: 1,
            center: Vec2d::ZERO,
            width_mm: 300.,
            depth_mm: 300.,
            height_mm: 3200.,
            circular,
            material: String::new(),
        }]);
        if circular {
            assert_eq!(m[0].faces.len(), 26);
            let shafts: Vec<_> = m[0]
                .edges
                .iter()
                .filter(|e| (e.a.z - e.b.z).abs() > EPS)
                .collect();
            assert_eq!(shafts.len(), 24);
            for e in &shafts {
                approx(
                    e.normal_a.unwrap().dot(e.normal_b.unwrap()),
                    15_f64.to_radians().cos(),
                );
            }
            for v in [Vec3d::X, Vec3d::Y, Vec3d::new(1., 2., 0.)] {
                assert_eq!(
                    shafts
                        .iter()
                        .filter(|e| e.normal_a.unwrap().dot(v) * e.normal_b.unwrap().dot(v) <= 0.)
                        .count(),
                    2
                );
            }
            for (p, n) in m[0].vertices.iter().zip(&m[0].normals) {
                if n.z == 0. {
                    approx(n.truncate().dot(p.truncate()), 150.)
                }
            }
        } else {
            assert_eq!(m[0].edges.len(), 12);
            approx(m[0].volume_mm3(), 300. * 300. * 3200.)
        }
    }
}
fn make_roof(roof_kind: RoofKind) -> BodyMesh {
    build(vec![BimElement::Roof {
        id: 1,
        name: "Roof".into(),
        story_id: 1,
        layer: String::new(),
        footprint: Document::rect_loop(0., 0., 6000., 4000.),
        thickness_mm: 200.,
        base_elevation_mm: 3000.,
        roof_kind,
        material: String::new(),
    }])
    .remove(0)
}
#[test]
fn gable_ridge_both_axes_and_end_caps() {
    for ridge_along_x in [true, false] {
        let roof = make_roof(RoofKind::Gable {
            pitch_deg: 45.,
            ridge_along_x,
            overhang_mm: 500.,
        });
        assert_eq!(roof.faces.iter().filter(|f| f.normal.z > EPS).count(), 2);
        let rise = if ridge_along_x { 2500. } else { 3500. };
        approx(roof.bbox().unwrap().max.z, 3200. + rise);
        approx(roof.volume_mm3(), 7000. * 5000. * (200. + rise * 0.5));
        assert!(roof
            .faces
            .iter()
            .any(|f| f.normal.z.abs() < EPS && f.outer_loop.len() == 3))
    }
}
#[test]
fn shed_is_constant_thickness_and_flat_has_no_overhang() {
    let roof = make_roof(RoofKind::Shed {
        pitch_deg: 45.,
        overhang_mm: 500.,
    });
    approx(roof.bbox().unwrap().max.z, 8200.);
    approx(roof.volume_mm3(), 7000. * 5000. * 200.);
    approx(make_roof(RoofKind::Flat).volume_mm3(), 6000. * 4000. * 200.);
}
#[test]
fn stepped_stair_soffit_and_blondel() {
    let stair = BimElement::Stair {
        id: 1,
        name: "Stair".into(),
        layer: String::new(),
        story_id: 1,
        start: Vec2d::ZERO,
        end: Vec2d::new(3000., 0.),
        width_mm: 1200.,
        total_rise_mm: 1650.,
        riser_count: 10,
        slab_thickness_mm: 150.,
    };
    let b = blondel_check(&stair).unwrap();
    assert!(b.comfortable);
    approx(b.two_r_plus_t_mm, 630.);
    let m = build(vec![stair]);
    assert_eq!(m[0].faces.iter().filter(|f| f.normal.z > 0.99).count(), 10);
    assert!(m[0]
        .faces
        .iter()
        .any(|f| f.normal.z < 0. && f.normal.x > 0.));
    approx(m[0].volume_mm3(), 3000. * 1200. * (150. + 82.5));
}
#[test]
fn push_pull_box_keeps_six_faces_and_removes_through_volume() {
    for (d, expected) in [
        (250., 1250.),
        (-350., 650.),
        (-999.9999999, 0.),
        (-1200., 0.),
    ] {
        let m = push_pull_face(&cube(), 1, d).unwrap();
        approx(m.volume_mm3(), expected * 1e6);
        if expected == 0. {
            assert!(m.faces.is_empty() && m.triangles.is_empty())
        } else {
            assert_eq!(m.faces.len(), 6);
            assert_eq!(m.edges.len(), 12)
        }
    }
    assert!(push_pull_face(&cube(), 80, 1.).is_err())
}
#[test]
fn inset_push_punches_opposite_cap_without_a_bottom_face() {
    let mut m = cube();
    let ring: Vec<_> = Document::rect_loop(200., 200., 600., 600.)
        .iter()
        .map(|p| p.extend(1000.))
        .collect();
    m.faces[1].holes.push(ring.iter().rev().copied().collect());
    face(&mut m, ring);
    let cut = push_pull_face(&m, 6, -1000.).unwrap();
    approx(cut.volume_mm3(), 640e6);
    assert!(raycast_bodies(&[cut], Vec3d::new(300., 300., 2000.), Vec3d::NEG_Z).is_none())
}
#[test]
fn offset_is_winding_independent_and_rejects_collapse() {
    let mut p = Document::rect_loop(0., 0., 1000., 1000.);
    for _ in 0..2 {
        approx(
            polygon_area_2d(&offset_polygon_2d(&p, 100.).unwrap()),
            1200. * 1200.,
        );
        assert!(offset_polygon_2d(&p, -600.).is_err());
        p.reverse()
    }
}
#[test]
fn raycast_has_physical_distance_and_face_id() {
    let h = raycast_bodies(&[cube()], Vec3d::new(200., 200., 2000.), -Vec3d::Z * 8.).unwrap();
    assert_eq!(
        (h.element_id, h.face_id, h.distance, h.normal),
        (1, 1, 1000., Vec3d::Z)
    );
    assert!(raycast_bodies(&[cube()], Vec3d::ZERO, Vec3d::ZERO).is_none())
}
#[test]
fn snap_points_projections_grid_and_lock() {
    for (p, k) in [
        ((0., 0., 0.), SnapKind::Endpoint),
        ((500., 0., 0.), SnapKind::Midpoint),
        ((618., 0., 0.), SnapKind::GoldenSection),
        ((500., 500., 500.), SnapKind::Center),
        ((317., 1., 0.), SnapKind::Perpendicular),
        ((1250., 1., 0.), SnapKind::Parallel),
        ((1212., 340., 0.), SnapKind::Grid),
    ] {
        assert_eq!(infer_snap(p.into(), &[cube()], None, 100., 5.).kind, k)
    }
    let snap = infer_snap(Vec3d::ONE, &[], Some(Vec3d::Y), 0., 1.);
    assert_eq!((snap.kind, snap.point), (SnapKind::AxisLock, Vec3d::Y));
}
#[test]
fn direct_solid_is_passthrough_and_room_is_non_occluding() {
    let solid = cube();
    let meshes = build(vec![
        BimElement::DirectSolid {
            id: 1,
            name: "Direct".into(),
            story_id: 1,
            layer: String::new(),
            mesh: solid.clone(),
        },
        BimElement::Room {
            id: 2,
            name: "Room".into(),
            story_id: 1,
            category: String::new(),
            boundary: Document::rect_loop(0., 0., 1000., 1000.),
        },
    ]);
    assert_eq!(meshes, vec![solid]);
}
#[test]
fn unrelated_stories_never_miter() {
    let mut doc = Document::default();
    let a = wall(1, (0., 0.), (4000., 0.));
    let mut b = wall(2, (4000., 0.), (4000., 4000.));
    if let BimElement::Wall { story_id, .. } = &mut b {
        *story_id = 2
    }
    doc.apply_op(Op::Batch {
        ops: vec![
            Op::AddStory {
                story: Story {
                    id: 2,
                    name: "Upper".into(),
                    elevation_mm: 3000.,
                    height_mm: 3000.,
                },
            },
            Op::AddElement { element: a },
            Op::AddElement { element: b },
        ],
    })
    .unwrap();
    let bodies = DocumentTessellator.tessellate_document(&doc);
    assert!(bodies
        .iter()
        .flat_map(|m| &m.faces)
        .all(|f| !f.internal_contact));
    approx(bodies[1].bbox().unwrap().min.z, 3000.);
}

#[test]
fn justified_outer_corner_and_single_silhouette_owner() {
    for (j, sign) in [
        (WallJustification::Right, 1.),
        (WallJustification::Left, -1.),
    ] {
        let mut walls = vec![
            wall(1, (0., 0.), (4000., 0.)),
            wall(2, (4000., 0.), (4000., 4000. * sign)),
        ];
        for w in &mut walls {
            if let BimElement::Wall { justification, .. } = w {
                *justification = j
            }
        }
        let ms = build(walls);
        approx(
            ms.iter().map(BodyMesh::volume_mm3).sum(),
            (8000. * 200. + 200. * 200.) * 3000.,
        );
        assert!(ms
            .iter()
            .all(|m| m.faces.iter().any(|f| f.internal_contact)));
        let corner = Vec2d::new(4200., -200. * sign);
        let edges: Vec<_> = ms
            .iter()
            .flat_map(|m| &m.edges)
            .filter(|e| {
                e.a.truncate().distance(corner) < EPS && e.b.truncate().distance(corner) < EPS
            })
            .collect();
        assert_eq!(edges.len(), 1);
        approx(
            edges[0].normal_a.unwrap().dot(edges[0].normal_b.unwrap()),
            0.,
        );
    }
}
#[test]
fn acute_butt_never_leaves_a_far_side_sliver() {
    for width in [200., 300.] {
        let mut branch = wall(2, (0., 0.), (4001., 100.));
        if let BimElement::Wall { thickness_mm, .. } = &mut branch {
            *thickness_mm = width
        }
        let ms = build(vec![wall(1, (0., 0.), (4000., 0.)), branch]);
        approx(ms[1].bbox().unwrap().min.y, 100.);
        assert!(ms[1].faces.iter().any(|f| f.internal_contact));
    }
}
#[test]
fn split_host_junction_is_invariant_to_all_id_permutations() {
    for [a, b, c] in [
        [1, 2, 3],
        [1, 3, 2],
        [2, 1, 3],
        [2, 3, 1],
        [3, 1, 2],
        [3, 2, 1],
    ] {
        let ms = build(vec![
            wall(a, (0., 0.), (3000., 0.)),
            wall(b, (3000., 0.), (6000., 0.)),
            wall(c, (3000., 0.), (3000., 3000.)),
        ]);
        for m in ms {
            approx(
                m.volume_mm3(),
                (if m.element_id == c { 2900. } else { 3000. }) * 200. * 3000.,
            );
            assert!(m.edges.iter().all(|e| e.normal_b.is_some()));
        }
    }
}
#[test]
fn stepped_tee_retains_exposed_crease() {
    let mut branch = wall(2, (2000., 0.), (2000., 3000.));
    if let BimElement::Wall { height_mm, .. } = &mut branch {
        *height_mm = 1600.
    }
    let ms = build(vec![wall(1, (0., 0.), (4000., 0.)), branch]);
    let spans: Vec<_> = ms
        .iter()
        .flat_map(|m| &m.edges)
        .filter(|e| {
            [e.a, e.b]
                .iter()
                .all(|p| (p.z - 1600.).abs() < EPS && (p.y - 100.).abs() < EPS)
        })
        .collect();
    assert_eq!(spans.len(), 1);
    approx(spans[0].a.distance(spans[0].b), 200.);
    assert_eq!(spans[0].kind, EdgeKind::SharpCrease);
    assert_eq!(spans[0].normal_b, Some(Vec3d::Z));
}
#[test]
fn push_edge_sharing_half_cap_trims_the_three_outer_sides() {
    let mut m = cube();
    let half = |y| {
        Document::rect_loop(0., y, 1000., 500.)
            .into_iter()
            .map(|p| p.extend(1000.))
            .collect()
    };
    m.faces[1].outer_loop = half(0.);
    face(&mut m, half(500.));
    for d in [-400., 200., -1000.] {
        let stepped = push_pull_face(&m, 1, d).unwrap();
        approx(stepped.volume_mm3(), 1e9 + d * 500000.);
        assert!(stepped.edges.iter().all(|e| e.normal_b.is_some()));
        if d < 0. {
            assert!(
                raycast_bodies(&[stepped], Vec3d::new(500., -10., 900.), Vec3d::Y)
                    .unwrap()
                    .distance
                    >= 510. - EPS
            );
        }
    }
}
#[test]
fn snaps_use_drawing_anchor_edge_extension_and_geometric_centroid() {
    let base = Vec3d::new(6000., 4000., 0.);
    for lock in [None, Some(Vec3d::X)] {
        let snap = infer_snap_with_anchor(
            Vec3d::new(9000., 4015., 0.),
            Some(base),
            &[cube()],
            lock,
            0.,
            20.,
        );
        assert_eq!(snap.point, Vec3d::new(9000., 4000., 0.));
    }
    let snap = infer_snap(Vec3d::new(1250., 1001., 1000.), &[cube()], None, 0., 2.);
    assert_eq!(snap.point, Vec3d::new(1250., 1000., 1000.));
    let mut m = cube();
    m.faces[1].outer_loop.insert(1, Vec3d::new(100., 0., 1000.));
    let center = Vec3d::new(500., 500., 1000.);
    let snap = infer_snap(center, &[m], None, 0., 1.);
    assert_eq!((snap.kind, snap.point), (SnapKind::Center, center));
}

#[test]
fn elliptical_column_uses_both_diameters() {
    let m = build(vec![BimElement::Column {
        id: 1,
        name: "Ellipse".into(),
        layer: String::new(),
        story_id: 1,
        center: Vec2d::ZERO,
        width_mm: 400.,
        depth_mm: 200.,
        height_mm: 3000.,
        circular: true,
        material: String::new(),
    }]);
    let b = m[0].bbox().unwrap();
    approx(b.max.x - b.min.x, 400.);
    approx(b.max.y - b.min.y, 200.);
    assert!(m[0].normals.iter().all(|n| n.is_normalized()));
}

#[test]
fn concave_gable_has_two_disconnected_north_slopes_and_one_south_slope() {
    let footprint = vec![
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
    let m = build(vec![BimElement::Roof {
        id: 1,
        name: "Gable".into(),
        story_id: 1,
        layer: String::new(),
        footprint,
        thickness_mm: 200.,
        base_elevation_mm: 3000.,
        material: String::new(),
        roof_kind: RoofKind::Gable {
            ridge_along_x: true,
            pitch_deg: 25.,
            overhang_mm: 0.,
        },
    }]);
    assert_eq!(m[0].faces.iter().filter(|f| f.normal.z > EPS).count(), 3);
}

mod nurbs_checks {
    use super::*;
    use std::f64::consts::{PI, TAU};
    fn circle() -> NurbsCurve3d {
        NurbsCurve3d::circle(Vec3d::ZERO, Vec3d::Z, 2500.).unwrap()
    }
    fn line(z: f64) -> NurbsCurve3d {
        NurbsCurve3d::line(Vec3d::Z * z, Vec3d::X * 2000. + Vec3d::Z * z).unwrap()
    }
    #[test]
    fn tilted_circle_is_exact() {
        let o = Vec3d::new(174., -802., 1100.);
        let n = Vec3d::new(1., 2., 3.).normalize();
        let c = NurbsCurve3d::circle(o, n, 6000.).unwrap();
        assert_eq!(c.data().control_points.len(), 9);
        assert_eq!(c.data().degree, 2);
        for i in 0..=10000 {
            let p = c.eval(i as f64 / 10000.) - o;
            assert!((p.length() - 6000.).abs() < 1e-11);
            assert!(p.dot(n).abs() < 1e-11);
        }
    }
    #[test]
    fn clamped_endpoints_and_invalid_inputs() {
        let c = line(5.);
        assert_eq!(c.eval(-1.), c.eval(0.));
        assert_eq!(c.eval(3.), c.eval(1.));
        let mut d = c.into_data();
        d.weights[1] = 0.;
        assert!(NurbsCurve3d::new(d.clone()).is_err());
        d.weights[1] = 1.;
        d.knots[2] = -1.;
        assert!(NurbsCurve3d::new(d).is_err());
        assert!(NurbsCurve3d::arc_3pt(Vec3d::ZERO, Vec3d::X, Vec3d::X * 2.).is_err());
    }
    #[test]
    fn rational_derivatives_match_differences() {
        let c = circle();
        let h = 1e-6;
        for u in [0.031, 0.324, 0.547, 0.812] {
            assert!(
                c.deriv1(u)
                    .distance((c.eval(u + h) - c.eval(u - h)) / (2. * h))
                    < 1e-5
            );
            assert!(
                c.deriv2(u)
                    .distance((c.deriv1(u + h) - c.deriv1(u - h)) / (2. * h))
                    < 1e-4
            );
            assert!((c.tangent(u).length() - 1.).abs() < 1e-12);
            assert!((c.curvature(u) - 1. / 2500.).abs() < 1e-14);
        }
    }
    #[test]
    fn length_integrates_over_spans() {
        assert!((circle().arc_length(-1., 2.) - 2500. * TAU).abs() < 1e-9);
        assert!((circle().arc_length(0.75, 0.25) - 2500. * PI).abs() < 1e-9);
    }
    #[test]
    fn boehm_repeated_insertion_preserves_locus() {
        let c = circle();
        let b = c.insert_knot(0.33).unwrap().insert_knot(0.33).unwrap();
        assert!(b.insert_knot(0.33).is_err());
        for i in 0..=300 {
            let t = i as f64 / 300.;
            assert!(b.eval(t).distance(c.eval(t)) < 1e-10)
        }
    }
    #[test]
    fn closest_point_checks_multiple_spans_and_endpoints() {
        let (u, p, d) = circle().closest_point(Vec3d::new(-1800., -2400., 0.));
        assert!((0.5..0.75).contains(&u));
        assert!(p.distance(Vec3d::new(-1500., -2000., 0.)) < 1e-8);
        assert!((d - 500.).abs() < 1e-9);
        assert_eq!(line(0.).closest_point(Vec3d::NEG_X).0, 0.);
    }
    #[test]
    fn plane_crossing_seam_and_tangent() {
        let c = circle();
        assert_eq!(c.intersect_plane(&Plane3d::vertical_y_at(0.)).len(), 2);
        let n = Vec3d::new(3., 4., 0.).normalize();
        let hits = c.intersect_plane(&Plane3d::new(n * 2500., n).unwrap());
        assert_eq!(hits.len(), 1);
        assert!(hits[0].1.distance(n * 2500.) < 1e-6);
    }
    #[test]
    fn adaptive_segments_respect_sagitta() {
        let c = circle();
        let pts = c.tessellate_adaptive(0.5);
        assert!(pts.len() > c.tessellate_adaptive(5.).len());
        for pair in pts.windows(2) {
            assert!(2500. - pair[0].midpoint(pair[1]).length() <= 0.5)
        }
    }
    #[test]
    fn three_point_major_arc_and_ellipse() {
        let c = NurbsCurve3d::arc_3pt(Vec3d::X, Vec3d::NEG_X, Vec3d::Y).unwrap();
        assert!((c.arc_length(0., 1.) - 1.5 * PI).abs() < 1e-10);
        assert!(c.eval(1.).distance(Vec3d::Y) < 1e-10);
        let e = NurbsCurve3d::ellipse(Vec3d::ZERO, Vec3d::X * 4., Vec3d::Y * 2.).unwrap();
        let p = e.eval(0.61);
        assert!((p.x.powi(2) / 16. + p.y.powi(2) / 4. - 1.).abs() < 1e-12)
    }
    #[test]
    fn natural_cubic_interpolates_every_station() {
        let pts = [Vec3d::ZERO, Vec3d::X, Vec3d::Y, Vec3d::Z, Vec3d::ONE];
        let c = NurbsCurve3d::cubic_interpolate(pts).unwrap();
        for (i, p) in pts.iter().enumerate() {
            assert!(c.eval(i as f64 / 4.).distance(*p) < 1e-12)
        }
        assert!(c.deriv2(0.).length() < 1e-10)
    }
    #[test]
    fn loft_passes_through_middle_section() {
        let s = NurbsSurface3d::loft([line(0.), line(120.), line(500.)], 0.).unwrap();
        assert!(s.eval(0.25, 0.5).distance(Vec3d::new(500., 0., 120.)) < 1e-10);
        assert!(s.normal(0.7, 0.6).distance(Vec3d::NEG_Y) < 1e-10);
    }
    #[test]
    fn sweep_preserves_rational_isocurves() {
        let rail = NurbsCurve3d::line(Vec3d::Z, Vec3d::Z * 1001.).unwrap();
        let s = NurbsSurface3d::sweep1(&rail, &circle(), 0.).unwrap();
        let (u, v) = (0.31, 0.58);
        let p = s.eval(u, v);
        assert!(s.extract_isocurve_u(u).eval(v).distance(p) < 1e-10);
        assert!(s.extract_isocurve_v(v).eval(u).distance(p) < 1e-10);
        assert!(s.normal(u, v).distance(circle().eval(u).normalize()) < 1e-12);
        assert!((s.partials(u, v).1.z - 1000.).abs() < 1e-10);
    }
    #[test]
    fn revolve_has_analytical_normals_and_no_seam_rim() {
        let p = NurbsCurve3d::line(Vec3d::X * 5. + Vec3d::Z * 8., Vec3d::X * 5.).unwrap();
        let s = NurbsSurface3d::revolve(&p, Vec3d::ZERO, Vec3d::Z, TAU, 1.).unwrap();
        assert!(s.normal(0.4, 0.25).distance(Vec3d::Y) < 1e-10);
        let m = s.to_body_mesh(1, "rim", [255; 4], 3, 8).unwrap();
        assert!((m.volume_mm3() - 88. * PI).abs() < 1.);
        let mut seam = false;
        for e in &m.edges {
            assert_ne!(e.kind, EdgeKind::Boundary);
            if (e.a.z - e.b.z).abs() < 1e-7 {
                continue;
            }
            if e.kind == EdgeKind::SharpCrease {
                let (a, b) = (e.normal_a.unwrap(), e.normal_b.unwrap());
                assert!(a.dot(b) > 0.85);
                if e.a.x > 4.99 && e.a.y.abs() < 1e-8 {
                    assert!(a.y * b.y < 0.);
                    seam = true;
                }
            }
        }
        assert!(seam);
        assert!(m.edges.iter().any(|e| e.kind == EdgeKind::Isocurve
            && e.a.x == 5.
            && e.b.x == 5.
            && e.normal_a.unwrap().x < -0.99));
    }
    #[test]
    fn open_surface_is_not_a_solid() {
        let s = NurbsSurface3d::extrude(&line(0.), Vec3d::Y * 500., 0.).unwrap();
        let m = s.to_body_mesh(1, "skin", [255; 4], 2, 2).unwrap();
        assert!(!m.is_closed_solid);
        assert!(m.normals.iter().all(|n| *n == Vec3d::Z));
        assert!(m.edges.iter().any(|e| e.kind == EdgeKind::Isocurve));
    }
    #[test]
    fn document_shell_is_watertight_with_rims() {
        let s = NurbsSurface3d::extrude(&line(0.), Vec3d::Y * 500., 100.).unwrap();
        let bodies = build(vec![BimElement::NurbsSurface {
            id: 1,
            name: "deck".into(),
            layer: "Roofs".into(),
            story_id: 1,
            material: "Cedar".into(),
            surface: s.into_data(),
        }]);
        let m = &bodies[0];
        assert!((m.volume_mm3() - 1e8).abs() < 1e-4);
        assert!(m.is_closed_solid && m.edges.iter().any(|e| e.kind == EdgeKind::SharpCrease));
    }
    #[test]
    fn nonuniform_knot_domain_survives_refinement() {
        let c = NurbsCurve3d::new(NurbsCurveData {
            degree: 2,
            control_points: vec![Vec3d::ZERO, Vec3d::X, Vec3d::Y, Vec3d::ONE],
            weights: vec![1., 0.8, 1.3, 1.],
            knots: vec![2., 2., 2., 3., 7., 7., 7.],
        })
        .unwrap();
        let inserted = c.insert_knot(3.).unwrap().insert_knot(5.4).unwrap();
        assert_eq!(c.domain(), (2., 7.));
        for i in 0..=100 {
            let t = 2. + i as f64 / 20.;
            assert!(inserted.eval(t).distance(c.eval(t)) < 1e-12);
            assert!(inserted.deriv1(t).distance(c.deriv1(t)) < 1e-12);
        }
        let (u, q, _) = c.closest_point(c.eval(3.8));
        assert!((u - 3.8).abs() < 1e-9 && q.distance(c.eval(3.8)) < 1e-9);
    }
    #[test]
    fn surface_refines_inflection_even_with_midpoint_on_chord() {
        let c = NurbsCurve3d::new(NurbsCurveData {
            degree: 3,
            control_points: vec![
                Vec3d::ZERO,
                Vec3d::new(1., 0., 2.),
                Vec3d::new(2., 0., -2.),
                Vec3d::X * 3.,
            ],
            weights: vec![1.; 4],
            knots: vec![0., 0., 0., 0., 1., 1., 1., 1.],
        })
        .unwrap();
        let s = NurbsSurface3d::extrude(&c, Vec3d::Y, 0.).unwrap();
        let m = s.to_body_mesh(1, "S", [255; 4], 1, 1).unwrap();
        assert!(m.vertices.iter().any(|v| v.z > 0.5));
        assert!(m.vertices.iter().any(|v| v.z < -0.5));
    }
    #[test]
    fn reject_extreme_homogeneous_inputs_before_evaluation() {
        let mut c = NurbsCurveData {
            degree: 2,
            control_points: vec![Vec3d::ZERO, Vec3d::X, Vec3d::Y],
            weights: vec![1.; 3],
            knots: vec![-1.5e308, -1.5e308, -0.5e308, 0.5e308, 1.5e308, 1.5e308],
        };
        assert!(NurbsCurve3d::new(c.clone()).is_err());
        c.knots = nurbs_data::bezier_knots(2, 1);
        for w in [1e-13, f64::MAX] {
            c.weights.fill(w);
            assert!(NurbsCurve3d::new(c.clone()).is_err());
        }
        c.weights.fill(1.);
        c.control_points[1].x = 1e16;
        assert!(NurbsCurve3d::new(c).is_err());
        assert!(nurbs_data::interpolate(&[Vec3d::splat(f64::NAN); 2]).is_err());
        let mut tiny = line(0.).into_data();
        tiny.knots = vec![-1e-305, 0., 1e10, 1e10];
        assert_eq!(NurbsCurve3d::new(tiny).unwrap().eval(5e9), Vec3d::X * 1000.);
        let mut s = NurbsSurface3d::extrude(&circle(), Vec3d::Z, 0.)
            .unwrap()
            .into_data();
        s.knots_v = vec![-1e308, 0., 1., 1e308];
        assert!(NurbsSurface3d::new(s).is_err());
    }
    #[test]
    fn loft_rejects_coincident_profiles_and_preserves_positive_sections() {
        assert!(NurbsSurface3d::loft([circle(), circle()], 0.).is_err());
        let profiles: Vec<_> = [10., 0.1, 10., 10.]
            .into_iter()
            .enumerate()
            .map(|(i, w)| {
                let mut c = line(i as f64).into_data();
                c.weights[0] = w;
                NurbsCurve3d::new(c).unwrap()
            })
            .collect();
        let s = NurbsSurface3d::loft(&profiles, 0.).unwrap();
        assert!(s.data().weight_grid.iter().flatten().all(|w| *w > 0.));
        for (i, c) in profiles.iter().enumerate() {
            assert!(s.eval(0.3, i as f64 / 3.).distance(c.eval(0.3)) < 1e-9);
        }
    }
    #[test]
    fn plane_intersection_resolves_flat_inflections_and_distant_tangencies() {
        for shift in [-1.9e-10, 1.9e-10] {
            let c = NurbsCurve3d::new(NurbsCurveData {
                degree: 3,
                control_points: [-10000., 10000., -10000., 10000.]
                    .into_iter()
                    .enumerate()
                    .map(|(i, z)| Vec3d::new(i as f64 * 10000. / 3., 0., z + shift))
                    .collect(),
                weights: vec![1.; 4],
                knots: nurbs_data::bezier_knots(3, 1),
            })
            .unwrap();
            let hits = c.intersect_plane(&Plane3d::horizontal_at(0.));
            assert_eq!(hits.len(), 1);
            assert!((hits[0].0 - (1. - (shift / 10000.).cbrt()) * 0.5).abs() < 1e-6);
        }
        // This shallow extremum is inside eps but above roundoff: both
        // sides still have a genuine crossing.
        let shallow = NurbsCurve3d::new(NurbsCurveData {
            degree: 2,
            control_points: [-1., 1., -1.]
                .into_iter()
                .enumerate()
                .map(|(i, z)| Vec3d::new(i as f64, 0., z + 1.9e-14))
                .collect(),
            weights: vec![1.; 3],
            knots: nurbs_data::bezier_knots(2, 1),
        })
        .unwrap();
        let hits = shallow.intersect_plane(&Plane3d::horizontal_at(0.));
        assert_eq!(hits.len(), 2);
        assert!(hits[0].0 < 0.5 && hits[1].0 > 0.5);
        let o = Vec3d::X * 1e6;
        let c = NurbsCurve3d::circle(o, Vec3d::Z, 2500.).unwrap();
        let n = Vec3d::new(1., 2., 0.).normalize();
        let hits = c.intersect_plane(&Plane3d::new(o + n * 2500., n).unwrap());
        assert_eq!(hits.len(), 1);
        assert!(hits[0].1.distance(o + n * 2500.) < 1e-6);
        assert!(c
            .intersect_plane(&Plane3d {
                origin: o,
                normal: Vec3d::ZERO
            })
            .is_empty());
        let l = NurbsCurve3d::polyline([Vec3d::Z * 10000., Vec3d::Z * 1e-11, Vec3d::NEG_Z * 0.01])
            .unwrap();
        assert_eq!(l.intersect_plane(&Plane3d::horizontal_at(0.)).len(), 1);
    }
    #[test]
    fn poles_form_nondegenerate_fans_on_disks_cones_domes_and_spheres() {
        let c = circle().into_data();
        let disk = NurbsSurface3d::new(NurbsSurfaceData {
            degree_u: 2,
            degree_v: 1,
            knots_u: c.knots,
            knots_v: vec![0., 0., 1., 1.],
            control_grid: c
                .control_points
                .iter()
                .map(|p| vec![*p, Vec3d::ZERO])
                .collect(),
            weight_grid: c.weights.iter().map(|w| vec![*w, *w]).collect(),
            thickness_mm: 0.,
        })
        .unwrap();
        let mut surfaces = vec![disk];
        for profile in [
            NurbsCurve3d::line(Vec3d::X * 3000., Vec3d::Z * 3000.).unwrap(),
            NurbsCurve3d::arc_center_sweep(Vec3d::ZERO, Vec3d::NEG_Y, Vec3d::X, 3000., PI / 2.)
                .unwrap(),
            NurbsCurve3d::arc_center_sweep(Vec3d::ZERO, Vec3d::NEG_Y, Vec3d::NEG_Z, 3000., PI)
                .unwrap(),
        ] {
            surfaces
                .push(NurbsSurface3d::revolve(&profile, Vec3d::ZERO, Vec3d::Z, TAU, 150.).unwrap());
        }
        for s in surfaces {
            let m = s.to_body_mesh(1, "fan", [255; 4], 4, 8).unwrap();
            assert!(!m.triangles.is_empty());
            assert!(m.normals.iter().all(|n| (n.length() - 1.).abs() < 1e-9));
            assert_eq!(m.triangles.len(), m.faces.len());
            for t in &m.triangles {
                let [a, b, c] = t.map(|i| m.vertices[i as usize]);
                assert!((b - a).cross(c - a).length() > 1e-6);
            }
            assert_eq!(
                m.edges.iter().any(|e| e.kind == EdgeKind::Boundary),
                !m.is_closed_solid
            );
        }
    }
    #[test]
    fn shell_corners_have_two_rim_normals_and_isocurves_on_both_skins() {
        for n in [15, 16] {
            let s = NurbsSurface3d::extrude(&line(0.), Vec3d::Y * 500., 100.).unwrap();
            let m = s.to_body_mesh(1, "deck", [255; 4], n, n).unwrap();
            let vertical: Vec<_> = m
                .edges
                .iter()
                .filter(|e| (e.b.z - e.a.z).abs() > 1.)
                .collect();
            assert_eq!(vertical.len(), 4);
            for e in vertical {
                let (a, b) = (e.normal_a.unwrap(), e.normal_b.unwrap());
                assert!(a.z.abs() + b.z.abs() + a.dot(b).abs() < 1e-9);
            }
            for z in [0., 100.] {
                let lines: Vec<_> = m
                    .edges
                    .iter()
                    .filter(|e| e.kind == EdgeKind::Isocurve && (e.a.z - z).abs() < 1e-8)
                    .collect();
                assert_eq!(lines.len(), 14 * n);
                assert!(lines
                    .iter()
                    .all(|e| (e.normal_a.unwrap().z > 0.) == (z > 0.)));
            }
        }
    }
}
