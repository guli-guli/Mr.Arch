//! ISO 10303-21 STEP `IFC4` (`ReferenceView_V1.2`) exporter compatible with
//! Archicad 27/29 and Autodesk Revit.

use crate::nurbs_tess::{
    is_shell_topologically_closed, polygon_newell_unnormalized, tessellate_nurbs_surface,
};
use crate::step::{encode_step_string, IfcError};
use mrarch_core::{
    deterministic_ifc_guid, polygon_area_2d, BimElement, BodyMesh, Document, ElementId,
    OpeningKind, RoofKind, Story, StoryId, Vec2d, Vec3d, WallJustification,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static IFC_TMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// Formats an `f64` as a valid ISO 10303-21 STEP `REAL` literal (always containing `.`).
fn fmt_real(v: f64) -> String {
    let clean = if !v.is_finite() || v.abs() < 1e-11 {
        0.0
    } else {
        v
    };
    let s = format!("{clean:.6}");
    s.trim_end_matches('0').to_string()
}

struct StepBuilder {
    next_id: u64,
    lines: Vec<String>,
    project_seed: String,
    guid_seq: u64,
    material_cache: BTreeMap<String, u64>,
    mat_targets: BTreeMap<u64, Vec<u64>>,
}

impl StepBuilder {
    fn new(project_seed: String) -> Self {
        Self {
            next_id: 1,
            lines: Vec::with_capacity(512),
            project_seed,
            guid_seq: 1,
            material_cache: BTreeMap::new(),
            mat_targets: BTreeMap::new(),
        }
    }

    fn push(&mut self, entity: &str, args: &str) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.lines.push(format!("#{id}={entity}({args});"));
        id
    }

    fn element_guid(&self, element_id: ElementId) -> String {
        deterministic_ifc_guid(&format!("{}:element", self.project_seed), element_id)
    }

    fn scoped_guid(&mut self, scope: &str, key: u64) -> String {
        let seq = self.guid_seq;
        self.guid_seq += 1;
        deterministic_ifc_guid(&format!("{}:{scope}:{seq}", self.project_seed), key)
    }

    fn pt2(&mut self, x: f64, y: f64) -> u64 {
        self.push(
            "IFCCARTESIANPOINT",
            &format!("({},{})", fmt_real(x), fmt_real(y)),
        )
    }

    fn pt3(&mut self, x: f64, y: f64, z: f64) -> u64 {
        self.push(
            "IFCCARTESIANPOINT",
            &format!("({},{},{})", fmt_real(x), fmt_real(y), fmt_real(z)),
        )
    }

    fn dir2(&mut self, x: f64, y: f64) -> u64 {
        self.push(
            "IFCDIRECTION",
            &format!("({},{})", fmt_real(x), fmt_real(y)),
        )
    }

    fn dir3(&mut self, x: f64, y: f64, z: f64) -> u64 {
        self.push(
            "IFCDIRECTION",
            &format!("({},{},{})", fmt_real(x), fmt_real(y), fmt_real(z)),
        )
    }

    fn axis2_2d(&mut self, x: f64, y: f64, dx: f64, dy: f64) -> u64 {
        let p = self.pt2(x, y);
        let d = self.dir2(dx, dy);
        self.push("IFCAXIS2PLACEMENT2D", &format!("#{p},#{d}"))
    }

    fn axis2_3d(&mut self, origin: Vec3d, z_axis: Vec3d, x_axis: Vec3d) -> u64 {
        let p = self.pt3(origin.x, origin.y, origin.z);
        let dz = self.dir3(z_axis.x, z_axis.y, z_axis.z);
        let dx = self.dir3(x_axis.x, x_axis.y, x_axis.z);
        self.push("IFCAXIS2PLACEMENT3D", &format!("#{p},#{dz},#{dx}"))
    }

    fn local_placement(
        &mut self,
        parent_lp: Option<u64>,
        origin: Vec3d,
        z_axis: Vec3d,
        x_axis: Vec3d,
    ) -> u64 {
        let ax = self.axis2_3d(origin, z_axis, x_axis);
        match parent_lp {
            Some(pid) => self.push("IFCLOCALPLACEMENT", &format!("#{pid},#{ax}")),
            None => self.push("IFCLOCALPLACEMENT", &format!("$,#{ax}")),
        }
    }

    fn closed_polyline_2d(&mut self, loop_pts: &[Vec2d]) -> u64 {
        let mut ids = Vec::with_capacity(loop_pts.len() + 1);
        for p in loop_pts {
            ids.push(self.pt2(p.x, p.y));
        }
        if let (Some(&first), Some(&last)) = (loop_pts.first(), loop_pts.last()) {
            if first.distance(last) > 1e-6 {
                ids.push(ids[0]);
            }
        }
        let refs = ids
            .iter()
            .map(|i| format!("#{i}"))
            .collect::<Vec<_>>()
            .join(",");
        self.push("IFCPOLYLINE", &format!("({refs})"))
    }

    fn assign_material(&mut self, element_step_id: u64, material_name: &str) {
        let trimmed = material_name.trim();
        if trimmed.is_empty() {
            return;
        }
        let mat_id = if let Some(&existing) = self.material_cache.get(trimmed) {
            existing
        } else {
            let m = self.push(
                "IFCMATERIAL",
                &format!("{},$,$", encode_step_string(trimmed)),
            );
            self.material_cache.insert(trimmed.to_string(), m);
            m
        };
        self.mat_targets
            .entry(mat_id)
            .or_default()
            .push(element_step_id);
    }

    fn prop_bool(&mut self, name: &str, val: bool) -> u64 {
        let b = if val { ".T." } else { ".F." };
        self.push(
            "IFCPROPERTYSINGLEVALUE",
            &format!("{},$,IFCBOOLEAN({b}),$", encode_step_string(name)),
        )
    }

    fn prop_label(&mut self, name: &str, val: &str) -> u64 {
        self.push(
            "IFCPROPERTYSINGLEVALUE",
            &format!(
                "{},$,IFCLABEL({}),$",
                encode_step_string(name),
                encode_step_string(val)
            ),
        )
    }

    fn prop_real(&mut self, name: &str, type_wrapper: &str, val: f64) -> u64 {
        self.push(
            "IFCPROPERTYSINGLEVALUE",
            &format!(
                "{},$,{type_wrapper}({}),$",
                encode_step_string(name),
                fmt_real(val)
            ),
        )
    }

    fn prop_int(&mut self, name: &str, val: i64) -> u64 {
        self.push(
            "IFCPROPERTYSINGLEVALUE",
            &format!("{},$,IFCINTEGER({val}),$", encode_step_string(name)),
        )
    }

    fn attach_pset(
        &mut self,
        owner_hist: u64,
        pset_name: &str,
        prop_ids: &[u64],
        target_step_id: u64,
        key: u64,
    ) {
        let pset_guid = self.scoped_guid("pset", key);
        let props_list = prop_ids
            .iter()
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>()
            .join(",");
        let pset_id = self.push(
            "IFCPROPERTYSET",
            &format!(
                "{},#{owner_hist},{},$,({props_list})",
                encode_step_string(&pset_guid),
                encode_step_string(pset_name)
            ),
        );
        let rel_guid = self.scoped_guid("relpset", key);
        self.push(
            "IFCRELDEFINESBYPROPERTIES",
            &format!(
                "{},#{owner_hist},$,$,(#{target_step_id}),#{pset_id}",
                encode_step_string(&rel_guid)
            ),
        );
    }

    fn emit_polygonal_face_set(&mut self, mesh: &BodyMesh, local_offset: Vec3d) -> Option<u64> {
        fn intern_raw(
            world_pt: Vec3d,
            local_offset: Vec3d,
            raw_coords: &mut Vec<Vec3d>,
            raw_vert_map: &mut BTreeMap<[i64; 3], usize>,
        ) -> Option<usize> {
            if !world_pt.is_finite() {
                return None;
            }
            let p = world_pt - local_offset;
            let key = [
                (p.x * 1_000.0).round() as i64,
                (p.y * 1_000.0).round() as i64,
                (p.z * 1_000.0).round() as i64,
            ];
            if let Some(&idx_1based) = raw_vert_map.get(&key) {
                Some(idx_1based)
            } else {
                raw_coords.push(p);
                let idx_1based = raw_coords.len();
                raw_vert_map.insert(key, idx_1based);
                Some(idx_1based)
            }
        }

        let mut raw_coords: Vec<Vec3d> = Vec::new();
        let mut raw_vert_map: BTreeMap<[i64; 3], usize> = BTreeMap::new();

        let validate_welded_ring =
            |mut ring: Vec<usize>, coords: &[Vec3d]| -> Option<(Vec<usize>, Vec3d)> {
                ring.dedup();
                while ring.len() >= 2 && ring.first() == ring.last() {
                    ring.pop();
                }
                if ring.len() < 3 {
                    return None;
                }
                // IFC4 IfcIndexedPolygonalFace requires distinct vertex indices within each loop
                let distinct: BTreeSet<usize> = ring.iter().copied().collect();
                if distinct.len() != ring.len() {
                    return None;
                }
                let pts: Vec<Vec3d> = ring.iter().map(|&idx| coords[idx - 1]).collect();
                let area_vec = polygon_newell_unnormalized(&pts);
                let double_area = area_vec.length();
                if !double_area.is_finite() || double_area <= 2e-6 {
                    return None;
                }
                let unit_n = area_vec / double_area;
                if pts.len() > 3 {
                    let plane_tol = (double_area.sqrt() * 0.02).max(0.5);
                    let o = pts[0];
                    if pts.iter().any(|&p| (p - o).dot(unit_n).abs() > plane_tol) {
                        return None;
                    }
                }
                Some((ring, unit_n))
            };

        struct ValidFace {
            outer: Vec<usize>,
            holes: Vec<Vec<usize>>,
        }

        let mut valid_faces: Vec<ValidFace> = Vec::new();
        let mut dropped_any_face = false;

        if !mesh.faces.is_empty() {
            for fp in &mesh.faces {
                if fp.internal_contact {
                    continue;
                }
                if fp.outer_loop.len() < 3 {
                    dropped_any_face = true;
                    continue;
                }
                let Some(raw_outer) = fp
                    .outer_loop
                    .iter()
                    .map(|&p| intern_raw(p, local_offset, &mut raw_coords, &mut raw_vert_map))
                    .collect::<Option<Vec<usize>>>()
                else {
                    dropped_any_face = true;
                    continue;
                };
                let Some((outer, outer_n)) = validate_welded_ring(raw_outer, &raw_coords) else {
                    dropped_any_face = true;
                    continue;
                };
                let outer_origin = raw_coords[outer[0] - 1];
                let mut valid_holes = Vec::new();
                let mut hole_invalid = false;
                for hole in &fp.holes {
                    if hole.len() < 3 {
                        hole_invalid = true;
                        break;
                    }
                    let Some(raw_hole) = hole
                        .iter()
                        .map(|&p| intern_raw(p, local_offset, &mut raw_coords, &mut raw_vert_map))
                        .collect::<Option<Vec<usize>>>()
                    else {
                        hole_invalid = true;
                        break;
                    };
                    let Some((mut h_ring, hole_n)) = validate_welded_ring(raw_hole, &raw_coords)
                    else {
                        hole_invalid = true;
                        break;
                    };
                    let coplanar_tol = 0.5;
                    if h_ring.iter().any(|&idx| {
                        (raw_coords[idx - 1] - outer_origin).dot(outer_n).abs() > coplanar_tol
                    }) {
                        hole_invalid = true;
                        break;
                    }
                    // Inner void loops must have opposite winding to their enclosing outer loop
                    if hole_n.dot(outer_n) > 0.0 {
                        h_ring.reverse();
                    }
                    valid_holes.push(h_ring);
                }
                if hole_invalid {
                    dropped_any_face = true;
                    continue;
                }
                valid_faces.push(ValidFace {
                    outer,
                    holes: valid_holes,
                });
            }
        } else {
            for &[i0, i1, i2] in &mesh.triangles {
                let (Some(&p0), Some(&p1), Some(&p2)) = (
                    mesh.vertices.get(i0 as usize),
                    mesh.vertices.get(i1 as usize),
                    mesh.vertices.get(i2 as usize),
                ) else {
                    dropped_any_face = true;
                    continue;
                };
                let (Some(a), Some(b), Some(c)) = (
                    intern_raw(p0, local_offset, &mut raw_coords, &mut raw_vert_map),
                    intern_raw(p1, local_offset, &mut raw_coords, &mut raw_vert_map),
                    intern_raw(p2, local_offset, &mut raw_coords, &mut raw_vert_map),
                ) else {
                    dropped_any_face = true;
                    continue;
                };
                let Some((tri_ring, _)) = validate_welded_ring(vec![a, b, c], &raw_coords) else {
                    dropped_any_face = true;
                    continue;
                };
                valid_faces.push(ValidFace {
                    outer: tri_ring,
                    holes: Vec::new(),
                });
            }
        }

        if valid_faces.is_empty() {
            return None;
        }

        // Compact emitted coordinate table strictly to vertices referenced by valid faces
        let mut remap: BTreeMap<usize, usize> = BTreeMap::new();
        let mut coords: Vec<Vec3d> = Vec::new();
        let mut map_idx = |old_1based: usize| -> usize {
            *remap.entry(old_1based).or_insert_with(|| {
                coords.push(raw_coords[old_1based - 1]);
                coords.len()
            })
        };

        let mut face_step_ids = Vec::with_capacity(valid_faces.len());
        let mut topology_loops: Vec<Vec<usize>> = Vec::with_capacity(valid_faces.len());

        for vf in valid_faces {
            let outer_mapped: Vec<usize> = vf.outer.into_iter().map(&mut map_idx).collect();
            topology_loops.push(outer_mapped.clone());
            let outer_str = outer_mapped
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(",");

            if vf.holes.is_empty() {
                face_step_ids.push(self.push("IFCINDEXEDPOLYGONALFACE", &format!("({outer_str})")));
            } else {
                let mut inner_strs = Vec::with_capacity(vf.holes.len());
                for h in vf.holes {
                    let h_mapped: Vec<usize> = h.into_iter().map(&mut map_idx).collect();
                    let h_str = h_mapped
                        .iter()
                        .map(usize::to_string)
                        .collect::<Vec<_>>()
                        .join(",");
                    topology_loops.push(h_mapped);
                    inner_strs.push(format!("({h_str})"));
                }
                face_step_ids.push(self.push(
                    "IFCINDEXEDPOLYGONALFACEWITHVOIDS",
                    &format!("({outer_str}),({})", inner_strs.join(",")),
                ));
            }
        }

        let coords_str = coords
            .iter()
            .map(|p| format!("({},{},{})", fmt_real(p.x), fmt_real(p.y), fmt_real(p.z)))
            .collect::<Vec<_>>()
            .join(",");
        let pt_list = self.push("IFCCARTESIANPOINTLIST3D", &format!("({coords_str})"));
        let topologically_closed = !dropped_any_face
            && is_shell_topologically_closed(face_step_ids.len(), &topology_loops);
        let closed_flag = if mesh.is_closed_solid && topologically_closed {
            ".T."
        } else {
            ".F."
        };
        let faces_str = face_step_ids
            .iter()
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>()
            .join(",");
        Some(self.push(
            "IFCPOLYGONALFACESET",
            &format!("#{pt_list},{closed_flag},({faces_str}),$"),
        ))
    }
}

/// Exports a [`Document`] and optional tessellated [`BodyMesh`] slice into a valid
/// ISO 10303-21 STEP `IFC4` (`ReferenceView_V1.2`) text document.
pub fn export_ifc4_step(doc: &Document, bodies: &[BodyMesh]) -> String {
    let project_seed = if doc.metadata.project_name.trim().is_empty() {
        "MrArchProject".to_string()
    } else {
        doc.metadata.project_name.clone()
    };
    let mut b = StepBuilder::new(project_seed.clone());

    // Index any caller-supplied BodyMesh by ElementId
    let mut body_by_id: BTreeMap<ElementId, &BodyMesh> = BTreeMap::new();
    for m in bodies {
        body_by_id.entry(m.element_id).or_insert(m);
    }

    // 1. OwnerHistory
    let person = b.push(
        "IFCPERSON",
        &format!("$,{},$,$,$,$,$,$", encode_step_string(&doc.metadata.author)),
    );
    let org = b.push(
        "IFCORGANIZATION",
        &format!("$,{},$,$,$", encode_step_string("Mist Architect")),
    );
    let person_org = b.push("IFCPERSONANDORGANIZATION", &format!("#{person},#{org},$"));
    let app = b.push(
        "IFCAPPLICATION",
        &format!(
            "#{org},{},{},{}",
            encode_step_string(env!("CARGO_PKG_VERSION")),
            encode_step_string("Mr.Arch"),
            encode_step_string("MrArch")
        ),
    );
    let owner_hist = b.push(
        "IFCOWNERHISTORY",
        &format!("#{person_org},#{app},$,.NOCHANGE.,$,$,$,1760000000"),
    );

    // 2. Units (`MILLI.METRE`, `SQUARE_METRE`, `CUBIC_METRE`, `RADIAN`)
    let u_len = b.push("IFCSIUNIT", "*,.LENGTHUNIT.,.MILLI.,.METRE.");
    let u_area = b.push("IFCSIUNIT", "*,.AREAUNIT.,$,.SQUARE_METRE.");
    let u_vol = b.push("IFCSIUNIT", "*,.VOLUMEUNIT.,$,.CUBIC_METRE.");
    let u_ang = b.push("IFCSIUNIT", "*,.PLANEANGLEUNIT.,$,.RADIAN.");
    let unit_assign = b.push(
        "IFCUNITASSIGNMENT",
        &format!("(#{u_len},#{u_area},#{u_vol},#{u_ang})"),
    );

    // 3. Geometric Representation Context ('Model' + 'Body' + 'Axis' subcontexts)
    let wcs = b.axis2_3d(Vec3d::ZERO, Vec3d::Z, Vec3d::X);
    let true_north = b.dir2(0.0, 1.0);
    let model_ctx = b.push(
        "IFCGEOMETRICREPRESENTATIONCONTEXT",
        &format!("$,'Model',3,1.0E-5,#{wcs},#{true_north}"),
    );
    let body_ctx = b.push(
        "IFCGEOMETRICREPRESENTATIONSUBCONTEXT",
        &format!("'Body','Model',*,*,*,*,#{model_ctx},$,.MODEL_VIEW.,$"),
    );
    let axis_ctx = b.push(
        "IFCGEOMETRICREPRESENTATIONSUBCONTEXT",
        &format!("'Axis','Model',*,*,*,*,#{model_ctx},$,.GRAPH_VIEW.,$"),
    );

    // 4. Spatial Hierarchy: IfcProject -> IfcSite -> IfcBuilding -> IfcBuildingStorey
    let proj_guid = b.scoped_guid("project", 0);
    let project_id = b.push(
        "IFCPROJECT",
        &format!(
            "{},#{owner_hist},{},$,$,$,$,(#{model_ctx}),#{unit_assign}",
            encode_step_string(&proj_guid),
            encode_step_string(&doc.metadata.project_name)
        ),
    );

    let site_lp = b.local_placement(None, Vec3d::ZERO, Vec3d::Z, Vec3d::X);
    let site_guid = b.scoped_guid("site", 1);
    let site_id = b.push(
        "IFCSITE",
        &format!(
            "{},#{owner_hist},'Default Site',$,$,#{site_lp},$,$,.ELEMENT.,$,$,0.,$,$",
            encode_step_string(&site_guid)
        ),
    );

    let bldg_lp = b.local_placement(Some(site_lp), Vec3d::ZERO, Vec3d::Z, Vec3d::X);
    let bldg_guid = b.scoped_guid("building", 1);
    let bldg_id = b.push(
        "IFCBUILDING",
        &format!(
            "{},#{owner_hist},{},$,$,#{bldg_lp},$,$,.ELEMENT.,0.,0.,$",
            encode_step_string(&bldg_guid),
            encode_step_string(&doc.metadata.project_name)
        ),
    );

    let rel_proj_site_guid = b.scoped_guid("relagg_proj", 1);
    b.push(
        "IFCRELAGGREGATES",
        &format!(
            "{},#{owner_hist},'ProjectToSite',$,#{project_id},(#{site_id})",
            encode_step_string(&rel_proj_site_guid)
        ),
    );
    let rel_site_bldg_guid = b.scoped_guid("relagg_site", 1);
    b.push(
        "IFCRELAGGREGATES",
        &format!(
            "{},#{owner_hist},'SiteToBuilding',$,#{site_id},(#{bldg_id})",
            encode_step_string(&rel_site_bldg_guid)
        ),
    );

    // Ensure at least 1 storey exists even if doc.stories was manually cleared
    let mut stories_sorted: Vec<Story> = if doc.stories.is_empty() {
        vec![Story {
            id: 1,
            name: "1F".into(),
            elevation_mm: 0.0,
            height_mm: 3300.0,
        }]
    } else {
        doc.stories.values().cloned().collect()
    };
    stories_sorted.sort_by(|a, b_st| {
        a.elevation_mm
            .total_cmp(&b_st.elevation_mm)
            .then_with(|| a.id.cmp(&b_st.id))
    });
    let default_story_id = stories_sorted[0].id;

    struct StoreyInfo {
        step_id: u64,
        lp_id: u64,
        elevation_mm: f64,
        height_mm: f64,
        contained_elements: Vec<u64>,
        aggregated_spaces: Vec<u64>,
    }

    let mut storey_map: BTreeMap<StoryId, StoreyInfo> = BTreeMap::new();
    let mut storey_step_ids = Vec::with_capacity(stories_sorted.len());

    for st in &stories_sorted {
        let st_lp = b.local_placement(
            Some(bldg_lp),
            Vec3d::new(0.0, 0.0, st.elevation_mm),
            Vec3d::Z,
            Vec3d::X,
        );
        let st_guid = deterministic_ifc_guid(&format!("{project_seed}:storey"), u64::from(st.id));
        let st_step = b.push(
            "IFCBUILDINGSTOREY",
            &format!(
                "{},#{owner_hist},{},$,$,#{st_lp},$,{},.ELEMENT.,{}",
                encode_step_string(&st_guid),
                encode_step_string(&st.name),
                encode_step_string(&st.name),
                fmt_real(st.elevation_mm)
            ),
        );
        // Attach Qto_BuildingStoreyBaseQuantities so `height_mm` round-trips losslessly
        let q_height = b.push(
            "IFCQUANTITYLENGTH",
            &format!("'GrossHeight',$,$,{},$", fmt_real(st.height_mm)),
        );
        let qto_guid = b.scoped_guid("qto_storey", u64::from(st.id));
        let qto_id = b.push(
            "IFCELEMENTQUANTITY",
            &format!(
                "{},#{owner_hist},'Qto_BuildingStoreyBaseQuantities',$,$,(#{q_height})",
                encode_step_string(&qto_guid)
            ),
        );
        let rel_qto_guid = b.scoped_guid("relqto_storey", u64::from(st.id));
        b.push(
            "IFCRELDEFINESBYPROPERTIES",
            &format!(
                "{},#{owner_hist},$,$,(#{st_step}),#{qto_id}",
                encode_step_string(&rel_qto_guid)
            ),
        );

        storey_step_ids.push(st_step);
        storey_map.insert(
            st.id,
            StoreyInfo {
                step_id: st_step,
                lp_id: st_lp,
                elevation_mm: st.elevation_mm,
                height_mm: st.height_mm,
                contained_elements: Vec::new(),
                aggregated_spaces: Vec::new(),
            },
        );
    }

    let storey_refs = storey_step_ids
        .iter()
        .map(|id| format!("#{id}"))
        .collect::<Vec<_>>()
        .join(",");
    let rel_bldg_storeys_guid = b.scoped_guid("relagg_bldg", 1);
    b.push(
        "IFCRELAGGREGATES",
        &format!(
            "{},#{owner_hist},'BuildingToStoreys',$,#{bldg_id},({storey_refs})",
            encode_step_string(&rel_bldg_storeys_guid)
        ),
    );

    struct WallExportRecord {
        step_id: u64,
        lp_id: u64,
        story_id: StoryId,
        thickness_mm: f64,
        y_center_mm: f64,
    }
    let mut exported_walls: BTreeMap<ElementId, WallExportRecord> = BTreeMap::new();
    let dir_z_up = b.dir3(0.0, 0.0, 1.0);
    let ext_origin_3d = b.axis2_3d(Vec3d::ZERO, Vec3d::Z, Vec3d::X);
    let origin_2d = b.axis2_2d(0.0, 0.0, 1.0, 0.0);

    // Pass 1: Export all non-Opening BIM elements first so host walls exist before openings
    for el in doc.elements.values() {
        match el {
            BimElement::Wall {
                id,
                name,
                story_id,
                layer,
                start,
                end,
                thickness_mm,
                height_mm,
                base_offset_mm,
                justification,
                exterior_side_left,
                material,
            } => {
                let sid = if storey_map.contains_key(story_id) {
                    *story_id
                } else {
                    default_story_id
                };
                let st_lp = storey_map[&sid].lp_id;
                let span = *end - *start;
                let len = span.length().max(1.0);
                let u = span / len;

                let wall_lp = b.local_placement(
                    Some(st_lp),
                    Vec3d::new(start.x, start.y, *base_offset_mm),
                    Vec3d::Z,
                    Vec3d::new(u.x, u.y, 0.0),
                );

                // 'Axis' Curve2D representation
                let p0 = b.pt2(0.0, 0.0);
                let p1 = b.pt2(len, 0.0);
                let axis_poly = b.push("IFCPOLYLINE", &format!("(#{p0},#{p1})"));
                let axis_rep = b.push(
                    "IFCSHAPEREPRESENTATION",
                    &format!("#{axis_ctx},'Axis','Curve2D',(#{axis_poly})"),
                );

                // 'Body' SweptSolid representation
                let y_center = match justification {
                    WallJustification::Center => 0.0,
                    WallJustification::Left => *thickness_mm * 0.5,
                    WallJustification::Right => -*thickness_mm * 0.5,
                };
                let prof_pos = b.axis2_2d(len * 0.5, y_center, 1.0, 0.0);
                let rect_prof = b.push(
                    "IFCRECTANGLEPROFILEDEF",
                    &format!(
                        ".AREA.,$,#{prof_pos},{},{}",
                        fmt_real(len),
                        fmt_real(*thickness_mm)
                    ),
                );
                let solid = b.push(
                    "IFCEXTRUDEDAREASOLID",
                    &format!(
                        "#{rect_prof},#{ext_origin_3d},#{dir_z_up},{}",
                        fmt_real(*height_mm)
                    ),
                );
                let body_rep = b.push(
                    "IFCSHAPEREPRESENTATION",
                    &format!("#{body_ctx},'Body','SweptSolid',(#{solid})"),
                );
                let prod_shape = b.push(
                    "IFCPRODUCTDEFINITIONSHAPE",
                    &format!("$,$,(#{axis_rep},#{body_rep})"),
                );

                let guid = b.element_guid(*id);
                let wall_step = b.push(
                    "IFCWALL",
                    &format!(
                        "{},#{owner_hist},{},$,$,#{wall_lp},#{prod_shape},{},.STANDARD.",
                        encode_step_string(&guid),
                        encode_step_string(name),
                        encode_step_string(&id.to_string())
                    ),
                );

                // Pset_WallCommon (`IsExternal`, `Reference`, `Layer`, `ExteriorSideLeft`)
                let is_ext = !name.to_ascii_lowercase().contains("interior")
                    && !name.contains("内墙")
                    && !name.contains("隔墙");
                let p_ext = b.prop_bool("IsExternal", is_ext);
                let p_side = b.prop_bool("ExteriorSideLeft", *exterior_side_left);
                let p_layer = b.prop_label("Layer", layer);
                b.attach_pset(
                    owner_hist,
                    "Pset_WallCommon",
                    &[p_ext, p_side, p_layer],
                    wall_step,
                    *id,
                );
                b.assign_material(wall_step, material);

                storey_map
                    .get_mut(&sid)
                    .unwrap()
                    .contained_elements
                    .push(wall_step);
                exported_walls.insert(
                    *id,
                    WallExportRecord {
                        step_id: wall_step,
                        lp_id: wall_lp,
                        story_id: sid,
                        thickness_mm: *thickness_mm,
                        y_center_mm: y_center,
                    },
                );
            }

            BimElement::Slab {
                id,
                name,
                story_id,
                layer,
                outer_loop,
                holes,
                thickness_mm,
                offset_mm,
                material,
            } => {
                let sid = if storey_map.contains_key(story_id) {
                    *story_id
                } else {
                    default_story_id
                };
                let st_lp = storey_map[&sid].lp_id;
                let slab_lp = b.local_placement(
                    Some(st_lp),
                    Vec3d::new(0.0, 0.0, *offset_mm - *thickness_mm),
                    Vec3d::Z,
                    Vec3d::X,
                );

                let outer_poly = b.closed_polyline_2d(outer_loop);
                let prof_id = if holes.is_empty() {
                    b.push(
                        "IFCARBITRARYCLOSEDPROFILEDEF",
                        &format!(".AREA.,$,#{outer_poly}"),
                    )
                } else {
                    let mut hole_ids = Vec::with_capacity(holes.len());
                    for h in holes {
                        if h.len() >= 3 {
                            hole_ids.push(b.closed_polyline_2d(h));
                        }
                    }
                    if hole_ids.is_empty() {
                        b.push(
                            "IFCARBITRARYCLOSEDPROFILEDEF",
                            &format!(".AREA.,$,#{outer_poly}"),
                        )
                    } else {
                        let inner_refs = hole_ids
                            .iter()
                            .map(|hid| format!("#{hid}"))
                            .collect::<Vec<_>>()
                            .join(",");
                        b.push(
                            "IFCARBITRARYPROFILEDEFWITHVOIDS",
                            &format!(".AREA.,$,#{outer_poly},({inner_refs})"),
                        )
                    }
                };

                let solid = b.push(
                    "IFCEXTRUDEDAREASOLID",
                    &format!(
                        "#{prof_id},#{ext_origin_3d},#{dir_z_up},{}",
                        fmt_real(*thickness_mm)
                    ),
                );
                let body_rep = b.push(
                    "IFCSHAPEREPRESENTATION",
                    &format!("#{body_ctx},'Body','SweptSolid',(#{solid})"),
                );
                let prod_shape = b.push("IFCPRODUCTDEFINITIONSHAPE", &format!("$,$,(#{body_rep})"));
                let guid = b.element_guid(*id);
                let slab_step = b.push(
                    "IFCSLAB",
                    &format!(
                        "{},#{owner_hist},{},$,$,#{slab_lp},#{prod_shape},{},.FLOOR.",
                        encode_step_string(&guid),
                        encode_step_string(name),
                        encode_step_string(&id.to_string())
                    ),
                );

                let p_layer = b.prop_label("Layer", layer);
                b.attach_pset(owner_hist, "Pset_SlabCommon", &[p_layer], slab_step, *id);
                b.assign_material(slab_step, material);
                storey_map
                    .get_mut(&sid)
                    .unwrap()
                    .contained_elements
                    .push(slab_step);
            }

            BimElement::Column {
                id,
                name,
                story_id,
                layer,
                center,
                width_mm,
                depth_mm,
                height_mm,
                circular,
                material,
            } => {
                let sid = if storey_map.contains_key(story_id) {
                    *story_id
                } else {
                    default_story_id
                };
                let st_lp = storey_map[&sid].lp_id;
                let col_lp = b.local_placement(
                    Some(st_lp),
                    Vec3d::new(center.x, center.y, 0.0),
                    Vec3d::Z,
                    Vec3d::X,
                );

                let prof_id = if *circular {
                    let radius = (*width_mm + *depth_mm) * 0.25;
                    b.push(
                        "IFCCIRCLEPROFILEDEF",
                        &format!(".AREA.,$,#{origin_2d},{}", fmt_real(radius)),
                    )
                } else {
                    b.push(
                        "IFCRECTANGLEPROFILEDEF",
                        &format!(
                            ".AREA.,$,#{origin_2d},{},{}",
                            fmt_real(*width_mm),
                            fmt_real(*depth_mm)
                        ),
                    )
                };

                let solid = b.push(
                    "IFCEXTRUDEDAREASOLID",
                    &format!(
                        "#{prof_id},#{ext_origin_3d},#{dir_z_up},{}",
                        fmt_real(*height_mm)
                    ),
                );
                let body_rep = b.push(
                    "IFCSHAPEREPRESENTATION",
                    &format!("#{body_ctx},'Body','SweptSolid',(#{solid})"),
                );
                let prod_shape = b.push("IFCPRODUCTDEFINITIONSHAPE", &format!("$,$,(#{body_rep})"));
                let guid = b.element_guid(*id);
                let col_step = b.push(
                    "IFCCOLUMN",
                    &format!(
                        "{},#{owner_hist},{},$,$,#{col_lp},#{prod_shape},{},.COLUMN.",
                        encode_step_string(&guid),
                        encode_step_string(name),
                        encode_step_string(&id.to_string())
                    ),
                );

                let p_layer = b.prop_label("Layer", layer);
                b.attach_pset(owner_hist, "Pset_ColumnCommon", &[p_layer], col_step, *id);
                b.assign_material(col_step, material);
                storey_map
                    .get_mut(&sid)
                    .unwrap()
                    .contained_elements
                    .push(col_step);
            }

            BimElement::Roof {
                id,
                name,
                story_id,
                layer,
                footprint,
                thickness_mm,
                base_elevation_mm,
                roof_kind,
                material,
            } => {
                let sid = if storey_map.contains_key(story_id) {
                    *story_id
                } else {
                    default_story_id
                };
                let st_lp = storey_map[&sid].lp_id;
                let st_elev = storey_map[&sid].elevation_mm;
                let roof_lp = b.local_placement(
                    Some(st_lp),
                    Vec3d::new(0.0, 0.0, *base_elevation_mm - st_elev),
                    Vec3d::Z,
                    Vec3d::X,
                );

                let (predef, pitch_deg, overhang_mm, ridge_along_x) = match roof_kind {
                    RoofKind::Flat => (".FLAT_ROOF.", 0.0, 0.0, true),
                    RoofKind::Gable {
                        pitch_deg,
                        ridge_along_x,
                        overhang_mm,
                    } => (".GABLE_ROOF.", *pitch_deg, *overhang_mm, *ridge_along_x),
                    RoofKind::Shed {
                        pitch_deg,
                        overhang_mm,
                    } => (".SHED_ROOF.", *pitch_deg, *overhang_mm, true),
                };

                // If a pitched tessellated mesh was supplied, emit `IfcPolygonalFaceSet`;
                // otherwise emit `IfcExtrudedAreaSolid` over the footprint.
                let body_rep = if !matches!(roof_kind, RoofKind::Flat) {
                    if let Some(m) = body_by_id.get(id) {
                        b.emit_polygonal_face_set(m, Vec3d::new(0.0, 0.0, *base_elevation_mm))
                            .map(|pfs| {
                                b.push(
                                    "IFCSHAPEREPRESENTATION",
                                    &format!("#{body_ctx},'Body','Tessellation',(#{pfs})"),
                                )
                            })
                    } else {
                        None
                    }
                } else {
                    None
                }
                .unwrap_or_else(|| {
                    let fp_poly = b.closed_polyline_2d(footprint);
                    let fp_prof = b.push(
                        "IFCARBITRARYCLOSEDPROFILEDEF",
                        &format!(".AREA.,$,#{fp_poly}"),
                    );
                    let solid = b.push(
                        "IFCEXTRUDEDAREASOLID",
                        &format!(
                            "#{fp_prof},#{ext_origin_3d},#{dir_z_up},{}",
                            fmt_real(*thickness_mm)
                        ),
                    );
                    b.push(
                        "IFCSHAPEREPRESENTATION",
                        &format!("#{body_ctx},'Body','SweptSolid',(#{solid})"),
                    )
                });

                let prod_shape = b.push("IFCPRODUCTDEFINITIONSHAPE", &format!("$,$,(#{body_rep})"));
                let guid = b.element_guid(*id);
                let roof_step = b.push(
                    "IFCROOF",
                    &format!(
                        "{},#{owner_hist},{},$,$,#{roof_lp},#{prod_shape},{},{predef}",
                        encode_step_string(&guid),
                        encode_step_string(name),
                        encode_step_string(&id.to_string())
                    ),
                );

                let footprint_json = serde_json::to_string(footprint).unwrap_or_default();
                let p_pitch = b.prop_real("Slope", "IFCPLANEANGLEMEASURE", pitch_deg.to_radians());
                let p_over = b.prop_real("OverhangMm", "IFCLENGTHMEASURE", overhang_mm);
                let p_thick = b.prop_real("ThicknessMm", "IFCLENGTHMEASURE", *thickness_mm);
                let p_ridge = b.prop_bool("RidgeAlongX", ridge_along_x);
                let p_layer = b.prop_label("Layer", layer);
                let p_fp = b.prop_label("FootprintJson", &footprint_json);
                b.attach_pset(
                    owner_hist,
                    "Pset_RoofCommon",
                    &[p_pitch, p_over, p_thick, p_ridge, p_layer, p_fp],
                    roof_step,
                    *id,
                );
                b.assign_material(roof_step, material);
                storey_map
                    .get_mut(&sid)
                    .unwrap()
                    .contained_elements
                    .push(roof_step);
            }

            BimElement::Stair {
                id,
                name,
                story_id,
                layer,
                start,
                end,
                width_mm,
                total_rise_mm,
                riser_count,
                slab_thickness_mm,
            } => {
                let sid = if storey_map.contains_key(story_id) {
                    *story_id
                } else {
                    default_story_id
                };
                let st_lp = storey_map[&sid].lp_id;
                let span = *end - *start;
                let run = span.length().max(100.0);
                let u = span / run;

                let stair_lp = b.local_placement(
                    Some(st_lp),
                    Vec3d::new(start.x, start.y, 0.0),
                    Vec3d::Z,
                    Vec3d::new(u.x, u.y, 0.0),
                );

                // Stepped XZ profile extruded laterally across stair width
                let n_risers = (*riser_count).max(1);
                let r_h = *total_rise_mm / f64::from(n_risers);
                let t_d = run / f64::from(n_risers);
                let mut profile = Vec::with_capacity(n_risers as usize * 2 + 4);
                for i in 0..n_risers {
                    let fi = f64::from(i);
                    profile.push(Vec2d::new(fi * t_d, fi * r_h));
                    profile.push(Vec2d::new(fi * t_d, (fi + 1.0) * r_h));
                }
                profile.push(Vec2d::new(run, *total_rise_mm));
                profile.push(Vec2d::new(run, *total_rise_mm - *slab_thickness_mm));
                profile.push(Vec2d::new(0.0, -*slab_thickness_mm));

                let step_poly = b.closed_polyline_2d(&profile);
                let step_prof = b.push(
                    "IFCARBITRARYCLOSEDPROFILEDEF",
                    &format!(".AREA.,$,#{step_poly}"),
                );
                // Profile plane: origin `(0, -width/2, 0)`, profile X = stair +X `(1,0,0)`,
                // profile Z (extrusion normal) = stair +Y `(0,1,0)`, so profile Y = `Z × X = (0,0,1)`?
                // Check right-handed cross product: `z_axis = (0, -1, 0)`, `x_axis = (1, 0, 0)` ->
                // `y_axis = z × x = (0, -1, 0) × (1, 0, 0) = (0, 0, 1)` (+Z world)!
                // Extruding along profile +Z `(0,0,1)` in profile space moves along `(0, -1, 0)` from `+width/2` to `-width/2`.
                let stair_ext_pos = b.axis2_3d(
                    Vec3d::new(0.0, *width_mm * 0.5, 0.0),
                    Vec3d::new(0.0, -1.0, 0.0),
                    Vec3d::X,
                );
                let solid = b.push(
                    "IFCEXTRUDEDAREASOLID",
                    &format!(
                        "#{step_prof},#{stair_ext_pos},#{dir_z_up},{}",
                        fmt_real(*width_mm)
                    ),
                );
                let body_rep = b.push(
                    "IFCSHAPEREPRESENTATION",
                    &format!("#{body_ctx},'Body','SweptSolid',(#{solid})"),
                );
                let prod_shape = b.push("IFCPRODUCTDEFINITIONSHAPE", &format!("$,$,(#{body_rep})"));
                let guid = b.element_guid(*id);
                let stair_step = b.push(
                    "IFCSTAIR",
                    &format!(
                        "{},#{owner_hist},{},$,$,#{stair_lp},#{prod_shape},{},.STRAIGHT_RUN_STAIR.",
                        encode_step_string(&guid),
                        encode_step_string(name),
                        encode_step_string(&id.to_string())
                    ),
                );

                let p_n = b.prop_int("NumberOfRiser", i64::from(n_risers));
                let p_rh = b.prop_real("RiserHeight", "IFCPOSITIVELENGTHMEASURE", r_h);
                let p_td = b.prop_real("TreadLength", "IFCPOSITIVELENGTHMEASURE", t_d);
                let p_run = b.prop_real("RunLength", "IFCPOSITIVELENGTHMEASURE", run);
                let p_w = b.prop_real("Width", "IFCPOSITIVELENGTHMEASURE", *width_mm);
                let p_rise = b.prop_real("TotalRise", "IFCPOSITIVELENGTHMEASURE", *total_rise_mm);
                let p_slab = b.prop_real(
                    "SlabThickness",
                    "IFCPOSITIVELENGTHMEASURE",
                    *slab_thickness_mm,
                );
                let p_layer = b.prop_label("Layer", layer);
                b.attach_pset(
                    owner_hist,
                    "Pset_StairCommon",
                    &[p_n, p_rh, p_td, p_run, p_w, p_rise, p_slab, p_layer],
                    stair_step,
                    *id,
                );
                storey_map
                    .get_mut(&sid)
                    .unwrap()
                    .contained_elements
                    .push(stair_step);
            }

            BimElement::Room {
                id,
                name,
                story_id,
                category,
                boundary,
            } => {
                let sid = if storey_map.contains_key(story_id) {
                    *story_id
                } else {
                    default_story_id
                };
                let st_lp = storey_map[&sid].lp_id;
                let st_elev = storey_map[&sid].elevation_mm;
                let st_height = storey_map[&sid].height_mm.max(2400.0);

                let space_lp = b.local_placement(Some(st_lp), Vec3d::ZERO, Vec3d::Z, Vec3d::X);
                let bnd_poly = b.closed_polyline_2d(boundary);
                let bnd_prof = b.push(
                    "IFCARBITRARYCLOSEDPROFILEDEF",
                    &format!(".AREA.,$,#{bnd_poly}"),
                );
                let solid = b.push(
                    "IFCEXTRUDEDAREASOLID",
                    &format!(
                        "#{bnd_prof},#{ext_origin_3d},#{dir_z_up},{}",
                        fmt_real(st_height)
                    ),
                );
                let body_rep = b.push(
                    "IFCSHAPEREPRESENTATION",
                    &format!("#{body_ctx},'Body','SweptSolid',(#{solid})"),
                );
                let prod_shape = b.push("IFCPRODUCTDEFINITIONSHAPE", &format!("$,$,(#{body_rep})"));
                let predef = if category.eq_ignore_ascii_case("exterior")
                    || category.eq_ignore_ascii_case("outdoor")
                {
                    ".EXTERNAL."
                } else {
                    ".INTERNAL."
                };
                let guid = b.element_guid(*id);
                let space_step = b.push(
                    "IFCSPACE",
                    &format!(
                        "{},#{owner_hist},{},$,{},#{space_lp},#{prod_shape},{},.ELEMENT.,{predef},{}",
                        encode_step_string(&guid),
                        encode_step_string(name),
                        encode_step_string(category),
                        encode_step_string(name),
                        fmt_real(st_elev)
                    ),
                );

                // Qto_SpaceBaseQuantities (Height in mm, Area in m^2, Volume in m^3, Perimeter in mm)
                let area_mm2 = polygon_area_2d(boundary);
                let area_m2 = area_mm2 * 1e-6;
                let vol_m3 = area_m2 * (st_height * 1e-3);
                let mut perim_mm = 0.0;
                for i in 0..boundary.len() {
                    perim_mm += boundary[i].distance(boundary[(i + 1) % boundary.len()]);
                }
                let q_h = b.push(
                    "IFCQUANTITYLENGTH",
                    &format!("'Height',$,$,{},$", fmt_real(st_height)),
                );
                let q_perim = b.push(
                    "IFCQUANTITYLENGTH",
                    &format!("'GrossPerimeter',$,$,{},$", fmt_real(perim_mm)),
                );
                let q_gfa = b.push(
                    "IFCQUANTITYAREA",
                    &format!("'GrossFloorArea',$,$,{},$", fmt_real(area_m2)),
                );
                let q_nfa = b.push(
                    "IFCQUANTITYAREA",
                    &format!("'NetFloorArea',$,$,{},$", fmt_real(area_m2)),
                );
                let q_vol = b.push(
                    "IFCQUANTITYVOLUME",
                    &format!("'GrossVolume',$,$,{},$", fmt_real(vol_m3)),
                );
                let qto_guid = b.scoped_guid("qto_space", *id);
                let qto_id = b.push(
                    "IFCELEMENTQUANTITY",
                    &format!(
                        "{},#{owner_hist},'Qto_SpaceBaseQuantities',$,$,(#{q_h},#{q_perim},#{q_gfa},#{q_nfa},#{q_vol})",
                        encode_step_string(&qto_guid)
                    ),
                );
                let rel_qto_guid = b.scoped_guid("relqto_space", *id);
                b.push(
                    "IFCRELDEFINESBYPROPERTIES",
                    &format!(
                        "{},#{owner_hist},$,$,(#{space_step}),#{qto_id}",
                        encode_step_string(&rel_qto_guid)
                    ),
                );

                storey_map
                    .get_mut(&sid)
                    .unwrap()
                    .aggregated_spaces
                    .push(space_step);
            }

            BimElement::DirectSolid {
                id,
                name,
                story_id,
                layer,
                mesh,
            } => {
                let sid = if storey_map.contains_key(story_id) {
                    *story_id
                } else {
                    default_story_id
                };
                let st_lp = storey_map[&sid].lp_id;
                let st_elev = storey_map[&sid].elevation_mm;
                let chosen_mesh = body_by_id.get(id).copied().unwrap_or(mesh);
                let Some(pfs) =
                    b.emit_polygonal_face_set(chosen_mesh, Vec3d::new(0.0, 0.0, st_elev))
                else {
                    continue;
                };

                let proxy_lp = b.local_placement(Some(st_lp), Vec3d::ZERO, Vec3d::Z, Vec3d::X);
                let body_rep = b.push(
                    "IFCSHAPEREPRESENTATION",
                    &format!("#{body_ctx},'Body','Tessellation',(#{pfs})"),
                );
                let prod_shape = b.push("IFCPRODUCTDEFINITIONSHAPE", &format!("$,$,(#{body_rep})"));
                let guid = b.element_guid(*id);
                let proxy_step = b.push(
                    "IFCBUILDINGELEMENTPROXY",
                    &format!(
                        "{},#{owner_hist},{},$,'DirectSolid',#{proxy_lp},#{prod_shape},{},.USERDEFINED.",
                        encode_step_string(&guid),
                        encode_step_string(name),
                        encode_step_string(&id.to_string())
                    ),
                );
                let p_layer = b.prop_label("Layer", layer);
                b.attach_pset(
                    owner_hist,
                    "Pset_BuildingElementProxyCommon",
                    &[p_layer],
                    proxy_step,
                    *id,
                );
                storey_map
                    .get_mut(&sid)
                    .unwrap()
                    .contained_elements
                    .push(proxy_step);
            }

            BimElement::NurbsSurface {
                id,
                name,
                story_id,
                layer,
                surface,
                material,
            } => {
                let sid = if storey_map.contains_key(story_id) {
                    *story_id
                } else {
                    default_story_id
                };
                let st_lp = storey_map[&sid].lp_id;
                let st_elev = storey_map[&sid].elevation_mm;

                let fallback_mesh;
                let chosen_mesh = if let Some(&m) = body_by_id.get(id) {
                    m
                } else if let Some(m) = tessellate_nurbs_surface(*id, name, surface) {
                    fallback_mesh = m;
                    &fallback_mesh
                } else {
                    continue;
                };

                let Some(pfs) =
                    b.emit_polygonal_face_set(chosen_mesh, Vec3d::new(0.0, 0.0, st_elev))
                else {
                    continue;
                };

                let proxy_lp = b.local_placement(Some(st_lp), Vec3d::ZERO, Vec3d::Z, Vec3d::X);
                let body_rep = b.push(
                    "IFCSHAPEREPRESENTATION",
                    &format!("#{body_ctx},'Body','Tessellation',(#{pfs})"),
                );
                let prod_shape = b.push("IFCPRODUCTDEFINITIONSHAPE", &format!("$,$,(#{body_rep})"));
                let guid = b.element_guid(*id);
                let proxy_step = b.push(
                    "IFCBUILDINGELEMENTPROXY",
                    &format!(
                        "{},#{owner_hist},{},$,'NurbsCanopy',#{proxy_lp},#{prod_shape},{},.USERDEFINED.",
                        encode_step_string(&guid),
                        encode_step_string(name),
                        encode_step_string(&id.to_string())
                    ),
                );

                let p_layer = b.prop_label("Layer", layer);
                b.attach_pset(
                    owner_hist,
                    "Pset_BuildingElementProxyCommon",
                    &[p_layer],
                    proxy_step,
                    *id,
                );
                b.assign_material(proxy_step, material);
                storey_map
                    .get_mut(&sid)
                    .unwrap()
                    .contained_elements
                    .push(proxy_step);
            }

            BimElement::Opening { .. } => {}
        }
    }

    // Pass 2: Hosted Openings (`IfcOpeningElement` + `IfcRelVoidsElement` + `IfcRelFillsElement`)
    for el in doc.elements.values() {
        let BimElement::Opening {
            id,
            name,
            host_wall_id,
            opening_kind,
            offset_along_mm,
            width_mm,
            height_mm,
            sill_height_mm,
            swing_positive,
        } = el
        else {
            continue;
        };

        let Some(host) = exported_walls.get(host_wall_id) else {
            continue;
        };

        // Placed directly on host wall at `(offset_along_mm, 0, sill_height_mm)`
        let open_lp = b.local_placement(
            Some(host.lp_id),
            Vec3d::new(*offset_along_mm, 0.0, *sill_height_mm),
            Vec3d::Z,
            Vec3d::X,
        );

        let void_prof_pos = b.axis2_2d(0.0, host.y_center_mm, 1.0, 0.0);
        let void_prof = b.push(
            "IFCRECTANGLEPROFILEDEF",
            &format!(
                ".AREA.,$,#{void_prof_pos},{},{}",
                fmt_real(*width_mm),
                fmt_real(host.thickness_mm + 20.0)
            ),
        );
        let void_solid = b.push(
            "IFCEXTRUDEDAREASOLID",
            &format!(
                "#{void_prof},#{ext_origin_3d},#{dir_z_up},{}",
                fmt_real(*height_mm)
            ),
        );
        let void_rep = b.push(
            "IFCSHAPEREPRESENTATION",
            &format!("#{body_ctx},'Body','SweptSolid',(#{void_solid})"),
        );
        let void_shape = b.push("IFCPRODUCTDEFINITIONSHAPE", &format!("$,$,(#{void_rep})"));

        let void_guid = match opening_kind {
            OpeningKind::Archway => b.element_guid(*id),
            _ => b.scoped_guid("void", *id),
        };
        let void_name = match opening_kind {
            OpeningKind::Archway => name.clone(),
            _ => format!("{name} Void"),
        };
        let opening_step = b.push(
            "IFCOPENINGELEMENT",
            &format!(
                "{},#{owner_hist},{},$,$,#{open_lp},#{void_shape},{},.OPENING.",
                encode_step_string(&void_guid),
                encode_step_string(&void_name),
                encode_step_string(&id.to_string())
            ),
        );

        let rel_void_guid = b.scoped_guid("relvoid", *id);
        b.push(
            "IFCRELVOIDSELEMENT",
            &format!(
                "{},#{owner_hist},$,$,#{},#{opening_step}",
                encode_step_string(&rel_void_guid),
                host.step_id
            ),
        );

        // `Archway` voids explicitly omit fill! `Window` and `Door` emit filler + `IfcRelFillsElement`.
        match opening_kind {
            OpeningKind::Archway => {}
            OpeningKind::Window | OpeningKind::Door => {
                let fill_lp = b.local_placement(Some(open_lp), Vec3d::ZERO, Vec3d::Z, Vec3d::X);
                let frame_thick = host.thickness_mm.clamp(40.0, 90.0);
                let fill_prof_pos = b.axis2_2d(0.0, host.y_center_mm, 1.0, 0.0);
                let fill_prof = b.push(
                    "IFCRECTANGLEPROFILEDEF",
                    &format!(
                        ".AREA.,$,#{fill_prof_pos},{},{}",
                        fmt_real(*width_mm),
                        fmt_real(frame_thick)
                    ),
                );
                let fill_solid = b.push(
                    "IFCEXTRUDEDAREASOLID",
                    &format!(
                        "#{fill_prof},#{ext_origin_3d},#{dir_z_up},{}",
                        fmt_real(*height_mm)
                    ),
                );
                let fill_rep = b.push(
                    "IFCSHAPEREPRESENTATION",
                    &format!("#{body_ctx},'Body','SweptSolid',(#{fill_solid})"),
                );
                let fill_shape = b.push("IFCPRODUCTDEFINITIONSHAPE", &format!("$,$,(#{fill_rep})"));

                let fill_guid = b.element_guid(*id);
                let fill_step = if *opening_kind == OpeningKind::Window {
                    b.push(
                        "IFCWINDOW",
                        &format!(
                            "{},#{owner_hist},{},$,$,#{fill_lp},#{fill_shape},{},{},{},.WINDOW.,.SINGLE_PANEL.,$",
                            encode_step_string(&fill_guid),
                            encode_step_string(name),
                            encode_step_string(&id.to_string()),
                            fmt_real(*height_mm),
                            fmt_real(*width_mm)
                        ),
                    )
                } else {
                    let op_type = if *swing_positive {
                        ".SINGLE_SWING_LEFT."
                    } else {
                        ".SINGLE_SWING_RIGHT."
                    };
                    b.push(
                        "IFCDOOR",
                        &format!(
                            "{},#{owner_hist},{},$,$,#{fill_lp},#{fill_shape},{},{},{},.DOOR.,{op_type},$",
                            encode_step_string(&fill_guid),
                            encode_step_string(name),
                            encode_step_string(&id.to_string()),
                            fmt_real(*height_mm),
                            fmt_real(*width_mm)
                        ),
                    )
                };

                let rel_fill_guid = b.scoped_guid("relfill", *id);
                b.push(
                    "IFCRELFILLSELEMENT",
                    &format!(
                        "{},#{owner_hist},$,$,#{opening_step},#{fill_step}",
                        encode_step_string(&rel_fill_guid)
                    ),
                );
                storey_map
                    .get_mut(&host.story_id)
                    .unwrap()
                    .contained_elements
                    .push(fill_step);
            }
        }
    }

    // Spatial containment (`IfcRelContainedInSpatialStructure`) & Space aggregation per storey
    for (&sid, info) in &storey_map {
        if !info.aggregated_spaces.is_empty() {
            let space_refs = info
                .aggregated_spaces
                .iter()
                .map(|id| format!("#{id}"))
                .collect::<Vec<_>>()
                .join(",");
            let rel_guid = b.scoped_guid("relagg_spaces", u64::from(sid));
            b.push(
                "IFCRELAGGREGATES",
                &format!(
                    "{},#{owner_hist},'StoreyToSpaces',$,#{},({space_refs})",
                    encode_step_string(&rel_guid),
                    info.step_id
                ),
            );
        }
        if !info.contained_elements.is_empty() {
            let elem_refs = info
                .contained_elements
                .iter()
                .map(|id| format!("#{id}"))
                .collect::<Vec<_>>()
                .join(",");
            let rel_guid = b.scoped_guid("relcontain", u64::from(sid));
            b.push(
                "IFCRELCONTAINEDINSPATIALSTRUCTURE",
                &format!(
                    "{},#{owner_hist},'StoreyElements',$,({elem_refs}),#{}",
                    encode_step_string(&rel_guid),
                    info.step_id
                ),
            );
        }
    }

    // Material associations (`IfcRelAssociatesMaterial`)
    let mat_entries: Vec<(u64, Vec<u64>)> =
        b.mat_targets.iter().map(|(&k, v)| (k, v.clone())).collect();
    for (mat_id, targets) in mat_entries {
        if targets.is_empty() {
            continue;
        }
        let target_refs = targets
            .iter()
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>()
            .join(",");
        let rel_guid = b.scoped_guid("relmat", mat_id);
        b.push(
            "IFCRELASSOCIATESMATERIAL",
            &format!(
                "{},#{owner_hist},$,$,({target_refs}),#{mat_id}",
                encode_step_string(&rel_guid)
            ),
        );
    }

    let mut out = String::with_capacity(b.lines.len() * 88 + 512);
    out.push_str("ISO-10303-21;\n");
    out.push_str("HEADER;\n");
    out.push_str("FILE_DESCRIPTION(('ViewDefinition [ReferenceView_V1.2]'),'2;1');\n");
    out.push_str(&format!(
        "FILE_NAME({},'2026-10-01T00:00:00',({}),({}),'Mr.Arch IFC Engine',{},'');\n",
        encode_step_string(&format!("{project_seed}.ifc")),
        encode_step_string(&doc.metadata.author),
        encode_step_string("Mist Architect"),
        encode_step_string(&format!("Mr.Arch {}", env!("CARGO_PKG_VERSION")))
    ));
    out.push_str("FILE_SCHEMA(('IFC4'));\n");
    out.push_str("ENDSEC;\n");
    out.push_str("DATA;\n");
    for line in &b.lines {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("ENDSEC;\n");
    out.push_str("END-ISO-10303-21;\n");
    out
}

fn create_unique_ifc_temp_file(path: &Path) -> std::io::Result<(PathBuf, fs::File)> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)?;
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export.ifc");
    let pid = std::process::id();
    for _ in 0..1024 {
        let nonce = IFC_TMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".{fname}.tmp-{pid}-{nonce}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => return Ok((tmp_path, file)),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "exhausted unique IFC temp filenames",
    ))
}

/// Atomically writes `export_ifc4_step(doc, bodies)` to `path` on disk using an
/// exclusively-created sibling temporary file without ever unlinking an existing destination.
pub fn export_ifc4_file(path: &Path, doc: &Document, bodies: &[BodyMesh]) -> Result<(), IfcError> {
    let step = export_ifc4_step(doc, bodies);
    let (tmp_path, mut file) = create_unique_ifc_temp_file(path)?;
    let write_res = (|| -> std::io::Result<()> {
        file.write_all(step.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}
