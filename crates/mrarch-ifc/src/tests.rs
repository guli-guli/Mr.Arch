//! Unit and integration tests for `mrarch-ifc` (`IFC4` export, `IFC4` & `IFC2X3` import,
//! `\X2\...\X0\` CJK escaping, GlobalId validity, dangling `#id` checks, and full BIM round-trip).

use crate::{
    decode_step_string, encode_step_string, export_ifc4_file, export_ifc4_step, import_ifc_file,
    import_ifc_step, parse_step_file, IfcError, IfcSchema,
};
use mrarch_core::{
    BimElement, BodyMesh, Document, ElementCategory, NurbsSurfaceData, Op, OpeningKind, RoofKind,
    Story, Unit, Vec2d, Vec3d, WallJustification,
};
use std::collections::BTreeSet;

fn is_valid_ifc_global_id(s: &str) -> bool {
    const B64: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$";
    let bytes = s.as_bytes();
    bytes.len() == 22 && matches!(bytes[0], b'0'..=b'3') && bytes.iter().all(|b| B64.contains(b))
}

fn sample_nurbs_vault() -> NurbsSurfaceData {
    // Doubly-curved 12m x 8m quadratic rational NURBS vault springing at z=3300mm with 1800mm rise
    let control_grid = vec![
        vec![
            Vec3d::new(0.0, 0.0, 3300.0),
            Vec3d::new(0.0, 4000.0, 3600.0),
            Vec3d::new(0.0, 8000.0, 3300.0),
        ],
        vec![
            Vec3d::new(6000.0, 0.0, 6300.0),
            Vec3d::new(6000.0, 4000.0, 6900.0),
            Vec3d::new(6000.0, 8000.0, 6300.0),
        ],
        vec![
            Vec3d::new(12000.0, 0.0, 3300.0),
            Vec3d::new(12000.0, 4000.0, 3600.0),
            Vec3d::new(12000.0, 8000.0, 3300.0),
        ],
    ];
    let weight_grid = vec![
        vec![1.0, 0.85, 1.0],
        vec![0.85, 0.85, 0.85],
        vec![1.0, 0.85, 1.0],
    ];
    NurbsSurfaceData {
        degree_u: 2,
        degree_v: 2,
        control_grid,
        weight_grid,
        knots_u: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        knots_v: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        thickness_mm: 120.0,
    }
}

fn build_showcase_document() -> Document {
    let mut doc = Document::new("庭院茶亭 · Courtyard Pavilion");
    doc.metadata.author = "岚·建筑设计 (Mist Architect)".into();

    // Add 2F story
    doc.apply_op(Op::AddStory {
        story: Story {
            id: 2,
            name: "2F 观景层".into(),
            elevation_mm: 3600.0,
            height_mm: 3200.0,
        },
    })
    .unwrap();
    doc.stories.get_mut(&1).unwrap().height_mm = 3600.0;

    // 1. Host Wall with Left justification
    let wall_id = doc.alloc_element_id();
    doc.apply_op(Op::AddElement {
        element: BimElement::Wall {
            id: wall_id,
            name: "南立面主墙'A'".into(),
            story_id: 1,
            layer: "Walls".into(),
            start: Vec2d::new(0.0, 0.0),
            end: Vec2d::new(12_000.0, 0.0),
            thickness_mm: 240.0,
            height_mm: 3_600.0,
            base_offset_mm: 0.0,
            justification: WallJustification::Left,
            exterior_side_left: false,
            material: "Fair-faced Concrete".into(),
        },
    })
    .unwrap();

    // 2. Window, Door, and Archway (unfilled void!) on Host Wall
    let win_id = doc.alloc_element_id();
    let door_id = doc.alloc_element_id();
    let arch_id = doc.alloc_element_id();
    doc.apply_op(Op::Batch {
        ops: vec![
            Op::AddElement {
                element: BimElement::Opening {
                    id: win_id,
                    name: "观景落地窗".into(),
                    host_wall_id: wall_id,
                    opening_kind: OpeningKind::Window,
                    offset_along_mm: 6_000.0,
                    width_mm: 2_400.0,
                    height_mm: 2_100.0,
                    sill_height_mm: 300.0,
                    swing_positive: true,
                },
            },
            Op::AddElement {
                element: BimElement::Opening {
                    id: door_id,
                    name: "入户木门".into(),
                    host_wall_id: wall_id,
                    opening_kind: OpeningKind::Door,
                    offset_along_mm: 2_000.0,
                    width_mm: 1_100.0,
                    height_mm: 2_300.0,
                    sill_height_mm: 0.0,
                    swing_positive: false,
                },
            },
            Op::AddElement {
                element: BimElement::Opening {
                    id: arch_id,
                    name: "连廊拱洞".into(),
                    host_wall_id: wall_id,
                    opening_kind: OpeningKind::Archway,
                    offset_along_mm: 10_000.0,
                    width_mm: 1_600.0,
                    height_mm: 2_600.0,
                    sill_height_mm: 0.0,
                    swing_positive: true,
                },
            },
        ],
    })
    .unwrap();

    // 3. Slab with Courtyard Hole (`IfcArbitraryProfileDefWithVoids`)
    let slab_id = doc.alloc_element_id();
    doc.apply_op(Op::AddElement {
        element: BimElement::Slab {
            id: slab_id,
            name: "首层庭院底板".into(),
            story_id: 1,
            layer: "Slabs".into(),
            outer_loop: Document::rect_loop(0.0, 0.0, 12_000.0, 8_000.0),
            holes: vec![Document::rect_loop(4_000.0, 2_000.0, 4_000.0, 3_000.0)],
            thickness_mm: 220.0,
            offset_mm: 0.0,
            material: "Stone".into(),
        },
    })
    .unwrap();

    // 4. Circular & Rectangular Columns
    let col_circ_id = doc.alloc_element_id();
    let col_rect_id = doc.alloc_element_id();
    doc.apply_op(Op::Batch {
        ops: vec![
            Op::AddElement {
                element: BimElement::Column {
                    id: col_circ_id,
                    name: "楠木圆柱".into(),
                    story_id: 1,
                    layer: "Columns".into(),
                    center: Vec2d::new(3_600.0, 3_600.0),
                    width_mm: 320.0,
                    depth_mm: 320.0,
                    height_mm: 3_600.0,
                    circular: true,
                    material: "Timber".into(),
                },
            },
            Op::AddElement {
                element: BimElement::Column {
                    id: col_rect_id,
                    name: "角部方柱".into(),
                    story_id: 1,
                    layer: "Columns".into(),
                    center: Vec2d::new(11_400.0, 7_400.0),
                    width_mm: 500.0,
                    depth_mm: 350.0,
                    height_mm: 3_600.0,
                    circular: false,
                    material: "Steel".into(),
                },
            },
        ],
    })
    .unwrap();

    // 5. Roof on 2F
    let roof_id = doc.alloc_element_id();
    doc.apply_op(Op::AddElement {
        element: BimElement::Roof {
            id: roof_id,
            name: "双坡瓦屋面".into(),
            story_id: 2,
            layer: "Roofs".into(),
            footprint: Document::rect_loop(0.0, 0.0, 12_000.0, 8_000.0),
            thickness_mm: 240.0,
            base_elevation_mm: 6_800.0,
            roof_kind: RoofKind::Gable {
                pitch_deg: 24.0,
                ridge_along_x: true,
                overhang_mm: 750.0,
            },
            material: "Roof Tile".into(),
        },
    })
    .unwrap();

    // 6. Stair
    let stair_id = doc.alloc_element_id();
    doc.apply_op(Op::AddElement {
        element: BimElement::Stair {
            id: stair_id,
            name: "庭院直跑梯".into(),
            story_id: 1,
            layer: "Stairs".into(),
            start: Vec2d::new(1_000.0, 1_200.0),
            end: Vec2d::new(6_400.0, 1_200.0),
            width_mm: 1_250.0,
            total_rise_mm: 3_600.0,
            riser_count: 20,
            slab_thickness_mm: 180.0,
        },
    })
    .unwrap();

    // 7. Room (`IfcSpace` with `Qto_SpaceBaseQuantities`)
    let room_id = doc.alloc_element_id();
    doc.apply_op(Op::AddElement {
        element: BimElement::Room {
            id: room_id,
            name: "茶室".into(),
            story_id: 1,
            category: "Hospitality".into(),
            boundary: Document::rect_loop(0.0, 0.0, 4_000.0, 5_000.0),
        },
    })
    .unwrap();

    // 8. Freeform `NurbsSurface` canopy + `DirectSolid` stone bench
    let nurbs_id = doc.alloc_element_id();
    let box_id = doc.alloc_element_id();
    doc.apply_op(Op::Batch {
        ops: vec![
            Op::AddElement {
                element: BimElement::NurbsSurface {
                    id: nurbs_id,
                    name: "双曲竹编雨棚".into(),
                    story_id: 1,
                    layer: "Roofs".into(),
                    surface: sample_nurbs_vault(),
                    material: "Timber".into(),
                },
            },
            Op::AddElement {
                element: BimElement::DirectSolid {
                    id: box_id,
                    name: "青石茶台".into(),
                    story_id: 1,
                    layer: "Walls".into(),
                    mesh: BodyMesh::from_box(
                        box_id,
                        "青石茶台",
                        ElementCategory::DirectSolid,
                        [180, 180, 185, 255],
                        Vec3d::new(1_200.0, 2_000.0, 0.0),
                        Vec3d::new(2_800.0, 3_000.0, 750.0),
                    ),
                },
            },
        ],
    })
    .unwrap();

    doc
}

#[test]
fn step_string_encoding_escapes_apostrophes_backslashes_and_cjk_x2() {
    let original = "茶室 & 岚·建筑设计's Studio \\ v0.2";
    let encoded = encode_step_string(original);
    assert!(encoded.starts_with('\'') && encoded.ends_with('\''));
    assert!(encoded.contains("\\X2\\83365BA4\\X0\\"), "got {encoded}");
    assert!(encoded.contains("''s Studio"));
    assert!(encoded.contains("\\\\ v0.2"));
    assert!(encoded.is_ascii(), "STEP literal must be pure 7-bit ASCII");

    let round = decode_step_string(&encoded).unwrap();
    assert_eq!(round, original);

    // Also test \X\HH and \S\c legacy IFC2X3 escapes
    assert_eq!(decode_step_string("'Caf\\X\\E9'").unwrap(), "Café");
    assert_eq!(
        decode_step_string("'\\X4\\0000833600005BA4\\X0\\'").unwrap(),
        "茶室"
    );
}

#[test]
fn ifc4_export_header_schema_global_ids_and_zero_dangling_refs() {
    let doc = build_showcase_document();
    let step_text = export_ifc4_step(&doc, &[]);

    assert!(step_text.starts_with("ISO-10303-21;\nHEADER;\n"));
    assert!(step_text.contains("ViewDefinition [ReferenceView_V1.2]"));
    assert!(step_text.contains("FILE_SCHEMA(('IFC4'));"));
    assert!(step_text.ends_with("ENDSEC;\nEND-ISO-10303-21;\n"));
    assert!(
        step_text.is_ascii(),
        "exported IFC4 STEP must be pure ASCII with \\X2\\ escapes"
    );
    assert!(step_text.contains("IFCARBITRARYPROFILEDEFWITHVOIDS"));
    assert!(step_text.contains("IFCPOLYGONALFACESET"));
    assert!(step_text.contains("Qto_SpaceBaseQuantities"));
    assert!(step_text.contains("Pset_WallCommon"));

    let parsed = parse_step_file(&step_text).unwrap();
    assert_eq!(parsed.header.schema, IfcSchema::Ifc4);
    assert!(parsed.find_dangling_ref().is_none());

    // Every IfcRoot entity must carry a unique, spec-compliant 22-character GlobalId
    let root_types = [
        "IFCPROJECT",
        "IFCSITE",
        "IFCBUILDING",
        "IFCBUILDINGSTOREY",
        "IFCWALL",
        "IFCOPENINGELEMENT",
        "IFCWINDOW",
        "IFCDOOR",
        "IFCSLAB",
        "IFCCOLUMN",
        "IFCROOF",
        "IFCSTAIR",
        "IFCSPACE",
        "IFCBUILDINGELEMENTPROXY",
        "IFCPROPERTYSET",
        "IFCELEMENTQUANTITY",
        "IFCRELAGGREGATES",
        "IFCRELCONTAINEDINSPATIALSTRUCTURE",
        "IFCRELVOIDSELEMENT",
        "IFCRELFILLSELEMENT",
        "IFCRELDEFINESBYPROPERTIES",
        "IFCRELASSOCIATESMATERIAL",
    ];
    let mut seen_guids = BTreeSet::new();
    let mut void_count = 0;
    let mut fill_count = 0;

    for ent in parsed.entities.values() {
        if ent.name == "IFCRELVOIDSELEMENT" {
            void_count += 1;
        }
        if ent.name == "IFCRELFILLSELEMENT" {
            fill_count += 1;
        }
        if root_types.contains(&ent.name.as_str()) {
            let guid = ent
                .attr(0)
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("missing GlobalId on #{} {}", ent.id, ent.name));
            assert!(
                is_valid_ifc_global_id(guid),
                "invalid 22-char IFC GlobalId '{guid}' on #{} {}",
                ent.id,
                ent.name
            );
            assert!(
                seen_guids.insert(guid.to_string()),
                "duplicate GlobalId '{guid}' on #{} {}",
                ent.id,
                ent.name
            );
        }
    }

    // 3 openings punch voids (Window + Door + Archway), but ONLY 2 are filled (Archway omits fill!)
    assert_eq!(void_count, 3);
    assert_eq!(fill_count, 2);
}

#[test]
fn dangling_step_reference_and_non_ifc_schema_are_rejected() {
    let bad_ref = "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [ReferenceView_V1.2]'),'2;1');
FILE_NAME('bad.ifc','2026-10-01',(''),(''),'','','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#1=IFCCARTESIANPOINT((0.,0.,0.));
#2=IFCAXIS2PLACEMENT3D(#999,$,$);
ENDSEC;
END-ISO-10303-21;";
    let err = import_ifc_step(bad_ref).unwrap_err();
    assert!(matches!(
        err,
        IfcError::DanglingEntityRef {
            from_entity: 2,
            target: 999
        }
    ));

    let bad_schema = bad_ref
        .replace("#999", "#1")
        .replace("IFC4", "AUTOMOTIVE_DESIGN");
    assert!(matches!(
        import_ifc_step(&bad_schema),
        Err(IfcError::UnsupportedSchema(_))
    ));
}

#[test]
fn full_ifc4_export_import_round_trip_preserves_all_bim_categories_and_cjk() {
    let orig = build_showcase_document();
    let step_text = export_ifc4_step(&orig, &[]);
    let imported = import_ifc_step(&step_text).unwrap();

    assert_eq!(
        imported.metadata.project_name,
        "庭院茶亭 · Courtyard Pavilion"
    );
    assert_eq!(imported.metadata.author, "岚·建筑设计 (Mist Architect)");
    assert_eq!(imported.stories.len(), 2);

    let s2 = imported
        .stories
        .values()
        .find(|s| s.name == "2F 观景层")
        .expect("2F story preserved");
    assert!((s2.elevation_mm - 3600.0).abs() < 1e-4);
    assert!((s2.height_mm - 3200.0).abs() < 1e-4);

    // GFA: 12m x 8m (96 m^2) minus 4m x 3m courtyard hole (12 m^2) = 84.0 m^2
    assert!((imported.gross_floor_area_m2() - 84.0).abs() < 1e-4);
    // Glazing: ONLY the 2.4m x 2.1m window = 5.04 m^2 (Door & Archway excluded!)
    assert!((imported.glazing_area_m2() - 5.04).abs() < 1e-4);

    let mut saw_wall = false;
    let mut saw_window = false;
    let mut saw_door = false;
    let mut saw_archway = false;
    let mut saw_slab_with_hole = false;
    let mut saw_circ_col = false;
    let mut saw_rect_col = false;
    let mut saw_roof = false;
    let mut saw_stair = false;
    let mut saw_tea_room = false;
    let mut proxy_solids = 0;

    for el in imported.elements.values() {
        match el {
            BimElement::Wall {
                name,
                start,
                end,
                thickness_mm,
                height_mm,
                justification,
                material,
                ..
            } => {
                saw_wall = true;
                assert_eq!(name, "南立面主墙'A'");
                assert!(start.distance(Vec2d::ZERO) < 1e-3);
                assert!(end.distance(Vec2d::new(12_000.0, 0.0)) < 1e-3);
                assert!((thickness_mm - 240.0).abs() < 1e-3);
                assert!((height_mm - 3600.0).abs() < 1e-3);
                assert_eq!(*justification, WallJustification::Left);
                assert_eq!(material, "Fair-faced Concrete");
            }
            BimElement::Opening {
                name,
                opening_kind: OpeningKind::Window,
                offset_along_mm,
                width_mm,
                height_mm,
                sill_height_mm,
                ..
            } => {
                saw_window = true;
                assert_eq!(name, "观景落地窗");
                assert!((offset_along_mm - 6000.0).abs() < 1e-3);
                assert!((width_mm - 2400.0).abs() < 1e-3);
                assert!((height_mm - 2100.0).abs() < 1e-3);
                assert!((sill_height_mm - 300.0).abs() < 1e-3);
            }
            BimElement::Opening {
                name,
                opening_kind: OpeningKind::Door,
                offset_along_mm,
                width_mm,
                height_mm,
                sill_height_mm,
                swing_positive,
                ..
            } => {
                saw_door = true;
                assert_eq!(name, "入户木门");
                assert!((offset_along_mm - 2000.0).abs() < 1e-3);
                assert!((width_mm - 1100.0).abs() < 1e-3);
                assert!((height_mm - 2300.0).abs() < 1e-3);
                assert!(sill_height_mm.abs() < 1e-3);
                assert!(!*swing_positive);
            }
            BimElement::Opening {
                name,
                opening_kind: OpeningKind::Archway,
                offset_along_mm,
                width_mm,
                height_mm,
                sill_height_mm,
                ..
            } => {
                saw_archway = true;
                assert_eq!(name, "连廊拱洞");
                assert!((offset_along_mm - 10_000.0).abs() < 1e-3);
                assert!((width_mm - 1600.0).abs() < 1e-3);
                assert!((height_mm - 2600.0).abs() < 1e-3);
                assert!(sill_height_mm.abs() < 1e-3);
            }
            BimElement::Slab {
                holes,
                thickness_mm,
                ..
            } => {
                saw_slab_with_hole = holes.len() == 1 && (thickness_mm - 220.0).abs() < 1e-3;
            }
            BimElement::Column {
                circular: true,
                width_mm,
                height_mm,
                material,
                ..
            } => {
                saw_circ_col = true;
                assert!((width_mm - 320.0).abs() < 1e-3);
                assert!((height_mm - 3600.0).abs() < 1e-3);
                assert_eq!(material, "Timber");
            }
            BimElement::Column {
                circular: false,
                width_mm,
                depth_mm,
                material,
                ..
            } => {
                saw_rect_col = true;
                assert!((width_mm - 500.0).abs() < 1e-3);
                assert!((depth_mm - 350.0).abs() < 1e-3);
                assert_eq!(material, "Steel");
            }
            BimElement::Roof {
                base_elevation_mm,
                roof_kind,
                ..
            } => {
                saw_roof = true;
                assert!((base_elevation_mm - 6800.0).abs() < 1e-3);
                match roof_kind {
                    RoofKind::Gable {
                        pitch_deg,
                        overhang_mm,
                        ridge_along_x,
                    } => {
                        assert!((pitch_deg - 24.0).abs() < 1e-3);
                        assert!((overhang_mm - 750.0).abs() < 1e-3);
                        assert!(*ridge_along_x);
                    }
                    other => panic!("expected Gable roof, got {other:?}"),
                }
            }
            BimElement::Stair {
                width_mm,
                total_rise_mm,
                riser_count,
                ..
            } => {
                saw_stair = true;
                assert!((width_mm - 1250.0).abs() < 1e-3);
                assert!((total_rise_mm - 3600.0).abs() < 1e-3);
                assert_eq!(*riser_count, 20);
            }
            BimElement::Room {
                name,
                category,
                boundary,
                ..
            } => {
                if name == "茶室" {
                    saw_tea_room = true;
                    assert_eq!(category, "Hospitality");
                    assert_eq!(boundary.len(), 4);
                }
            }
            BimElement::DirectSolid { mesh, .. } => {
                assert!(!mesh.vertices.is_empty());
                assert!(!mesh.triangles.is_empty());
                proxy_solids += 1;
            }
            BimElement::NurbsSurface { .. } => {}
        }
    }

    assert!(saw_wall);
    assert!(saw_window);
    assert!(saw_door);
    assert!(saw_archway);
    assert!(saw_slab_with_hole);
    assert!(saw_circ_col);
    assert!(saw_rect_col);
    assert!(saw_roof);
    assert!(saw_stair);
    assert!(saw_tea_room);
    // Both NurbsSurface proxy mesh and DirectSolid stone bench reconstruct as rich DirectSolid meshes
    assert_eq!(proxy_solids, 2);
}

#[test]
fn realistic_meter_unit_ifc2x3_archicad_revit_fixture_imports_to_canonical_mm() {
    // Realistic IFC2X3 STEP fixture authored in METRE (`IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.)`),
    // using `IFCWALLSTANDARDCASE`, chained rotated `IFCLOCALPLACEMENT`s, `IFCOPENINGELEMENT` +
    // `IFCWINDOW` + unfilled `Archway`, `IFCSLAB` with `IFCARBITRARYPROFILEDEFWITHVOIDS`,
    // circular `IFCCOLUMN`, `IFCSPACE` (`\X2\83365BA4\X0\`), and `IFCBUILDINGELEMENTPROXY`
    // with `IFCFACETEDBREP` (`IFCCLOSEDSHELL` / `IFCPOLYLOOP`)!
    let ifc2x3_meters = r#"ISO-10303-21;
HEADER;
/* Archicad 27 / Revit IFC2X3 Coordination View 2.0 Meter Fixture */
FILE_DESCRIPTION(('ViewDefinition [CoordinationView_V2.0]'),'2;1');
FILE_NAME('tea_pavilion_2x3.ifc','2026-10-01T10:00:00',('\X2\5C9A00B75EFA7B518BBE8BA1\X0\'),('Mist Architect'),'Archicad 27.0','Archicad','');
FILE_SCHEMA(('IFC2X3'));
ENDSEC;
DATA;
#1=IFCPERSON($,'\X2\5C9A00B75EFA7B518BBE8BA1\X0\',$,$,$,$,$,$);
#2=IFCORGANIZATION($,'Mist Architect',$,$,$);
#3=IFCPERSONANDORGANIZATION(#1,#2,$);
#4=IFCAPPLICATION(#2,'27.0','Archicad','GS');
#5=IFCOWNERHISTORY(#3,#4,$,.ADDED.,$,$,$,1760000000);
#6=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);
#7=IFCSIUNIT(*,.AREAUNIT.,$,.SQUARE_METRE.);
#8=IFCSIUNIT(*,.VOLUMEUNIT.,$,.CUBIC_METRE.);
#9=IFCSIUNIT(*,.PLANEANGLEUNIT.,$,.RADIAN.);
#10=IFCUNITASSIGNMENT((#6,#7,#8,#9));
#11=IFCCARTESIANPOINT((0.,0.,0.));
#12=IFCDIRECTION((0.,0.,1.));
#13=IFCDIRECTION((1.,0.,0.));
#14=IFCDIRECTION((0.,1.,0.));
#15=IFCAXIS2PLACEMENT3D(#11,#12,#13);
#16=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.0E-5,#15,$);
#17=IFCPROJECT('0xScRe4L19Q82kLmN1pQrS',#5,'\X2\83365BA4\X0\ Pavilion 2X3',$,$,$,$,(#16),#10);
#18=IFCLOCALPLACEMENT($,#15);
#19=IFCSITE('1xScRe4L19Q82kLmN1pQrS',#5,'Site',$,$,#18,$,$,.ELEMENT.,$,$,0.,$,$);
#20=IFCLOCALPLACEMENT(#18,#15);
#21=IFCBUILDING('2xScRe4L19Q82kLmN1pQrS',#5,'Building',$,$,#20,$,$,.ELEMENT.,0.,0.,$);
#22=IFCCARTESIANPOINT((0.,0.,0.));
#23=IFCAXIS2PLACEMENT3D(#22,#12,#13);
#24=IFCLOCALPLACEMENT(#20,#23);
#25=IFCBUILDINGSTOREY('3xScRe4L19Q82kLmN1pQrS',#5,'1F Ground',$,$,#24,$,'1F Ground',.ELEMENT.,0.);
#26=IFCCARTESIANPOINT((0.,0.,3.6));
#27=IFCAXIS2PLACEMENT3D(#26,#12,#13);
#28=IFCLOCALPLACEMENT(#20,#27);
#29=IFCBUILDINGSTOREY('0yScRe4L19Q82kLmN1pQrS',#5,'2F Upper',$,$,#28,$,'2F Upper',.ELEMENT.,3.6);
#30=IFCRELAGGREGATES('1yScRe4L19Q82kLmN1pQrS',#5,$,$,#17,(#19));
#31=IFCRELAGGREGATES('2yScRe4L19Q82kLmN1pQrS',#5,$,$,#19,(#21));
#32=IFCRELAGGREGATES('3yScRe4L19Q82kLmN1pQrS',#5,$,$,#21,(#25,#29));
/* Rotated East Wall along +Y from (8.0m, 0.0m) to (8.0m, 6.0m), 0.25m thick, 3.6m high */
#40=IFCCARTESIANPOINT((8.,0.,0.));
#41=IFCAXIS2PLACEMENT3D(#40,#12,#14);
#42=IFCLOCALPLACEMENT(#24,#41);
#43=IFCCARTESIANPOINT((0.,0.));
#44=IFCCARTESIANPOINT((6.,0.));
#45=IFCPOLYLINE((#43,#44));
#46=IFCSHAPEREPRESENTATION(#16,'Axis','Curve2D',(#45));
#47=IFCCARTESIANPOINT((3.,0.));
#48=IFCDIRECTION((1.,0.));
#49=IFCAXIS2PLACEMENT2D(#47,#48);
#50=IFCRECTANGLEPROFILEDEF(.AREA.,$,#49,6.,0.25);
#51=IFCEXTRUDEDAREASOLID(#50,#15,#12,3.6);
#52=IFCSHAPEREPRESENTATION(#16,'Body','SweptSolid',(#51));
#53=IFCPRODUCTDEFINITIONSHAPE($,$,(#46,#52));
#54=IFCWALLSTANDARDCASE('0zScRe4L19Q82kLmN1pQrS',#5,'East Concrete Wall',$,$,#42,#53,'W-01');
/* Window on East Wall at offset 3.0m, sill 0.9m, 1.8m x 1.5m */
#60=IFCCARTESIANPOINT((3.,0.,0.9));
#61=IFCAXIS2PLACEMENT3D(#60,#12,#13);
#62=IFCLOCALPLACEMENT(#42,#61);
#63=IFCCARTESIANPOINT((0.,0.));
#64=IFCAXIS2PLACEMENT2D(#63,#48);
#65=IFCRECTANGLEPROFILEDEF(.AREA.,$,#64,1.8,0.25);
#66=IFCEXTRUDEDAREASOLID(#65,#15,#12,1.5);
#67=IFCSHAPEREPRESENTATION(#16,'Body','SweptSolid',(#66));
#68=IFCPRODUCTDEFINITIONSHAPE($,$,(#67));
#69=IFCOPENINGELEMENT('1zScRe4L19Q82kLmN1pQrS',#5,'Win Opening',$,$,#62,#68,$);
#70=IFCRELVOIDSELEMENT('2zScRe4L19Q82kLmN1pQrS',#5,$,$,#54,#69);
#71=IFCLOCALPLACEMENT(#62,#15);
#72=IFCWINDOW('3zScRe4L19Q82kLmN1pQrS',#5,'East Garden Window',$,$,#71,#68,'WIN-01',1.5,1.8);
#73=IFCRELFILLSELEMENT('0AScRe4L19Q82kLmN1pQrS',#5,$,$,#69,#72);
/* Slab 8m x 6m with 2m x 2m inner courtyard void, 0.2m thick */
#80=IFCCARTESIANPOINT((0.,0.,-0.2));
#81=IFCAXIS2PLACEMENT3D(#80,#12,#13);
#82=IFCLOCALPLACEMENT(#24,#81);
#83=IFCCARTESIANPOINT((0.,0.));
#84=IFCCARTESIANPOINT((8.,0.));
#85=IFCCARTESIANPOINT((8.,6.));
#86=IFCCARTESIANPOINT((0.,6.));
#87=IFCPOLYLINE((#83,#84,#85,#86,#83));
#88=IFCCARTESIANPOINT((3.,2.));
#89=IFCCARTESIANPOINT((5.,2.));
#90=IFCCARTESIANPOINT((5.,4.));
#91=IFCCARTESIANPOINT((3.,4.));
#92=IFCPOLYLINE((#88,#89,#90,#91,#88));
#93=IFCARBITRARYPROFILEDEFWITHVOIDS(.AREA.,$,#87,(#92));
#94=IFCEXTRUDEDAREASOLID(#93,#15,#12,0.2);
#95=IFCSHAPEREPRESENTATION(#16,'Body','SweptSolid',(#94));
#96=IFCPRODUCTDEFINITIONSHAPE($,$,(#95));
#97=IFCSLAB('1AScRe4L19Q82kLmN1pQrS',#5,'Ground Courtyard Slab',$,$,#82,#96,'SL-01',.FLOOR.);
/* Circular Column at (4.0m, 1.0m), radius 0.175m (d=350mm), h=3.6m */
#100=IFCCARTESIANPOINT((4.,1.,0.));
#101=IFCAXIS2PLACEMENT3D(#100,#12,#13);
#102=IFCLOCALPLACEMENT(#24,#101);
#103=IFCCIRCLEPROFILEDEF(.AREA.,$,#64,0.175);
#104=IFCEXTRUDEDAREASOLID(#103,#15,#12,3.6);
#105=IFCSHAPEREPRESENTATION(#16,'Body','SweptSolid',(#104));
#106=IFCPRODUCTDEFINITIONSHAPE($,$,(#105));
#107=IFCCOLUMN('2AScRe4L19Q82kLmN1pQrS',#5,'Timber Round Col',$,$,#102,#106,'C-01');
/* IfcSpace Tea Room (4m x 3m) */
#110=IFCLOCALPLACEMENT(#24,#15);
#111=IFCCARTESIANPOINT((0.,0.));
#112=IFCCARTESIANPOINT((4.,0.));
#113=IFCCARTESIANPOINT((4.,3.));
#114=IFCCARTESIANPOINT((0.,3.));
#115=IFCPOLYLINE((#111,#112,#113,#114,#111));
#116=IFCARBITRARYCLOSEDPROFILEDEF(.AREA.,$,#115);
#117=IFCEXTRUDEDAREASOLID(#116,#15,#12,3.4);
#118=IFCSHAPEREPRESENTATION(#16,'Body','SweptSolid',(#117));
#119=IFCPRODUCTDEFINITIONSHAPE($,$,(#118));
#120=IFCSPACE('3AScRe4L19Q82kLmN1pQrS',#5,'RM-01',$,'Tea',#110,#119,'\X2\83365BA4\X0\',.ELEMENT.,.INTERNAL.,0.);
#121=IFCRELAGGREGATES('0BScRe4L19Q82kLmN1pQrS',#5,$,$,#25,(#120));
/* IfcBuildingElementProxy with IfcFacetedBrep 1m x 1m x 0.5m stone block at (1m, 1m, 0m) */
#130=IFCCARTESIANPOINT((1.,1.,0.));
#131=IFCCARTESIANPOINT((2.,1.,0.));
#132=IFCCARTESIANPOINT((2.,2.,0.));
#133=IFCCARTESIANPOINT((1.,2.,0.));
#134=IFCCARTESIANPOINT((1.,1.,0.5));
#135=IFCCARTESIANPOINT((2.,1.,0.5));
#136=IFCCARTESIANPOINT((2.,2.,0.5));
#137=IFCCARTESIANPOINT((1.,2.,0.5));
#138=IFCPOLYLOOP((#130,#133,#132,#131));
#139=IFCPOLYLOOP((#134,#135,#136,#137));
#140=IFCPOLYLOOP((#130,#131,#135,#134));
#141=IFCPOLYLOOP((#132,#133,#137,#136));
#142=IFCPOLYLOOP((#131,#132,#136,#135));
#143=IFCPOLYLOOP((#133,#130,#134,#137));
#144=IFCFACEOUTERBOUND(#138,.T.);
#145=IFCFACEOUTERBOUND(#139,.T.);
#146=IFCFACEOUTERBOUND(#140,.T.);
#147=IFCFACEOUTERBOUND(#141,.T.);
#148=IFCFACEOUTERBOUND(#142,.T.);
#149=IFCFACEOUTERBOUND(#143,.T.);
#150=IFCFACE((#144));
#151=IFCFACE((#145));
#152=IFCFACE((#146));
#153=IFCFACE((#147));
#154=IFCFACE((#148));
#155=IFCFACE((#149));
#156=IFCCLOSEDSHELL((#150,#151,#152,#153,#154,#155));
#157=IFCFACETEDBREP(#156);
#158=IFCSHAPEREPRESENTATION(#16,'Body','Brep',(#157));
#159=IFCPRODUCTDEFINITIONSHAPE($,$,(#158));
#160=IFCBUILDINGELEMENTPROXY('1BScRe4L19Q82kLmN1pQrS',#5,'Stone Altar',$,$,#110,#159,'PRX-01',.NOTDEFINED.);
#161=IFCRELCONTAINEDINSPATIALSTRUCTURE('2BScRe4L19Q82kLmN1pQrS',#5,$,$,(#54,#72,#97,#107,#160),#25);
ENDSEC;
END-ISO-10303-21;
"#;

    let doc = import_ifc_step(ifc2x3_meters).unwrap();
    assert_eq!(doc.metadata.display_unit, Unit::Meter);
    assert_eq!(doc.metadata.project_name, "茶室 Pavilion 2X3");
    assert_eq!(doc.metadata.author, "岚·建筑设计");
    assert_eq!(doc.stories.len(), 2);
    assert!((doc.story_elevation(2) - 3600.0).abs() < 1e-4);

    // 8m x 6m (48 m^2) - 2m x 2m (4 m^2) = 44.0 m^2
    assert!((doc.gross_floor_area_m2() - 44.0).abs() < 1e-4);
    // 1.8m x 1.5m = 2.7 m^2 glazing
    assert!((doc.glazing_area_m2() - 2.7).abs() < 1e-4);

    // Rotated East Wall runs from (8000, 0) to (8000, 6000) in canonical mm!
    let east_wall = doc
        .elements
        .values()
        .find_map(|el| match el {
            BimElement::Wall {
                start,
                end,
                thickness_mm,
                height_mm,
                ..
            } => Some((*start, *end, *thickness_mm, *height_mm)),
            _ => None,
        })
        .expect("East wall imported");
    assert!(east_wall.0.distance(Vec2d::new(8000.0, 0.0)) < 1e-3);
    assert!(east_wall.1.distance(Vec2d::new(8000.0, 6000.0)) < 1e-3);
    assert!((east_wall.2 - 250.0).abs() < 1e-3);
    assert!((east_wall.3 - 3600.0).abs() < 1e-3);

    // Window offset 3000mm along rotated wall, sill 900mm, 1800x1500mm
    let win = doc
        .elements
        .values()
        .find_map(|el| match el {
            BimElement::Opening {
                offset_along_mm,
                width_mm,
                height_mm,
                sill_height_mm,
                ..
            } => Some((*offset_along_mm, *width_mm, *height_mm, *sill_height_mm)),
            _ => None,
        })
        .expect("Window imported");
    assert!((win.0 - 3000.0).abs() < 1e-3);
    assert!((win.1 - 1800.0).abs() < 1e-3);
    assert!((win.2 - 1500.0).abs() < 1e-3);
    assert!((win.3 - 900.0).abs() < 1e-3);

    // FacetedBrep stone block: 1000 x 1000 x 500 mm = 500_000_000 mm^3
    let brep_vol = doc
        .elements
        .values()
        .find_map(|el| match el {
            BimElement::DirectSolid { mesh, .. } => Some(mesh.volume_mm3()),
            _ => None,
        })
        .expect("FacetedBrep DirectSolid imported");
    assert!((brep_vol - 500_000_000.0).abs() < 1.0);
}

#[test]
fn revit_foot_conversion_unit_and_mapped_item_column_import_to_mm() {
    // Revit imperial `FOOT` (`304.8 mm`) using `IFCCONVERSIONBASEDUNIT` + `IFCMAPPEDITEM`
    let revit_feet = r#"ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [ReferenceView_V1.2]'),'2;1');
FILE_NAME('revit_imperial.ifc','2026-10-01',('Architect'),('Mist Architect'),'Revit','Revit','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#1=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);
#2=IFCMEASUREWITHUNIT(IFCLENGTHMEASURE(0.3048),#1);
#3=IFCDIMENSIONALEXPONENTS(1,0,0,0,0,0,0);
#4=IFCCONVERSIONBASEDUNIT(#3,.LENGTHUNIT.,'FOOT',#2);
#5=IFCUNITASSIGNMENT((#4));
#6=IFCCARTESIANPOINT((0.,0.,0.));
#7=IFCDIRECTION((0.,0.,1.));
#8=IFCDIRECTION((1.,0.,0.));
#9=IFCAXIS2PLACEMENT3D(#6,#7,#8);
#10=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.0E-5,#9,$);
#11=IFCPROJECT('0CScRe4L19Q82kLmN1pQrS',$,'Imperial Studio',$,$,$,$,(#10),#5);
#12=IFCLOCALPLACEMENT($,#9);
#13=IFCBUILDINGSTOREY('1CScRe4L19Q82kLmN1pQrS',$,'Level 1',$,$,#12,$,'Level 1',.ELEMENT.,0.);
/* 10 ft high, 1 ft diameter round column at (10 ft, 20 ft) via IfcMappedItem */
#20=IFCCARTESIANPOINT((10.,20.,0.));
#21=IFCAXIS2PLACEMENT3D(#20,#7,#8);
#22=IFCLOCALPLACEMENT(#12,#21);
#23=IFCCARTESIANPOINT((0.,0.));
#24=IFCDIRECTION((1.,0.));
#25=IFCAXIS2PLACEMENT2D(#23,#24);
#26=IFCCIRCLEPROFILEDEF(.AREA.,$,#25,0.5);
#27=IFCEXTRUDEDAREASOLID(#26,#9,#7,10.);
#28=IFCSHAPEREPRESENTATION(#10,'Body','SweptSolid',(#27));
#29=IFCREPRESENTATIONMAP(#9,#28);
#30=IFCCARTESIANTRANSFORMATIONOPERATOR3D(#8,$,#6,1.,#7);
#31=IFCMAPPEDITEM(#29,#30);
#32=IFCSHAPEREPRESENTATION(#10,'Body','MappedRepresentation',(#31));
#33=IFCPRODUCTDEFINITIONSHAPE($,$,(#32));
#34=IFCCOLUMN('2CScRe4L19Q82kLmN1pQrS',$,'1ft Timber Post',$,$,#22,#33,'C-FT',.COLUMN.);
#35=IFCRELCONTAINEDINSPATIALSTRUCTURE('3CScRe4L19Q82kLmN1pQrS',$,$,$,(#34),#13);
ENDSEC;
END-ISO-10303-21;"#;

    let doc = import_ifc_step(revit_feet).unwrap();
    assert_eq!(doc.metadata.display_unit, Unit::Foot);
    let col = doc.elements.values().next().unwrap();
    match col {
        BimElement::Column {
            center,
            width_mm,
            height_mm,
            circular,
            ..
        } => {
            assert!(*circular);
            assert!((center.x - 3048.0).abs() < 1e-3);
            assert!((center.y - 6096.0).abs() < 1e-3);
            assert!((width_mm - 304.8).abs() < 1e-3);
            assert!((height_mm - 3048.0).abs() < 1e-3);
        }
        other => panic!("expected Column, got {other:?}"),
    }
}

#[test]
fn atomic_ifc4_disk_export_and_import_file_round_trip() {
    let dir = std::env::temp_dir().join(format!("mrarch-ifc-file-test-{}", std::process::id()));
    let ifc_path = dir.join("courtyard.ifc");
    let doc = build_showcase_document();

    export_ifc4_file(&ifc_path, &doc, &[]).unwrap();
    let reloaded = import_ifc_file(&ifc_path).unwrap();
    assert_eq!(reloaded.elements.len(), doc.elements.len());
    assert_eq!(reloaded.stories.len(), doc.stories.len());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cyclic_local_placement_is_caught_cleanly_without_stack_overflow() {
    let cyclic = "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [ReferenceView_V1.2]'),'2;1');
FILE_NAME('cyclic.ifc','2026-10-01',(''),(''),'','','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#1=IFCCARTESIANPOINT((0.,0.,0.));
#2=IFCAXIS2PLACEMENT3D(#1,$,$);
#3=IFCLOCALPLACEMENT(#4,#2);
#4=IFCLOCALPLACEMENT(#3,#2);
#5=IFCBUILDINGSTOREY('0DScRe4L19Q82kLmN1pQrS',$,'1F',$,$,#3,$,'1F',.ELEMENT.,0.);
ENDSEC;
END-ISO-10303-21;";
    let err = import_ifc_step(cyclic).unwrap_err();
    assert!(matches!(err, IfcError::CyclicPlacement(_)));
}

#[test]
fn caller_supplied_body_mesh_exports_pitched_roof_and_nurbs_polygonal_facesets() {
    let mut doc = Document::new("CustomBodiesExport");
    doc.apply_op(Op::AddElement {
        element: BimElement::Roof {
            id: 1,
            name: "Pitched Roof".into(),
            story_id: 1,
            layer: "Roofs".into(),
            footprint: Document::rect_loop(0.0, 0.0, 8000.0, 6000.0),
            thickness_mm: 200.0,
            base_elevation_mm: 3300.0,
            roof_kind: RoofKind::Shed {
                pitch_deg: 15.0,
                overhang_mm: 400.0,
            },
            material: "Zinc".into(),
        },
    })
    .unwrap();

    let roof_mesh = BodyMesh::from_box(
        1,
        "Pitched Roof",
        ElementCategory::Roof,
        [80, 80, 85, 255],
        Vec3d::new(-400.0, -400.0, 3300.0),
        Vec3d::new(8400.0, 6400.0, 4800.0),
    );
    let step_text = export_ifc4_step(&doc, &[roof_mesh]);
    assert!(step_text.contains("IFCPOLYGONALFACESET"));
    assert!(step_text.contains(".SHED_ROOF."));

    let round = import_ifc_step(&step_text).unwrap();
    match round.elements.values().next().unwrap() {
        BimElement::Roof {
            roof_kind:
                RoofKind::Shed {
                    pitch_deg,
                    overhang_mm,
                },
            footprint,
            ..
        } => {
            assert!((pitch_deg - 15.0).abs() < 1e-4);
            assert!((overhang_mm - 400.0).abs() < 1e-4);
            assert_eq!(footprint.len(), 4);
        }
        other => panic!("expected Shed Roof, got {other:?}"),
    }
}

#[test]
fn indexed_polycurve_slab_and_aggregated_stair_flight_import_cleanly() {
    let fixture = r#"ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [ReferenceView_V1.2]'),'2;1');
FILE_NAME('polycurve_stair.ifc','2026-10-01',(''),(''),'','','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#1=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);
#2=IFCUNITASSIGNMENT((#1));
#3=IFCCARTESIANPOINT((0.,0.,0.));
#4=IFCDIRECTION((0.,0.,1.));
#5=IFCDIRECTION((1.,0.,0.));
#6=IFCAXIS2PLACEMENT3D(#3,#4,#5);
#7=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.0E-5,#6,$);
#8=IFCPROJECT('0EScRe4L19Q82kLmN1pQrS',$,'Polycurve Stair',$,$,$,$,(#7),#2);
#9=IFCLOCALPLACEMENT($,#6);
#10=IFCBUILDINGSTOREY('1EScRe4L19Q82kLmN1pQrS',$,'1F',$,$,#9,$,'1F',.ELEMENT.,0.);
#11=IFCCARTESIANPOINTLIST2D(((0.,0.),(5000.,0.),(5000.,4000.),(0.,4000.)));
#12=IFCINDEXEDPOLYCURVE(#11,(IFCLINEINDEX((1,2,3,4,1))),.F.);
#13=IFCARBITRARYCLOSEDPROFILEDEF(.AREA.,$,#12);
#14=IFCEXTRUDEDAREASOLID(#13,#6,#4,200.);
#15=IFCSHAPEREPRESENTATION(#7,'Body','SweptSolid',(#14));
#16=IFCPRODUCTDEFINITIONSHAPE($,$,(#15));
#17=IFCSLAB('2EScRe4L19Q82kLmN1pQrS',$,'Indexed Slab',$,$,#9,#16,$,.FLOOR.);
#20=IFCSTAIR('3EScRe4L19Q82kLmN1pQrS',$,'Main Stair',$,$,#9,$,$,.STRAIGHT_RUN_STAIR.);
#21=IFCSTAIRFLIGHT('0FScRe4L19Q82kLmN1pQrS',$,'Flight 1',$,$,#9,#16,$,18,18,180.,280.,.STRAIGHT.);
#22=IFCRELAGGREGATES('1FScRe4L19Q82kLmN1pQrS',$,$,$,#20,(#21));
#23=IFCRELCONTAINEDINSPATIALSTRUCTURE('2FScRe4L19Q82kLmN1pQrS',$,$,$,(#17,#20),#10);
ENDSEC;
END-ISO-10303-21;"#;

    let doc = import_ifc_step(fixture).unwrap();
    assert!((doc.gross_floor_area_m2() - 20.0).abs() < 1e-4);
    let stairs: Vec<_> = doc
        .elements
        .values()
        .filter(|e| matches!(e, BimElement::Stair { .. }))
        .collect();
    // Aggregated flight is folded into its parent IfcStair without duplicating
    assert_eq!(stairs.len(), 1);
    if let BimElement::Stair {
        riser_count,
        total_rise_mm,
        start,
        end,
        ..
    } = stairs[0]
    {
        assert_eq!(*riser_count, 18);
        assert!((total_rise_mm - 3240.0).abs() < 1e-3);
        assert!(((end.x - start.x) - 5040.0).abs() < 1e-3);
    }
}
