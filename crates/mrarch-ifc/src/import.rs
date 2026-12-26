//! Bidirectional `IFC4` and `IFC2X3` STEP graph resolver & BIM-Lite [`Document`] importer
//! compatible with Archicad 27/29 and Autodesk Revit exports.

use crate::nurbs_tess::{
    build_body_mesh_from_faces, polygon_newell_unnormalized, polygon_normal_3d,
};
use crate::step::{parse_step_file, IfcError, StepEntity, StepFile, StepValue};
use mrarch_core::units::signed_area_2d;
use mrarch_core::{
    polygon_area_2d, BBox3d, BimElement, Document, ElementCategory, ElementId, FacePolygon, Op,
    OpeningKind, RoofKind, Story, StoryId, Unit, Vec2d, Vec3d, WallJustification,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Detailed IFC import result bundling the reconstructed [`Document`], non-fatal interoperability
/// diagnostic warnings, and optional door/window fill leaf dimensions (`(width_mm, height_mm)`)
/// when distinct from the host wall's rough void opening.
#[derive(Debug, Clone)]
pub struct IfcImportReport {
    pub document: Document,
    pub warnings: Vec<String>,
    pub fill_dimensions_mm: BTreeMap<ElementId, (f64, f64)>,
}

/// General 3D affine placement transform in world `f64` millimeters (preserving scale and reflection).
#[derive(Debug, Clone, Copy)]
struct Transform3d {
    origin: Vec3d,
    x_axis: Vec3d,
    y_axis: Vec3d,
    z_axis: Vec3d,
}

impl Default for Transform3d {
    fn default() -> Self {
        Self {
            origin: Vec3d::ZERO,
            x_axis: Vec3d::X,
            y_axis: Vec3d::Y,
            z_axis: Vec3d::Z,
        }
    }
}

impl Transform3d {
    fn apply_point(&self, local: Vec3d) -> Vec3d {
        self.origin + self.apply_vec(local)
    }

    /// Applies the linear basis matrix without normalizing (preserving scaling and reflection).
    fn apply_vec(&self, local: Vec3d) -> Vec3d {
        self.x_axis * local.x + self.y_axis * local.y + self.z_axis * local.z
    }

    /// Signed 3×3 basis determinant (`< 0.0` indicates a mirror/reflection transform).
    fn determinant(&self) -> f64 {
        self.x_axis.dot(self.y_axis.cross(self.z_axis))
    }

    fn compose(&self, child: &Transform3d) -> Transform3d {
        let x = self.apply_vec(child.x_axis);
        let y = self.apply_vec(child.y_axis);
        let z = self.apply_vec(child.z_axis);
        Transform3d {
            origin: self.apply_point(child.origin),
            x_axis: if x.length_squared() <= 1e-18 {
                Vec3d::X
            } else {
                x
            },
            y_axis: if y.length_squared() <= 1e-18 {
                Vec3d::Y
            } else {
                y
            },
            z_axis: if z.length_squared() <= 1e-18 {
                Vec3d::Z
            } else {
                z
            },
        }
    }

    /// Exact inverse for orthonormal rigid `IfcAxis2Placement` frames (`MappingOrigin`).
    fn inverse_orthonormal(&self) -> Transform3d {
        let ux = self.x_axis.normalize_or_zero();
        let uy = self.y_axis.normalize_or_zero();
        let uz = self.z_axis.normalize_or_zero();
        if ux == Vec3d::ZERO || uy == Vec3d::ZERO || uz == Vec3d::ZERO {
            return Transform3d::default();
        }
        // Rows of R^T are ux, uy, uz; columns of R^T are (ux.x, uy.x, uz.x), etc.
        let inv_x = Vec3d::new(ux.x, uy.x, uz.x);
        let inv_y = Vec3d::new(ux.y, uy.y, uz.y);
        let inv_z = Vec3d::new(ux.z, uy.z, uz.z);
        let inv_origin = Vec3d::new(
            -self.origin.dot(ux),
            -self.origin.dot(uy),
            -self.origin.dot(uz),
        );
        Transform3d {
            origin: inv_origin,
            x_axis: inv_x,
            y_axis: inv_y,
            z_axis: inv_z,
        }
    }
}

#[derive(Debug, Clone)]
enum ExtractedProfile2d {
    Rectangle {
        center: Vec2d,
        x_axis: Vec2d,
        x_dim: f64,
        y_dim: f64,
    },
    Circle {
        center: Vec2d,
        radius: f64,
    },
    Arbitrary {
        outer: Vec<Vec2d>,
        holes: Vec<Vec<Vec2d>>,
    },
}

impl ExtractedProfile2d {
    fn outer_polygon_2d(&self) -> Vec<Vec2d> {
        match self {
            ExtractedProfile2d::Rectangle {
                center,
                x_axis,
                x_dim,
                y_dim,
            } => {
                let ux = *x_axis;
                let uy = Vec2d::new(-ux.y, ux.x);
                let hx = ux * (*x_dim * 0.5);
                let hy = uy * (*y_dim * 0.5);
                vec![
                    *center - hx - hy,
                    *center + hx - hy,
                    *center + hx + hy,
                    *center - hx + hy,
                ]
            }
            ExtractedProfile2d::Circle { center, radius } => (0..24)
                .map(|i| {
                    let ang = (i as f64 / 24.0) * std::f64::consts::TAU;
                    *center + Vec2d::new(ang.cos(), ang.sin()) * *radius
                })
                .collect(),
            ExtractedProfile2d::Arbitrary { outer, .. } => outer.clone(),
        }
    }
}

#[derive(Debug, Clone)]
struct ExtractedExtrusion {
    /// Local transform of `IfcExtrudedAreaSolid.Position` inside the product's frame.
    position: Transform3d,
    profile: ExtractedProfile2d,
    /// Unit extrusion vector inside `position`'s frame.
    direction: Vec3d,
    depth_mm: f64,
}

impl ExtractedExtrusion {
    /// Computes the world-space `BBox3d` of this extrusion when placed under `product_tf`.
    fn world_bbox(&self, product_tf: &Transform3d) -> Option<BBox3d> {
        let solid_tf = product_tf.compose(&self.position);
        let delta = self.direction * self.depth_mm;
        let mut world_pts = Vec::new();
        for p2 in self.profile.outer_polygon_2d() {
            let p_bot = Vec3d::new(p2.x, p2.y, 0.0);
            let p_top = p_bot + delta;
            world_pts.push(solid_tf.apply_point(p_bot));
            world_pts.push(solid_tf.apply_point(p_top));
        }
        BBox3d::from_points(&world_pts)
    }
}

fn clean_loop_2d(raw: Vec<Vec2d>) -> Vec<Vec2d> {
    let mut out: Vec<Vec2d> = Vec::with_capacity(raw.len());
    for p in raw {
        if !p.is_finite() {
            continue;
        }
        if out.last().is_none_or(|last| last.distance(p) > 1e-4) {
            out.push(p);
        }
    }
    while out.len() >= 2 && out.first().unwrap().distance(*out.last().unwrap()) <= 1e-4 {
        out.pop();
    }
    out
}

fn ensure_ccw_2d(mut loop_pts: Vec<Vec2d>) -> Vec<Vec2d> {
    if loop_pts.len() >= 3 && signed_area_2d(&loop_pts) < 0.0 {
        loop_pts.reverse();
    }
    loop_pts
}

fn loops_equivalent_2d(a_raw: &[Vec2d], b_raw: &[Vec2d], tol_mm: f64) -> bool {
    let a = clean_loop_2d(a_raw.to_vec());
    let b = clean_loop_2d(b_raw.to_vec());
    if a.len() < 3 || b.len() < 3 {
        return false;
    }
    let area_a = polygon_area_2d(&a);
    let area_b = polygon_area_2d(&b);
    let area_tol = (area_a.max(area_b) * 1e-3).max(tol_mm * tol_mm * 4.0);
    if (area_a - area_b).abs() > area_tol {
        return false;
    }
    if a.len() != b.len() {
        return false;
    }
    let n = a.len();
    let matches_seq = |seq: &[Vec2d]| -> bool {
        (0..n).any(|shift| (0..n).all(|i| a[i].distance(seq[(i + shift) % n]) <= tol_mm))
    };
    if matches_seq(&b) {
        return true;
    }
    let mut b_rev = b;
    b_rev.reverse();
    matches_seq(&b_rev)
}

struct Importer<'a> {
    step: &'a StepFile,
    /// Factor multiplying file length coordinates into canonical `mm`.
    scale_mm: f64,
    /// Factor multiplying file `IFCPLANEANGLEMEASURE` values into canonical degrees.
    angle_to_deg: f64,
    display_unit: Unit,
    /// `element_step_id -> pset_name -> prop_name -> StepValue`
    psets: BTreeMap<u64, BTreeMap<String, BTreeMap<String, StepValue>>>,
    /// `element_step_id -> qto_name -> quantity_name -> f64`
    qtos: BTreeMap<u64, BTreeMap<String, BTreeMap<String, f64>>>,
    /// `element_step_id -> material_name`
    materials: BTreeMap<u64, String>,
    /// `element_step_id -> storey_step_id`
    element_to_storey: BTreeMap<u64, u64>,
    /// `parent_step_id -> Vec<child_step_id>` (`IfcRelAggregates`)
    aggregates: BTreeMap<u64, Vec<u64>>,
    /// Child `IFCSLAB`s aggregated under an `IFCROOF` (skip as standalone floor slabs)
    roof_child_slabs: BTreeSet<u64>,
    /// Child `IFCSTAIRFLIGHT`s aggregated under an `IFCSTAIR`
    stair_child_flights: BTreeSet<u64>,
    /// `host_element_step_id -> Vec<opening_step_id>` (`IfcRelVoidsElement` for walls & slabs)
    element_voids: BTreeMap<u64, Vec<u64>>,
    /// `opening_step_id -> filler_step_id` (`IFCWINDOW` / `IFCDOOR`)
    opening_fills: BTreeMap<u64, u64>,
}

impl<'a> Importer<'a> {
    fn new(step: &'a StepFile) -> Self {
        let (scale_mm, display_unit) = detect_length_unit(step);
        let angle_to_deg = detect_plane_angle_to_deg(step);
        let mut imp = Self {
            step,
            scale_mm,
            angle_to_deg,
            display_unit,
            psets: BTreeMap::new(),
            qtos: BTreeMap::new(),
            materials: BTreeMap::new(),
            element_to_storey: BTreeMap::new(),
            aggregates: BTreeMap::new(),
            roof_child_slabs: BTreeSet::new(),
            stair_child_flights: BTreeSet::new(),
            element_voids: BTreeMap::new(),
            opening_fills: BTreeMap::new(),
        };
        imp.index_relationships();
        imp
    }

    fn index_relationships(&mut self) {
        for ent in self.step.entities.values() {
            match ent.name.as_str() {
                "IFCRELCONTAINEDINSPATIALSTRUCTURE" => {
                    let Some(related) = ent.attr(4).and_then(StepValue::as_list) else {
                        continue;
                    };
                    let Some(structure_id) = ent.attr(5).and_then(StepValue::as_ref_id) else {
                        continue;
                    };
                    for item in related {
                        if let Some(eid) = item.as_ref_id() {
                            self.element_to_storey.insert(eid, structure_id);
                        }
                    }
                }
                "IFCRELAGGREGATES" => {
                    let Some(parent_id) = ent.attr(4).and_then(StepValue::as_ref_id) else {
                        continue;
                    };
                    let Some(children) = ent.attr(5).and_then(StepValue::as_list) else {
                        continue;
                    };
                    let parent_name = self
                        .step
                        .get(parent_id)
                        .map(|e| e.name.as_str())
                        .unwrap_or("");
                    let list = self.aggregates.entry(parent_id).or_default();
                    for ch in children {
                        if let Some(cid) = ch.as_ref_id() {
                            list.push(cid);
                            if parent_name == "IFCBUILDINGSTOREY" {
                                self.element_to_storey.entry(cid).or_insert(parent_id);
                            } else if parent_name == "IFCROOF" {
                                self.roof_child_slabs.insert(cid);
                            } else if parent_name == "IFCSTAIR" {
                                self.stair_child_flights.insert(cid);
                            }
                        }
                    }
                }
                "IFCRELVOIDSELEMENT" => {
                    if let (Some(host_id), Some(open_id)) = (
                        ent.attr(4).and_then(StepValue::as_ref_id),
                        ent.attr(5).and_then(StepValue::as_ref_id),
                    ) {
                        let list = self.element_voids.entry(host_id).or_default();
                        if !list.contains(&open_id) {
                            list.push(open_id);
                        }
                    }
                }
                "IFCRELFILLSELEMENT" => {
                    if let (Some(open_id), Some(fill_id)) = (
                        ent.attr(4).and_then(StepValue::as_ref_id),
                        ent.attr(5).and_then(StepValue::as_ref_id),
                    ) {
                        self.opening_fills.insert(open_id, fill_id);
                    }
                }
                "IFCRELDEFINESBYPROPERTIES" => {
                    let Some(targets) = ent.attr(4).and_then(StepValue::as_list) else {
                        continue;
                    };
                    let Some(prop_def) = ent.attr(5).and_then(|v| self.step.resolve(v)) else {
                        continue;
                    };
                    match prop_def.name.as_str() {
                        "IFCPROPERTYSET" => {
                            let pset_name = prop_def
                                .attr(2)
                                .and_then(StepValue::as_str)
                                .unwrap_or("Pset")
                                .to_string();
                            let mut prop_map = BTreeMap::new();
                            if let Some(props) = prop_def.attr(4).and_then(StepValue::as_list) {
                                for p_ref in props {
                                    if let Some(p_ent) = self.step.resolve(p_ref) {
                                        if p_ent.name == "IFCPROPERTYSINGLEVALUE" {
                                            if let (Some(pname), Some(pval)) = (
                                                p_ent.attr(0).and_then(StepValue::as_str),
                                                p_ent.attr(2),
                                            ) {
                                                prop_map.insert(pname.to_string(), pval.clone());
                                            }
                                        }
                                    }
                                }
                            }
                            for t in targets {
                                if let Some(tid) = t.as_ref_id() {
                                    self.psets
                                        .entry(tid)
                                        .or_default()
                                        .insert(pset_name.clone(), prop_map.clone());
                                }
                            }
                        }
                        "IFCELEMENTQUANTITY" => {
                            let qto_name = prop_def
                                .attr(2)
                                .and_then(StepValue::as_str)
                                .unwrap_or("Qto")
                                .to_string();
                            let mut q_map = BTreeMap::new();
                            if let Some(quants) = prop_def.attr(5).and_then(StepValue::as_list) {
                                for q_ref in quants {
                                    if let Some(q_ent) = self.step.resolve(q_ref) {
                                        if let (Some(qname), Some(qval)) = (
                                            q_ent.attr(0).and_then(StepValue::as_str),
                                            q_ent.attr(3).and_then(StepValue::as_f64),
                                        ) {
                                            q_map.insert(qname.to_string(), qval);
                                        }
                                    }
                                }
                            }
                            for t in targets {
                                if let Some(tid) = t.as_ref_id() {
                                    self.qtos
                                        .entry(tid)
                                        .or_default()
                                        .insert(qto_name.clone(), q_map.clone());
                                }
                            }
                        }
                        _ => {}
                    }
                }
                "IFCRELASSOCIATESMATERIAL" => {
                    let Some(targets) = ent.attr(4).and_then(StepValue::as_list) else {
                        continue;
                    };
                    let Some(mat_ref) = ent.attr(5) else {
                        continue;
                    };
                    if let Some(mat_name) = self.resolve_material_name(mat_ref) {
                        for t in targets {
                            if let Some(tid) = t.as_ref_id() {
                                self.materials.insert(tid, mat_name.clone());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn resolve_material_name(&self, val: &StepValue) -> Option<String> {
        let ent = self.step.resolve(val)?;
        match ent.name.as_str() {
            "IFCMATERIAL" => ent
                .attr(0)
                .and_then(StepValue::as_str)
                .map(ToString::to_string),
            "IFCMATERIALLAYERSETUSAGE" => ent.attr(0).and_then(|v| self.resolve_material_name(v)),
            "IFCMATERIALLAYERSET" => ent
                .attr(1)
                .and_then(StepValue::as_str)
                .map(ToString::to_string)
                .or_else(|| {
                    ent.attr(0)
                        .and_then(StepValue::as_list)
                        .and_then(|l| l.first())
                        .and_then(|v| self.resolve_material_name(v))
                }),
            "IFCMATERIALLAYER" => ent.attr(0).and_then(|v| self.resolve_material_name(v)),
            "IFCMATERIALLIST" => ent
                .attr(0)
                .and_then(StepValue::as_list)
                .and_then(|l| l.first())
                .and_then(|v| self.resolve_material_name(v)),
            "IFCMATERIALCONSTITUENTSET" => ent
                .attr(0)
                .and_then(StepValue::as_str)
                .map(ToString::to_string)
                .or_else(|| {
                    ent.attr(2)
                        .and_then(StepValue::as_list)
                        .and_then(|l| l.first())
                        .and_then(|v| self.resolve_material_name(v))
                }),
            "IFCMATERIALCONSTITUENT" => ent.attr(1).and_then(|v| self.resolve_material_name(v)),
            _ => None,
        }
    }

    fn get_prop(&self, step_id: u64, prop_name: &str) -> Option<&StepValue> {
        let psets = self.psets.get(&step_id)?;
        for map in psets.values() {
            for (k, v) in map {
                if k.eq_ignore_ascii_case(prop_name) {
                    return Some(v);
                }
            }
        }
        None
    }

    fn get_qto(&self, step_id: u64, quant_name: &str) -> Option<f64> {
        let qtos = self.qtos.get(&step_id)?;
        for map in qtos.values() {
            for (k, &v) in map {
                if k.eq_ignore_ascii_case(quant_name) {
                    return Some(v);
                }
            }
        }
        None
    }

    fn point_3d_mm(&self, val: &StepValue) -> Option<Vec3d> {
        let ent = self.step.resolve(val)?;
        if ent.name != "IFCCARTESIANPOINT" {
            return None;
        }
        let coords = ent.attr(0)?.as_list()?;
        let x = coords.first()?.as_f64()? * self.scale_mm;
        let y = coords.get(1).and_then(StepValue::as_f64).unwrap_or(0.0) * self.scale_mm;
        let z = coords.get(2).and_then(StepValue::as_f64).unwrap_or(0.0) * self.scale_mm;
        let p = Vec3d::new(x, y, z);
        p.is_finite().then_some(p)
    }

    fn point_2d_mm(&self, val: &StepValue) -> Option<Vec2d> {
        let p = self.point_3d_mm(val)?;
        Some(Vec2d::new(p.x, p.y))
    }

    fn dir_3d(&self, val: &StepValue) -> Option<Vec3d> {
        let ent = self.step.resolve(val)?;
        if ent.name != "IFCDIRECTION" {
            return None;
        }
        let r = ent.attr(0)?.as_list()?;
        let x = r.first()?.as_f64()?;
        let y = r.get(1).and_then(StepValue::as_f64).unwrap_or(0.0);
        let z = r.get(2).and_then(StepValue::as_f64).unwrap_or(0.0);
        let v = Vec3d::new(x, y, z).normalize_or_zero();
        (v != Vec3d::ZERO).then_some(v)
    }

    fn dir_2d(&self, val: &StepValue) -> Option<Vec2d> {
        let d = self.dir_3d(val)?;
        let v = Vec2d::new(d.x, d.y).normalize_or_zero();
        (v != Vec2d::ZERO).then_some(v)
    }

    fn resolve_axis_placement(&self, val: &StepValue) -> Transform3d {
        let Some(ent) = self.step.resolve(val) else {
            return Transform3d::default();
        };
        match ent.name.as_str() {
            "IFCAXIS2PLACEMENT3D" => {
                let origin = ent
                    .attr(0)
                    .and_then(|v| self.point_3d_mm(v))
                    .unwrap_or(Vec3d::ZERO);
                let z_axis = ent.attr(1).and_then(|v| self.dir_3d(v)).unwrap_or(Vec3d::Z);
                let raw_ref = ent.attr(2).and_then(|v| self.dir_3d(v)).unwrap_or_else(|| {
                    if z_axis.cross(Vec3d::X).length_squared() > 1e-6 {
                        Vec3d::X
                    } else {
                        Vec3d::Y
                    }
                });
                let mut x_axis = (raw_ref - z_axis * raw_ref.dot(z_axis)).normalize_or_zero();
                if x_axis == Vec3d::ZERO {
                    x_axis = z_axis.any_orthonormal_vector();
                }
                let y_axis = z_axis.cross(x_axis).normalize_or_zero();
                Transform3d {
                    origin,
                    x_axis,
                    y_axis,
                    z_axis,
                }
            }
            "IFCAXIS2PLACEMENT2D" => {
                let p2 = ent
                    .attr(0)
                    .and_then(|v| self.point_2d_mm(v))
                    .unwrap_or(Vec2d::ZERO);
                let x2 = ent.attr(1).and_then(|v| self.dir_2d(v)).unwrap_or(Vec2d::X);
                let y2 = Vec2d::new(-x2.y, x2.x);
                Transform3d {
                    origin: Vec3d::new(p2.x, p2.y, 0.0),
                    x_axis: Vec3d::new(x2.x, x2.y, 0.0),
                    y_axis: Vec3d::new(y2.x, y2.y, 0.0),
                    z_axis: Vec3d::Z,
                }
            }
            _ => Transform3d::default(),
        }
    }

    /// Resolves `IfcCartesianTransformationOperator3D` and `IfcCartesianTransformationOperator3DnonUniform`
    /// while preserving both scale factors (`Scale`, `Scale2`, `Scale3`) and explicit mirror/reflection axes.
    fn resolve_cartesian_transform_op(&self, val: &StepValue) -> Transform3d {
        let Some(ent) = self.step.resolve(val) else {
            return Transform3d::default();
        };
        if !ent.name.starts_with("IFCCARTESIANTRANSFORMATIONOPERATOR3D") {
            return Transform3d::default();
        }
        let origin = ent
            .attr(2)
            .and_then(|v| self.point_3d_mm(v))
            .unwrap_or(Vec3d::ZERO);
        let scale_1 = ent
            .attr(3)
            .and_then(StepValue::as_f64)
            .filter(|&s| s.is_finite() && s > 0.0)
            .unwrap_or(1.0);
        let scale_2 = ent
            .attr(5)
            .and_then(StepValue::as_f64)
            .filter(|&s| s.is_finite() && s > 0.0)
            .unwrap_or(scale_1);
        let scale_3 = ent
            .attr(6)
            .and_then(StepValue::as_f64)
            .filter(|&s| s.is_finite() && s > 0.0)
            .unwrap_or(scale_1);

        let opt_x = ent.attr(0).and_then(|v| self.dir_3d(v));
        let opt_y = ent.attr(1).and_then(|v| self.dir_3d(v));
        let opt_z = ent.attr(4).and_then(|v| self.dir_3d(v));

        let z_clean = opt_z
            .or_else(|| {
                if let (Some(ax), Some(ay)) = (opt_x, opt_y) {
                    let cz = ax.cross(ay).normalize_or_zero();
                    (cz != Vec3d::ZERO).then_some(cz)
                } else {
                    None
                }
            })
            .unwrap_or(Vec3d::Z);

        let raw_x = opt_x.unwrap_or_else(|| {
            if z_clean.cross(Vec3d::X).length_squared() > 1e-6 {
                Vec3d::X
            } else {
                Vec3d::Y
            }
        });
        let mut x_clean = (raw_x - z_clean * raw_x.dot(z_clean)).normalize_or_zero();
        if x_clean == Vec3d::ZERO {
            x_clean = z_clean.any_orthonormal_vector();
        }

        let rh_y = z_clean.cross(x_clean).normalize_or_zero();
        let y_clean = if let Some(explicit_y) = opt_y {
            let proj_y = (explicit_y
                - z_clean * explicit_y.dot(z_clean)
                - x_clean * explicit_y.dot(x_clean))
            .normalize_or_zero();
            if proj_y != Vec3d::ZERO {
                proj_y
            } else {
                rh_y
            }
        } else {
            rh_y
        };

        Transform3d {
            origin,
            x_axis: x_clean * scale_1,
            y_axis: y_clean * scale_2,
            z_axis: z_clean * scale_3,
        }
    }

    fn resolve_local_placement(&self, val: Option<&StepValue>) -> Result<Transform3d, IfcError> {
        let Some(mut cur_id) = val.and_then(StepValue::as_ref_id) else {
            return Ok(Transform3d::default());
        };
        let mut chain = Vec::new();
        let mut visited = BTreeSet::new();

        loop {
            if !visited.insert(cur_id) || chain.len() > 64 {
                return Err(IfcError::CyclicPlacement(cur_id));
            }
            let Some(lp) = self.step.get(cur_id) else {
                break;
            };
            if lp.name != "IFCLOCALPLACEMENT" {
                break;
            }
            let rel = lp
                .attr(1)
                .map(|v| self.resolve_axis_placement(v))
                .unwrap_or_default();
            chain.push(rel);
            match lp.attr(0).and_then(StepValue::as_ref_id) {
                Some(parent_id) => cur_id = parent_id,
                None => break,
            }
        }

        let mut world = Transform3d::default();
        for local in chain.iter().rev() {
            world = world.compose(local);
        }
        Ok(world)
    }

    fn extract_curve_2d(&self, val: &StepValue) -> Vec<Vec2d> {
        let Some(ent) = self.step.resolve(val) else {
            return Vec::new();
        };
        let mut pts = match ent.name.as_str() {
            "IFCPOLYLINE" => ent
                .attr(0)
                .and_then(StepValue::as_list)
                .and_then(|list| {
                    list.iter()
                        .map(|p| self.point_2d_mm(p))
                        .collect::<Option<Vec<Vec2d>>>()
                })
                .unwrap_or_default(),
            "IFCINDEXEDPOLYCURVE" => {
                let Some(pt_list_ent) = ent.attr(0).and_then(|v| self.step.resolve(v)) else {
                    return Vec::new();
                };
                let Some(rows) = pt_list_ent.attr(0).and_then(StepValue::as_list) else {
                    return Vec::new();
                };
                let Some(coords) = rows
                    .iter()
                    .map(|row| {
                        let c = row.as_list()?;
                        let p = Vec2d::new(
                            c.first()?.as_f64()? * self.scale_mm,
                            c.get(1)?.as_f64()? * self.scale_mm,
                        );
                        p.is_finite().then_some(p)
                    })
                    .collect::<Option<Vec<Vec2d>>>()
                else {
                    return Vec::new();
                };

                if let Some(segs) = ent.attr(1).and_then(StepValue::as_list) {
                    let mut out = Vec::new();
                    for seg in segs {
                        let Some(indices) = seg.as_list() else {
                            return Vec::new();
                        };
                        for idx_val in indices {
                            let Some(idx1) = idx_val.as_strict_i64() else {
                                return Vec::new();
                            };
                            if idx1 < 1 {
                                return Vec::new();
                            }
                            let Some(&p) = coords.get((idx1 - 1) as usize) else {
                                return Vec::new();
                            };
                            if out
                                .last()
                                .is_none_or(|last: &Vec2d| last.distance(p) > 1e-6)
                            {
                                out.push(p);
                            }
                        }
                    }
                    out
                } else {
                    coords
                }
            }
            "IFCCOMPOSITECURVE" => {
                let mut out: Vec<Vec2d> = Vec::new();
                if let Some(segs) = ent.attr(0).and_then(StepValue::as_list) {
                    for s_ref in segs {
                        if let Some(seg_ent) = self.step.resolve(s_ref) {
                            if let Some(parent_curve) = seg_ent.attr(2) {
                                for p in self.extract_curve_2d(parent_curve) {
                                    if out.last().is_none_or(|last| last.distance(p) > 1e-6) {
                                        out.push(p);
                                    }
                                }
                            }
                        }
                    }
                }
                out
            }
            "IFCTRIMMEDCURVE" => {
                if let Some(basis) = ent.attr(0) {
                    self.extract_curve_2d(basis)
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        };

        if pts.len() >= 2 && pts.first().unwrap().distance(*pts.last().unwrap()) < 1e-5 {
            pts.pop();
        }
        pts
    }

    fn extract_profile_2d(&self, val: &StepValue) -> Option<ExtractedProfile2d> {
        let ent = self.step.resolve(val)?;
        match ent.name.as_str() {
            "IFCRECTANGLEPROFILEDEF" => {
                let pos_tf = ent
                    .attr(2)
                    .map(|v| self.resolve_axis_placement(v))
                    .unwrap_or_default();
                let x_dim = ent.attr(3)?.as_f64()? * self.scale_mm;
                let y_dim = ent.attr(4)?.as_f64()? * self.scale_mm;
                let mut x_axis = Vec2d::new(pos_tf.x_axis.x, pos_tf.x_axis.y).normalize_or_zero();
                if x_axis == Vec2d::ZERO {
                    x_axis = Vec2d::X;
                }
                Some(ExtractedProfile2d::Rectangle {
                    center: Vec2d::new(pos_tf.origin.x, pos_tf.origin.y),
                    x_axis,
                    x_dim,
                    y_dim,
                })
            }
            "IFCCIRCLEPROFILEDEF" => {
                let pos_tf = ent
                    .attr(2)
                    .map(|v| self.resolve_axis_placement(v))
                    .unwrap_or_default();
                let radius = ent.attr(3)?.as_f64()? * self.scale_mm;
                Some(ExtractedProfile2d::Circle {
                    center: Vec2d::new(pos_tf.origin.x, pos_tf.origin.y),
                    radius,
                })
            }
            "IFCARBITRARYCLOSEDPROFILEDEF" => {
                let outer = self.extract_curve_2d(ent.attr(2)?);
                (outer.len() >= 3).then_some(ExtractedProfile2d::Arbitrary {
                    outer,
                    holes: Vec::new(),
                })
            }
            "IFCARBITRARYPROFILEDEFWITHVOIDS" => {
                let outer = self.extract_curve_2d(ent.attr(2)?);
                if outer.len() < 3 {
                    return None;
                }
                let mut holes = Vec::new();
                if let Some(inners) = ent.attr(3).and_then(StepValue::as_list) {
                    for h_ref in inners {
                        let h = self.extract_curve_2d(h_ref);
                        if h.len() >= 3 {
                            holes.push(h);
                        }
                    }
                }
                Some(ExtractedProfile2d::Arbitrary { outer, holes })
            }
            _ => None,
        }
    }

    fn collect_shape_items(
        &self,
        prod_shape_val: Option<&StepValue>,
        rep_filter: Option<&str>,
    ) -> Vec<(Transform3d, &'a StepEntity)> {
        let Some(ps) = prod_shape_val.and_then(|v| self.step.resolve(v)) else {
            return Vec::new();
        };
        let Some(reps) = ps.attr(2).and_then(StepValue::as_list) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for r_val in reps {
            let Some(rep) = self.step.resolve(r_val) else {
                continue;
            };
            if rep.name != "IFCSHAPEREPRESENTATION" {
                continue;
            }
            let rep_id = rep.attr(1).and_then(StepValue::as_str).unwrap_or("");
            if let Some(wanted) = rep_filter {
                if !rep_id.is_empty() && !rep_id.eq_ignore_ascii_case(wanted) {
                    continue;
                }
            }
            self.collect_items_from_rep(rep, Transform3d::default(), &mut out, 0);
        }
        out
    }

    fn collect_items_from_rep(
        &self,
        rep: &'a StepEntity,
        acc_tf: Transform3d,
        out: &mut Vec<(Transform3d, &'a StepEntity)>,
        depth: usize,
    ) {
        if depth > 8 {
            return;
        }
        let Some(items) = rep.attr(3).and_then(StepValue::as_list) else {
            return;
        };
        for item_val in items {
            let Some(item) = self.step.resolve(item_val) else {
                continue;
            };
            match item.name.as_str() {
                "IFCMAPPEDITEM" => {
                    let Some(map_src) = item.attr(0).and_then(|v| self.step.resolve(v)) else {
                        continue;
                    };
                    if map_src.name != "IFCREPRESENTATIONMAP" {
                        continue;
                    }
                    let inv_origin_tf = map_src
                        .attr(0)
                        .map(|v| self.resolve_axis_placement(v).inverse_orthonormal())
                        .unwrap_or_default();
                    let target_tf = item
                        .attr(1)
                        .map(|v| self.resolve_cartesian_transform_op(v))
                        .unwrap_or_default();
                    let combined = acc_tf.compose(&target_tf).compose(&inv_origin_tf);
                    if let Some(mapped_rep) = map_src.attr(1).and_then(|v| self.step.resolve(v)) {
                        self.collect_items_from_rep(mapped_rep, combined, out, depth + 1);
                    }
                }
                "IFCBOOLEANCLIPPINGRESULT" | "IFCBOOLEANRESULT" => {
                    // Unwrap first operand so Revit/Archicad clipped walls/columns still yield base extrusion
                    if let Some(first_op) = item.attr(1).and_then(|v| self.step.resolve(v)) {
                        out.push((acc_tf, first_op));
                    }
                }
                _ => out.push((acc_tf, item)),
            }
        }
    }

    fn extract_first_extrusion(
        &self,
        prod_shape: Option<&StepValue>,
    ) -> Option<ExtractedExtrusion> {
        let mut items = self.collect_shape_items(prod_shape, Some("Body"));
        if items.is_empty() {
            items = self.collect_shape_items(prod_shape, None);
        }
        for (map_tf, item) in items {
            if item.name == "IFCEXTRUDEDAREASOLID" {
                let profile = self.extract_profile_2d(item.attr(0)?)?;
                let pos_tf = item
                    .attr(1)
                    .filter(|v| !v.is_null())
                    .map(|v| self.resolve_axis_placement(v))
                    .unwrap_or_default();
                let direction = item
                    .attr(2)
                    .and_then(|v| self.dir_3d(v))
                    .unwrap_or(Vec3d::Z);
                let depth_mm = item.attr(3)?.as_f64()? * self.scale_mm;
                return Some(ExtractedExtrusion {
                    position: map_tf.compose(&pos_tf),
                    profile,
                    direction,
                    depth_mm,
                });
            }
        }
        None
    }

    fn extract_axis_line_2d(&self, prod_shape: Option<&StepValue>) -> Option<(Vec2d, Vec2d)> {
        for (map_tf, item) in self.collect_shape_items(prod_shape, Some("Axis")) {
            let pts = self.extract_curve_2d(&StepValue::EntityRef(item.id));
            if pts.len() >= 2 {
                let p0 = map_tf.apply_point(Vec3d::new(pts[0].x, pts[0].y, 0.0));
                let p1_raw = *pts.last().unwrap();
                let p1 = map_tf.apply_point(Vec3d::new(p1_raw.x, p1_raw.y, 0.0));
                if (p1 - p0).truncate().length() > 1.0 {
                    return Some((p0.truncate(), p1.truncate()));
                }
            }
        }
        None
    }

    /// Extracts world-space `FacePolygon`s from `IFCPOLYGONALFACESET`, `IFCFACETEDBREP`,
    /// `IFCSHELLBASEDSURFACEMODEL`, or `IFCFACEBASEDSURFACEMODEL`, validating strict 1-based
    /// integer indexing without compacting tables and correcting winding on negative determinants.
    fn extract_mesh_faces(
        &self,
        prod_shape: Option<&StepValue>,
        product_tf: &Transform3d,
        category: ElementCategory,
        warnings: &mut Vec<String>,
    ) -> (Vec<FacePolygon>, bool) {
        let mut items = self.collect_shape_items(prod_shape, Some("Body"));
        if items.is_empty() {
            items = self.collect_shape_items(prod_shape, None);
        }
        let mut faces = Vec::new();
        let mut is_closed = true;

        let validate_world_loop = |mut pts: Vec<Vec3d>| -> Option<(Vec<Vec3d>, Vec3d)> {
            let mut deduped: Vec<Vec3d> = Vec::with_capacity(pts.len());
            for p in pts.drain(..) {
                if !p.is_finite() {
                    return None;
                }
                if deduped.last().is_none_or(|last| last.distance(p) > 1e-4) {
                    deduped.push(p);
                }
            }
            while deduped.len() >= 2
                && deduped.first().unwrap().distance(*deduped.last().unwrap()) <= 1e-4
            {
                deduped.pop();
            }
            if deduped.len() < 3 {
                return None;
            }
            let area_vec = polygon_newell_unnormalized(&deduped);
            let double_area = area_vec.length();
            if !double_area.is_finite() || double_area <= 2e-6 {
                return None;
            }
            let unit_n = area_vec / double_area;
            Some((deduped, unit_n))
        };

        for (map_tf, item) in items {
            let tf = product_tf.compose(&map_tf);
            let reflected = tf.determinant() < 0.0;
            match item.name.as_str() {
                "IFCPOLYGONALFACESET" => {
                    if let Some(c) = item.attr(1).and_then(StepValue::as_bool) {
                        is_closed = is_closed && c;
                    }
                    let Some(pt_list) = item.attr(0).and_then(|v| self.step.resolve(v)) else {
                        warnings.push(format!(
                            "IfcPolygonalFaceSet #{}: missing IfcCartesianPointList3D",
                            item.id
                        ));
                        is_closed = false;
                        continue;
                    };
                    let Some(rows) = pt_list.attr(0).and_then(StepValue::as_list) else {
                        warnings.push(format!(
                            "IfcPolygonalFaceSet #{}: malformed CoordList",
                            item.id
                        ));
                        is_closed = false;
                        continue;
                    };
                    // Strict non-compacting coordinate extraction
                    let Some(coords) = rows
                        .iter()
                        .map(|r| {
                            let l = r.as_list()?;
                            let local = Vec3d::new(
                                l.first()?.as_f64()? * self.scale_mm,
                                l.get(1)?.as_f64()? * self.scale_mm,
                                l.get(2).and_then(StepValue::as_f64).unwrap_or(0.0) * self.scale_mm,
                            );
                            let wp = tf.apply_point(local);
                            wp.is_finite().then_some(wp)
                        })
                        .collect::<Option<Vec<Vec3d>>>()
                    else {
                        warnings.push(format!(
                            "IfcPolygonalFaceSet #{}: invalid coordinate entry in CoordList",
                            item.id
                        ));
                        is_closed = false;
                        continue;
                    };

                    // Strict non-compacting PnIndex validation (`1..=coords.len()`)
                    let pn_index: Option<Vec<usize>> = match item.attr(3) {
                        None | Some(StepValue::Null) => None,
                        Some(pn_val) => {
                            let Some(list) = pn_val.as_list() else {
                                warnings.push(format!(
                                    "IfcPolygonalFaceSet #{}: malformed PnIndex list",
                                    item.id
                                ));
                                is_closed = false;
                                continue;
                            };
                            let Some(parsed_pn) = list
                                .iter()
                                .map(|v| {
                                    let idx1 = v.as_strict_i64()?;
                                    if idx1 < 1 || (idx1 as usize) > coords.len() {
                                        return None;
                                    }
                                    Some(idx1 as usize)
                                })
                                .collect::<Option<Vec<usize>>>()
                            else {
                                warnings.push(format!(
                                    "IfcPolygonalFaceSet #{}: out-of-range or non-integer entry in PnIndex",
                                    item.id
                                ));
                                is_closed = false;
                                continue;
                            };
                            Some(parsed_pn)
                        }
                    };

                    let lookup_coord = |val: &StepValue| -> Option<Vec3d> {
                        let raw_1based = val.as_strict_i64()?;
                        if raw_1based < 1 {
                            return None;
                        }
                        let idx1 = if let Some(pn) = &pn_index {
                            *pn.get((raw_1based - 1) as usize)?
                        } else {
                            raw_1based as usize
                        };
                        coords.get(idx1 - 1).copied()
                    };

                    if let Some(face_refs) = item.attr(2).and_then(StepValue::as_list) {
                        for f_ref in face_refs {
                            let Some(f_ent) = self.step.resolve(f_ref) else {
                                warnings.push(format!(
                                    "IfcPolygonalFaceSet #{}: unresolved face reference",
                                    item.id
                                ));
                                is_closed = false;
                                continue;
                            };
                            if f_ent.name == "IFCINDEXEDPOLYGONALFACE"
                                || f_ent.name == "IFCINDEXEDPOLYGONALFACEWITHVOIDS"
                            {
                                let Some(outer_list) = f_ent.attr(0).and_then(StepValue::as_list)
                                else {
                                    warnings.push(format!(
                                        "Face #{}: missing CoordIndex list",
                                        f_ent.id
                                    ));
                                    is_closed = false;
                                    continue;
                                };
                                if outer_list.len() < 3 {
                                    warnings.push(format!(
                                        "Face #{}: fewer than 3 indices in CoordIndex",
                                        f_ent.id
                                    ));
                                    is_closed = false;
                                    continue;
                                }
                                let Some(mut raw_outer) = outer_list
                                    .iter()
                                    .map(lookup_coord)
                                    .collect::<Option<Vec<Vec3d>>>()
                                else {
                                    warnings.push(format!(
                                        "Face #{}: out-of-range or non-integer index in CoordIndex",
                                        f_ent.id
                                    ));
                                    is_closed = false;
                                    continue;
                                };
                                if reflected {
                                    raw_outer.reverse();
                                }
                                let Some((outer, normal)) = validate_world_loop(raw_outer) else {
                                    warnings.push(format!(
                                        "Face #{}: degenerate or collinear outer loop rejected",
                                        f_ent.id
                                    ));
                                    is_closed = false;
                                    continue;
                                };

                                let mut holes = Vec::new();
                                let mut hole_failed = false;
                                if f_ent.name == "IFCINDEXEDPOLYGONALFACEWITHVOIDS" {
                                    let Some(voids) = f_ent.attr(1).and_then(StepValue::as_list)
                                    else {
                                        warnings.push(format!(
                                            "Face #{}: missing InnerCoordIndices",
                                            f_ent.id
                                        ));
                                        is_closed = false;
                                        continue;
                                    };
                                    for void_loop in voids {
                                        let Some(vl) = void_loop.as_list() else {
                                            hole_failed = true;
                                            break;
                                        };
                                        if vl.len() < 3 {
                                            hole_failed = true;
                                            break;
                                        }
                                        let Some(mut raw_h) = vl
                                            .iter()
                                            .map(lookup_coord)
                                            .collect::<Option<Vec<Vec3d>>>()
                                        else {
                                            hole_failed = true;
                                            break;
                                        };
                                        if reflected {
                                            raw_h.reverse();
                                        }
                                        let Some((mut h, hn)) = validate_world_loop(raw_h) else {
                                            hole_failed = true;
                                            break;
                                        };
                                        if hn.dot(normal) > 0.0 {
                                            h.reverse();
                                        }
                                        holes.push(h);
                                    }
                                }
                                if hole_failed {
                                    warnings.push(format!(
                                        "Face #{}: invalid or degenerate inner void loop rejected",
                                        f_ent.id
                                    ));
                                    is_closed = false;
                                    continue;
                                }

                                faces.push(FacePolygon {
                                    id: faces.len(),
                                    outer_loop: outer,
                                    holes,
                                    normal,
                                    category,
                                    internal_contact: false,
                                });
                            }
                        }
                    }
                }
                "IFCFACETEDBREP" | "IFCFACETEDBREPWITHVOIDS" => {
                    if let Some(shell) = item.attr(0).and_then(|v| self.step.resolve(v)) {
                        self.collect_shell_faces(
                            shell,
                            &tf,
                            reflected,
                            category,
                            &mut faces,
                            &mut is_closed,
                            warnings,
                        );
                    }
                }
                "IFCSHELLBASEDSURFACEMODEL" | "IFCFACEBASEDSURFACEMODEL" => {
                    is_closed = false;
                    if let Some(shells) = item.attr(0).and_then(StepValue::as_list) {
                        for sh in shells {
                            if let Some(shell_ent) = self.step.resolve(sh) {
                                self.collect_shell_faces(
                                    shell_ent,
                                    &tf,
                                    reflected,
                                    category,
                                    &mut faces,
                                    &mut is_closed,
                                    warnings,
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        (faces, is_closed)
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_shell_faces(
        &self,
        shell: &StepEntity,
        tf: &Transform3d,
        reflected: bool,
        category: ElementCategory,
        faces: &mut Vec<FacePolygon>,
        is_closed: &mut bool,
        warnings: &mut Vec<String>,
    ) {
        let Some(face_refs) = shell.attr(0).and_then(StepValue::as_list) else {
            return;
        };
        for f_ref in face_refs {
            let Some(face_ent) = self.step.resolve(f_ref) else {
                *is_closed = false;
                continue;
            };
            let Some(bounds) = face_ent.attr(0).and_then(StepValue::as_list) else {
                *is_closed = false;
                continue;
            };
            let mut outer: Option<Vec<Vec3d>> = None;
            let mut holes = Vec::new();
            let mut bound_failed = false;

            for b_ref in bounds {
                let Some(b_ent) = self.step.resolve(b_ref) else {
                    bound_failed = true;
                    break;
                };
                let Some(loop_ent) = b_ent.attr(0).and_then(|v| self.step.resolve(v)) else {
                    bound_failed = true;
                    break;
                };
                if loop_ent.name != "IFCPOLYLOOP" {
                    continue;
                }
                let orient_forward = b_ent.attr(1).and_then(StepValue::as_bool).unwrap_or(true);
                let Some(pt_refs) = loop_ent.attr(0).and_then(StepValue::as_list) else {
                    bound_failed = true;
                    break;
                };
                let Some(mut pts) = pt_refs
                    .iter()
                    .map(|p| Some(tf.apply_point(self.point_3d_mm(p)?)))
                    .collect::<Option<Vec<Vec3d>>>()
                else {
                    bound_failed = true;
                    break;
                };
                if !orient_forward {
                    pts.reverse();
                }
                if reflected {
                    pts.reverse();
                }
                if pts.len() < 3 {
                    bound_failed = true;
                    break;
                }
                if b_ent.name == "IFCFACEOUTERBOUND" || outer.is_none() {
                    if let Some(prev) = outer.replace(pts) {
                        holes.push(prev);
                    }
                } else {
                    holes.push(pts);
                }
            }

            if bound_failed {
                warnings.push(format!(
                    "IfcFace #{}: invalid or degenerate boundary skipped",
                    face_ent.id
                ));
                *is_closed = false;
                continue;
            }

            if let Some(outer_loop) = outer {
                let area_vec = polygon_newell_unnormalized(&outer_loop);
                if area_vec.length() > 2e-6 {
                    let normal = area_vec.normalize();
                    for h in &mut holes {
                        if polygon_normal_3d(h).dot(normal) > 0.0 {
                            h.reverse();
                        }
                    }
                    faces.push(FacePolygon {
                        id: faces.len(),
                        outer_loop,
                        holes,
                        normal,
                        category,
                        internal_contact: false,
                    });
                } else {
                    warnings.push(format!(
                        "IfcFace #{}: zero-area outer loop skipped",
                        face_ent.id
                    ));
                    *is_closed = false;
                }
            }
        }
    }
}

/// Auto-detects length unit scale factor to millimeters (`MILLI.METRE` -> `1.0`,
/// `CENTI.METRE` -> `10.0`, `METRE` -> `1000.0`, `FOOT` -> `304.8`, `INCH` -> `25.4`).
fn detect_length_unit(step: &StepFile) -> (f64, Unit) {
    let eval_si_unit = |ent: &StepEntity| -> Option<(f64, Unit)> {
        if ent.name != "IFCSIUNIT" {
            return None;
        }
        if ent.attr(1).and_then(StepValue::as_enum) != Some("LENGTHUNIT") {
            return None;
        }
        if ent.attr(3).and_then(StepValue::as_enum) != Some("METRE") {
            return None;
        }
        match ent.attr(2).and_then(StepValue::as_enum) {
            None => Some((1000.0, Unit::Meter)),
            Some("MILLI") => Some((1.0, Unit::Millimeter)),
            Some("CENTI") => Some((10.0, Unit::Centimeter)),
            Some("DECI") => Some((100.0, Unit::Meter)),
            Some("KILO") => Some((1_000_000.0, Unit::Meter)),
            _ => Some((1000.0, Unit::Meter)),
        }
    };

    let eval_unit_entity = |ent: &StepEntity| -> Option<(f64, Unit)> {
        if let Some(res) = eval_si_unit(ent) {
            return Some(res);
        }
        if ent.name == "IFCCONVERSIONBASEDUNIT"
            && ent.attr(1).and_then(StepValue::as_enum) == Some("LENGTHUNIT")
        {
            let uname = ent
                .attr(2)
                .and_then(StepValue::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if let Some(mwu) = ent.attr(3).and_then(|v| step.resolve(v)) {
                if mwu.name == "IFCMEASUREWITHUNIT" {
                    if let Some(factor) = mwu.attr(0).and_then(StepValue::as_f64) {
                        let base_mm = mwu
                            .attr(1)
                            .and_then(|v| step.resolve(v))
                            .and_then(eval_si_unit)
                            .map(|(f, _)| f)
                            .unwrap_or(1000.0);
                        let mm = factor * base_mm;
                        if (mm - 304.8).abs() < 1.0 {
                            return Some((304.8, Unit::Foot));
                        } else if (mm - 25.4).abs() < 0.5 {
                            return Some((25.4, Unit::Inch));
                        } else if mm > 0.0 && mm.is_finite() {
                            return Some((mm, Unit::Millimeter));
                        }
                    }
                }
            }
            if uname.contains("FOOT") || uname.contains("FEET") || uname == "FT" {
                return Some((304.8, Unit::Foot));
            }
            if uname.contains("INCH") || uname == "IN" {
                return Some((25.4, Unit::Inch));
            }
        }
        None
    };

    // 1. Prefer `IfcProject.UnitsInContext`
    for ent in step.entities.values() {
        if ent.name == "IFCPROJECT" {
            if let Some(ua) = ent.attr(8).and_then(|v| step.resolve(v)) {
                if let Some(units) = ua.attr(0).and_then(StepValue::as_list) {
                    for u in units {
                        if let Some(u_ent) = step.resolve(u) {
                            if let Some(found) = eval_unit_entity(u_ent) {
                                return found;
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Fallback scan across all unit entities
    for ent in step.entities.values() {
        if ent.name == "IFCCONVERSIONBASEDUNIT" {
            if let Some(found) = eval_unit_entity(ent) {
                return found;
            }
        }
    }
    for ent in step.entities.values() {
        if let Some(found) = eval_unit_entity(ent) {
            return found;
        }
    }

    (1.0, Unit::Millimeter)
}

/// Auto-detects `PLANEANGLEUNIT` scale factor converting file angles into degrees
/// (`RADIAN` -> `180 / PI`, `DEGREE` -> `1.0`).
fn detect_plane_angle_to_deg(step: &StepFile) -> f64 {
    let rad_to_deg = 180.0 / std::f64::consts::PI;

    let eval_si_angle = |ent: &StepEntity| -> Option<f64> {
        if ent.name != "IFCSIUNIT" {
            return None;
        }
        if ent.attr(1).and_then(StepValue::as_enum) != Some("PLANEANGLEUNIT") {
            return None;
        }
        if ent.attr(3).and_then(StepValue::as_enum) != Some("RADIAN") {
            return None;
        }
        let prefix_scale = match ent.attr(2).and_then(StepValue::as_enum) {
            None => 1.0,
            Some("MILLI") => 1e-3,
            Some("CENTI") => 1e-2,
            Some("MICRO") => 1e-6,
            _ => 1.0,
        };
        Some(prefix_scale * rad_to_deg)
    };

    let eval_angle_entity = |ent: &StepEntity| -> Option<f64> {
        if let Some(f) = eval_si_angle(ent) {
            return Some(f);
        }
        if ent.name == "IFCCONVERSIONBASEDUNIT"
            && ent.attr(1).and_then(StepValue::as_enum) == Some("PLANEANGLEUNIT")
        {
            let uname = ent
                .attr(2)
                .and_then(StepValue::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if let Some(mwu) = ent.attr(3).and_then(|v| step.resolve(v)) {
                if mwu.name == "IFCMEASUREWITHUNIT" {
                    if let Some(factor) = mwu.attr(0).and_then(StepValue::as_f64) {
                        let base_deg = mwu
                            .attr(1)
                            .and_then(|v| step.resolve(v))
                            .and_then(eval_si_angle)
                            .unwrap_or(rad_to_deg);
                        let deg = factor * base_deg;
                        if deg > 0.0 && deg.is_finite() {
                            return Some(deg);
                        }
                    }
                }
            }
            if uname.contains("DEG") {
                return Some(1.0);
            }
            if uname.contains("GRAD") || uname.contains("GON") {
                return Some(0.9);
            }
        }
        None
    };

    for ent in step.entities.values() {
        if ent.name == "IFCPROJECT" {
            if let Some(ua) = ent.attr(8).and_then(|v| step.resolve(v)) {
                if let Some(units) = ua.attr(0).and_then(StepValue::as_list) {
                    for u in units {
                        if let Some(u_ent) = step.resolve(u) {
                            if let Some(found) = eval_angle_entity(u_ent) {
                                return found;
                            }
                        }
                    }
                }
            }
        }
    }

    for ent in step.entities.values() {
        if ent.name == "IFCCONVERSIONBASEDUNIT" {
            if let Some(found) = eval_angle_entity(ent) {
                return found;
            }
        }
    }
    for ent in step.entities.values() {
        if let Some(found) = eval_angle_entity(ent) {
            return found;
        }
    }

    1.0
}

/// Imports an ISO 10303-21 STEP `.ifc` text document (`IFC4` or `IFC2X3`) into an
/// authoritative `f64`-millimeter [`Document`].
pub fn import_ifc_step(step_text: &str) -> Result<Document, IfcError> {
    Ok(import_ifc_step_with_report(step_text)?.document)
}

/// Imports an ISO 10303-21 STEP `.ifc` text document and returns an [`IfcImportReport`]
/// containing the [`Document`], interoperability warnings, and preserved fill leaf dimensions.
pub fn import_ifc_step_with_report(step_text: &str) -> Result<IfcImportReport, IfcError> {
    let step = parse_step_file(step_text)?;
    let imp = Importer::new(&step);
    let mut warnings: Vec<String> = Vec::new();
    let mut fill_dimensions_mm: BTreeMap<ElementId, (f64, f64)> = BTreeMap::new();

    // 1. Project metadata
    let mut project_name = step
        .header
        .file_name
        .clone()
        .map(|s| s.strip_suffix(".ifc").unwrap_or(&s).to_string())
        .unwrap_or_else(|| "Imported IFC Project".into());
    let mut author = step.header.author.clone();

    for ent in step.entities.values() {
        if ent.name == "IFCPROJECT" {
            if let Some(n) = ent
                .attr(2)
                .and_then(StepValue::as_str)
                .or_else(|| ent.attr(5).and_then(StepValue::as_str))
            {
                if !n.trim().is_empty() {
                    project_name = n.to_string();
                }
            }
            if author.is_none() {
                if let Some(oh) = ent.attr(1).and_then(|v| step.resolve(v)) {
                    if let Some(po) = oh.attr(0).and_then(|v| step.resolve(v)) {
                        if let Some(p) = po.attr(0).and_then(|v| step.resolve(v)) {
                            author = p
                                .attr(1)
                                .and_then(StepValue::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .map(ToString::to_string);
                        }
                    }
                }
            }
            break;
        }
    }

    let mut doc = Document::new(project_name);
    doc.metadata.display_unit = imp.display_unit;
    if let Some(a) = author {
        doc.metadata.author = a;
    }

    // 2. Storeys (`IFCBUILDINGSTOREY`)
    struct RawStorey {
        step_id: u64,
        name: String,
        elev_mm: f64,
        qto_height_mm: Option<f64>,
    }
    let mut raw_storeys = Vec::new();
    for ent in step.entities.values() {
        if ent.name == "IFCBUILDINGSTOREY" {
            let tf = imp.resolve_local_placement(ent.attr(5))?;
            let attr_elev = ent
                .attr(9)
                .and_then(StepValue::as_f64)
                .map(|v| v * imp.scale_mm);
            let elev_mm = if tf.origin.z.abs() > 1e-6 {
                tf.origin.z
            } else {
                attr_elev.unwrap_or(0.0)
            };
            let name = ent
                .attr(2)
                .and_then(StepValue::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    ent.attr(7)
                        .and_then(StepValue::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or("1F")
                .to_string();
            let qto_height_mm = imp
                .get_qto(ent.id, "GrossHeight")
                .or_else(|| imp.get_qto(ent.id, "NetHeight"))
                .map(|h| h * imp.scale_mm);
            raw_storeys.push(RawStorey {
                step_id: ent.id,
                name,
                elev_mm,
                qto_height_mm,
            });
        }
    }

    let mut storey_step_to_id: BTreeMap<u64, StoryId> = BTreeMap::new();
    if !raw_storeys.is_empty() {
        raw_storeys.sort_by(|a, b| {
            a.elev_mm
                .total_cmp(&b.elev_mm)
                .then_with(|| a.step_id.cmp(&b.step_id))
        });
        doc.stories.clear();
        doc.next_story_id = 1;
        for (idx, rs) in raw_storeys.iter().enumerate() {
            let sid = doc.alloc_story_id();
            let inferred_h = raw_storeys
                .get(idx + 1)
                .map(|next| next.elev_mm - rs.elev_mm)
                .filter(|&dh| dh > 500.0);
            let height_mm = rs
                .qto_height_mm
                .filter(|&h| h > 100.0)
                .or(inferred_h)
                .unwrap_or(3300.0);
            doc.stories.insert(
                sid,
                Story {
                    id: sid,
                    name: rs.name.clone(),
                    elevation_mm: rs.elev_mm,
                    height_mm,
                },
            );
            storey_step_to_id.insert(rs.step_id, sid);
        }
    }

    let pick_story = |doc: &Document, step_id: u64, world_z: f64| -> StoryId {
        if let Some(&st_step) = imp.element_to_storey.get(&step_id) {
            if let Some(&sid) = storey_step_to_id.get(&st_step) {
                return sid;
            }
        }
        doc.stories
            .values()
            .min_by(|a, b| {
                let da = (world_z - a.elevation_mm).abs();
                let db = (world_z - b.elevation_mm).abs();
                da.total_cmp(&db)
            })
            .map(|s| s.id)
            .unwrap_or(1)
    };

    struct ImportedWallMeta {
        element_id: ElementId,
        start: Vec2d,
        end: Vec2d,
        world_base_z: f64,
        height_mm: f64,
    }
    let mut wall_map: BTreeMap<u64, ImportedWallMeta> = BTreeMap::new();
    let mut ops = Vec::new();

    // 3. Pass 1: Physical & Spatial Elements
    for ent in step.entities.values() {
        match ent.name.as_str() {
            "IFCWALL" | "IFCWALLSTANDARDCASE" | "IFCWALLELEMENTEDCASE" => {
                let tf = imp.resolve_local_placement(ent.attr(5))?;
                let Some(ext) = imp.extract_first_extrusion(ent.attr(6)) else {
                    continue;
                };
                let solid_tf = tf.compose(&ext.position);

                let (start, mut end, thickness_mm, justification) = match &ext.profile {
                    ExtractedProfile2d::Rectangle {
                        center,
                        x_axis,
                        x_dim,
                        y_dim,
                    } => {
                        let ux3 = Vec3d::new(x_axis.x, x_axis.y, 0.0);
                        let uy3 = Vec3d::new(-x_axis.y, x_axis.x, 0.0);
                        let wx = solid_tf.apply_vec(ux3).truncate();
                        let wy = solid_tf.apply_vec(uy3).truncate();
                        let len_x = *x_dim * wx.length();
                        let len_y = *y_dim * wy.length();
                        let world_center = solid_tf
                            .apply_point(Vec3d::new(center.x, center.y, 0.0))
                            .truncate();

                        // Prefer explicit `'Axis'` Curve2D orientation even on short stub piers (`length < thickness`)
                        if let Some((ax_s, ax_e)) = imp.extract_axis_line_2d(ent.attr(6)) {
                            let ws = tf.apply_point(Vec3d::new(ax_s.x, ax_s.y, 0.0)).truncate();
                            let we = tf.apply_point(Vec3d::new(ax_e.x, ax_e.y, 0.0)).truncate();
                            let wall_dir = (we - ws).normalize_or_zero();
                            let wall_left = Vec2d::new(-wall_dir.y, wall_dir.x);
                            let align_x = wx.normalize_or_zero().dot(wall_dir).abs();
                            let align_y = wy.normalize_or_zero().dot(wall_dir).abs();
                            let thick = if align_x >= align_y { len_y } else { len_x };
                            let signed_lat = (world_center - ws).dot(wall_left);
                            let just = if (signed_lat - thick * 0.5).abs() < 1.0 {
                                WallJustification::Left
                            } else if (signed_lat + thick * 0.5).abs() < 1.0 {
                                WallJustification::Right
                            } else {
                                WallJustification::Center
                            };
                            (ws, we, thick, just)
                        } else {
                            let (half_world, thick) = if len_x >= len_y {
                                (wx.normalize_or_zero() * (len_x * 0.5), len_y)
                            } else {
                                (wy.normalize_or_zero() * (len_y * 0.5), len_x)
                            };
                            let ws = world_center - half_world;
                            let we = world_center + half_world;
                            (ws, we, thick, WallJustification::Center)
                        }
                    }
                    other => {
                        let world_pts: Vec<Vec2d> = other
                            .outer_polygon_2d()
                            .into_iter()
                            .map(|p| solid_tf.apply_point(p.extend(0.0)).truncate())
                            .collect();
                        let Some(&first) = world_pts.first() else {
                            continue;
                        };
                        let mut mn = first;
                        let mut mx = first;
                        for &p in &world_pts[1..] {
                            mn = mn.min(p);
                            mx = mx.max(p);
                        }
                        let sz = mx - mn;
                        if let Some((ax_s, ax_e)) = imp.extract_axis_line_2d(ent.attr(6)) {
                            let ws = tf.apply_point(Vec3d::new(ax_s.x, ax_s.y, 0.0)).truncate();
                            let we = tf.apply_point(Vec3d::new(ax_e.x, ax_e.y, 0.0)).truncate();
                            let wall_dir = (we - ws).normalize_or_zero();
                            let thick = if wall_dir.x.abs() >= wall_dir.y.abs() {
                                sz.y
                            } else {
                                sz.x
                            };
                            (ws, we, thick.max(100.0), WallJustification::Center)
                        } else if sz.x >= sz.y {
                            let ym = (mn.y + mx.y) * 0.5;
                            (
                                Vec2d::new(mn.x, ym),
                                Vec2d::new(mx.x, ym),
                                sz.y.max(100.0),
                                WallJustification::Center,
                            )
                        } else {
                            let xm = (mn.x + mx.x) * 0.5;
                            (
                                Vec2d::new(xm, mn.y),
                                Vec2d::new(xm, mx.y),
                                sz.x.max(100.0),
                                WallJustification::Center,
                            )
                        }
                    }
                };

                if (end - start).length() < 1.0 {
                    end = start + Vec2d::new(1000.0, 0.0);
                }

                let world_bb = ext.world_bbox(&tf);
                let world_base_z = world_bb.map(|bb| bb.min.z).unwrap_or(solid_tf.origin.z);
                let height_mm = world_bb
                    .map(|bb| (bb.max.z - bb.min.z).max(1.0))
                    .unwrap_or_else(|| ext.depth_mm.abs().max(1.0));

                let story_id = pick_story(&doc, ent.id, world_base_z);
                let base_offset_mm = world_base_z - doc.story_elevation(story_id);
                let id = doc.alloc_element_id();
                let name = ent
                    .attr(2)
                    .and_then(StepValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("Wall {id}"));
                let layer = imp
                    .get_prop(ent.id, "Layer")
                    .and_then(StepValue::as_str)
                    .unwrap_or("Walls")
                    .to_string();
                let exterior_side_left = imp
                    .get_prop(ent.id, "ExteriorSideLeft")
                    .and_then(StepValue::as_bool)
                    .unwrap_or(true);
                let material = imp
                    .materials
                    .get(&ent.id)
                    .cloned()
                    .unwrap_or_else(|| "Concrete".into());

                wall_map.insert(
                    ent.id,
                    ImportedWallMeta {
                        element_id: id,
                        start,
                        end,
                        world_base_z,
                        height_mm,
                    },
                );

                ops.push(Op::AddElement {
                    element: BimElement::Wall {
                        id,
                        name,
                        story_id,
                        layer,
                        start,
                        end,
                        thickness_mm: thickness_mm.max(1.0),
                        height_mm,
                        base_offset_mm,
                        justification,
                        exterior_side_left,
                        material,
                    },
                });
            }

            "IFCSLAB" | "IFCSLABSTANDARDCASE" | "IFCSLABELEMENTEDCASE" => {
                if imp.roof_child_slabs.contains(&ent.id) {
                    continue;
                }
                let tf = imp.resolve_local_placement(ent.attr(5))?;
                let Some(ext) = imp.extract_first_extrusion(ent.attr(6)) else {
                    continue;
                };
                let solid_tf = tf.compose(&ext.position);

                let local_outer = ext.profile.outer_polygon_2d();
                if local_outer.len() < 3 {
                    continue;
                }
                let outer_loop = ensure_ccw_2d(clean_loop_2d(
                    local_outer
                        .into_iter()
                        .map(|p| solid_tf.apply_point(p.extend(0.0)).truncate())
                        .collect(),
                ));
                if outer_loop.len() < 3 {
                    continue;
                }

                let mut holes: Vec<Vec<Vec2d>> = match &ext.profile {
                    ExtractedProfile2d::Arbitrary { holes, .. } => holes
                        .iter()
                        .map(|h| {
                            ensure_ccw_2d(clean_loop_2d(
                                h.iter()
                                    .map(|p| solid_tf.apply_point(p.extend(0.0)).truncate())
                                    .collect(),
                            ))
                        })
                        .filter(|h| h.len() >= 3 && polygon_area_2d(h) > 1.0)
                        .collect(),
                    _ => Vec::new(),
                };

                let world_bb = ext.world_bbox(&tf);
                let thickness_mm = world_bb
                    .map(|bb| (bb.max.z - bb.min.z).max(1.0))
                    .unwrap_or_else(|| ext.depth_mm.abs().max(1.0));
                let top_z = world_bb
                    .map(|bb| bb.max.z)
                    .unwrap_or(solid_tf.origin.z + thickness_mm);
                let bot_z = world_bb.map(|bb| bb.min.z).unwrap_or(top_z - thickness_mm);

                let id = doc.alloc_element_id();
                let name = ent
                    .attr(2)
                    .and_then(StepValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("Slab {id}"));

                // Merge `IfcRelVoidsElement` through-openings into `Slab.holes` without duplication
                if let Some(opening_steps) = imp.element_voids.get(&ent.id) {
                    for &open_step in opening_steps {
                        let Some(open_ent) = step.get(open_step) else {
                            continue;
                        };
                        let open_tf = imp.resolve_local_placement(open_ent.attr(5))?;
                        let mut candidate_loop: Option<Vec<Vec2d>> = None;
                        let mut void_z_span: Option<(f64, f64)> = None;

                        if let Some(vext) = imp.extract_first_extrusion(open_ent.attr(6)) {
                            let v_tf = open_tf.compose(&vext.position);
                            if let Some(vbb) = vext.world_bbox(&open_tf) {
                                void_z_span = Some((vbb.min.z, vbb.max.z));
                            }
                            let world_ext_dir = v_tf.apply_vec(vext.direction).normalize_or_zero();
                            if world_ext_dir.z.abs() > 0.7 {
                                let pts: Vec<Vec2d> = vext
                                    .profile
                                    .outer_polygon_2d()
                                    .into_iter()
                                    .map(|p| v_tf.apply_point(p.extend(0.0)).truncate())
                                    .collect();
                                candidate_loop = Some(ensure_ccw_2d(clean_loop_2d(pts)));
                            } else if let Some(vbb) = vext.world_bbox(&open_tf) {
                                candidate_loop = Some(Document::rect_loop(
                                    vbb.min.x,
                                    vbb.min.y,
                                    (vbb.max.x - vbb.min.x).max(0.0),
                                    (vbb.max.y - vbb.min.y).max(0.0),
                                ));
                            }
                        } else {
                            let (vfaces, _) = imp.extract_mesh_faces(
                                open_ent.attr(6),
                                &open_tf,
                                ElementCategory::Opening,
                                &mut warnings,
                            );
                            if !vfaces.is_empty() {
                                let all_pts: Vec<Vec3d> = vfaces
                                    .iter()
                                    .flat_map(|f| f.outer_loop.iter().copied())
                                    .collect();
                                if let Some(vbb) = BBox3d::from_points(&all_pts) {
                                    void_z_span = Some((vbb.min.z, vbb.max.z));
                                }
                                if let Some(cap) = vfaces
                                    .iter()
                                    .filter(|f| f.normal.z.abs() > 0.7)
                                    .max_by(|a, b| {
                                        let aa = polygon_area_2d(
                                            &a.outer_loop
                                                .iter()
                                                .map(|p| p.truncate())
                                                .collect::<Vec<_>>(),
                                        );
                                        let ab = polygon_area_2d(
                                            &b.outer_loop
                                                .iter()
                                                .map(|p| p.truncate())
                                                .collect::<Vec<_>>(),
                                        );
                                        aa.total_cmp(&ab)
                                    })
                                {
                                    let pts: Vec<Vec2d> =
                                        cap.outer_loop.iter().map(|p| p.truncate()).collect();
                                    candidate_loop = Some(ensure_ccw_2d(clean_loop_2d(pts)));
                                }
                            }
                        }

                        let Some((vz_min, vz_max)) = void_z_span else {
                            continue;
                        };
                        let overlaps_z = vz_min < top_z - 1.0 && vz_max > bot_z + 1.0;
                        if !overlaps_z {
                            continue;
                        }
                        let cuts_through = vz_min <= bot_z + 1.0 && vz_max >= top_z - 1.0;
                        if !cuts_through {
                            warnings.push(format!(
                                "Slab '{name}' (#{}): skipped unsupported partial recess opening #{} (void Z [{vz_min:.1}, {vz_max:.1}] mm does not span full slab Z [{bot_z:.1}, {top_z:.1}] mm)",
                                ent.id, open_step
                            ));
                            continue;
                        }

                        if let Some(h_loop) = candidate_loop {
                            if h_loop.len() >= 3
                                && polygon_area_2d(&h_loop) > 1.0
                                && !holes
                                    .iter()
                                    .any(|existing| loops_equivalent_2d(existing, &h_loop, 1.0))
                            {
                                holes.push(h_loop);
                            }
                        }
                    }
                }

                let story_id = pick_story(&doc, ent.id, top_z);
                let offset_mm = top_z - doc.story_elevation(story_id);
                let layer = imp
                    .get_prop(ent.id, "Layer")
                    .and_then(StepValue::as_str)
                    .unwrap_or("Slabs")
                    .to_string();
                let material = imp
                    .materials
                    .get(&ent.id)
                    .cloned()
                    .unwrap_or_else(|| "Concrete".into());

                ops.push(Op::AddElement {
                    element: BimElement::Slab {
                        id,
                        name,
                        story_id,
                        layer,
                        outer_loop,
                        holes,
                        thickness_mm,
                        offset_mm,
                        material,
                    },
                });
            }

            "IFCCOLUMN" | "IFCCOLUMNSTANDARDCASE" => {
                let tf = imp.resolve_local_placement(ent.attr(5))?;
                let Some(ext) = imp.extract_first_extrusion(ent.attr(6)) else {
                    continue;
                };
                let solid_tf = tf.compose(&ext.position);

                let (center, width_mm, depth_mm, circular) = match &ext.profile {
                    ExtractedProfile2d::Circle { center, radius } => {
                        let wc = solid_tf.apply_point(center.extend(0.0)).truncate();
                        let sx = solid_tf.apply_vec(Vec3d::X).truncate().length();
                        let sy = solid_tf.apply_vec(Vec3d::Y).truncate().length();
                        let dx = (*radius * 2.0 * sx).max(1.0);
                        let dy = (*radius * 2.0 * sy).max(1.0);
                        (wc, dx, dy, true)
                    }
                    ExtractedProfile2d::Rectangle {
                        center,
                        x_axis,
                        x_dim,
                        y_dim,
                    } => {
                        let wc = solid_tf.apply_point(center.extend(0.0)).truncate();
                        let ux3 = Vec3d::new(x_axis.x, x_axis.y, 0.0);
                        let uy3 = Vec3d::new(-x_axis.y, x_axis.x, 0.0);
                        let wx = solid_tf.apply_vec(ux3).truncate();
                        let wy = solid_tf.apply_vec(uy3).truncate();
                        let scaled_x = *x_dim * wx.length();
                        let scaled_y = *y_dim * wy.length();
                        let (w, d) = if wx.x.abs() >= wx.y.abs() {
                            (scaled_x, scaled_y)
                        } else {
                            (scaled_y, scaled_x)
                        };
                        (wc, w.max(1.0), d.max(1.0), false)
                    }
                    other => {
                        let world_pts: Vec<Vec2d> = other
                            .outer_polygon_2d()
                            .into_iter()
                            .map(|p| solid_tf.apply_point(p.extend(0.0)).truncate())
                            .collect();
                        let Some(&first) = world_pts.first() else {
                            continue;
                        };
                        let mut mn = first;
                        let mut mx = first;
                        for &p in &world_pts[1..] {
                            mn = mn.min(p);
                            mx = mx.max(p);
                        }
                        let wc = (mn + mx) * 0.5;
                        let sz = mx - mn;
                        (wc, sz.x.max(1.0), sz.y.max(1.0), false)
                    }
                };

                let world_bb = ext.world_bbox(&tf);
                let base_z = world_bb.map(|bb| bb.min.z).unwrap_or(solid_tf.origin.z);
                let height_mm = world_bb
                    .map(|bb| (bb.max.z - bb.min.z).max(1.0))
                    .unwrap_or_else(|| {
                        let ext_vec = solid_tf.apply_vec(ext.direction * ext.depth_mm);
                        ext_vec.length().max(1.0)
                    });
                let story_id = pick_story(&doc, ent.id, base_z);
                let id = doc.alloc_element_id();
                let name = ent
                    .attr(2)
                    .and_then(StepValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("Column {id}"));
                let layer = imp
                    .get_prop(ent.id, "Layer")
                    .and_then(StepValue::as_str)
                    .unwrap_or("Columns")
                    .to_string();
                let material = imp
                    .materials
                    .get(&ent.id)
                    .cloned()
                    .unwrap_or_else(|| "Concrete".into());

                ops.push(Op::AddElement {
                    element: BimElement::Column {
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
                    },
                });
            }

            "IFCROOF" => {
                let tf = imp.resolve_local_placement(ent.attr(5))?;
                let shape_enum = ent
                    .attr(8)
                    .and_then(StepValue::as_enum)
                    .unwrap_or("GABLE_ROOF");
                let pitch_deg = imp
                    .get_prop(ent.id, "Slope")
                    .or_else(|| imp.get_prop(ent.id, "PitchAngle"))
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.angle_to_deg)
                    .unwrap_or(if shape_enum == "FLAT_ROOF" { 0.0 } else { 22.0 });
                let overhang_mm = imp
                    .get_prop(ent.id, "OverhangMm")
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.scale_mm)
                    .unwrap_or(if shape_enum == "FLAT_ROOF" {
                        0.0
                    } else {
                        600.0
                    });
                let ridge_along_x = imp
                    .get_prop(ent.id, "RidgeAlongX")
                    .and_then(StepValue::as_bool)
                    .unwrap_or(true);
                let prop_thick = imp
                    .get_prop(ent.id, "ThicknessMm")
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.scale_mm);
                let prop_fp: Option<Vec<Vec2d>> = imp
                    .get_prop(ent.id, "FootprintJson")
                    .and_then(StepValue::as_str)
                    .and_then(|s| serde_json::from_str(s).ok());

                let mut footprint = prop_fp.unwrap_or_default();
                let mut base_elevation_mm = tf.origin.z;
                let mut thickness_mm = prop_thick.unwrap_or(220.0);

                if let Some(ext) = imp.extract_first_extrusion(ent.attr(6)) {
                    let solid_tf = tf.compose(&ext.position);
                    if footprint.len() < 3 {
                        footprint = ensure_ccw_2d(clean_loop_2d(
                            ext.profile
                                .outer_polygon_2d()
                                .into_iter()
                                .map(|p| solid_tf.apply_point(p.extend(0.0)).truncate())
                                .collect(),
                        ));
                    }
                    if let Some(bb) = ext.world_bbox(&tf) {
                        base_elevation_mm = bb.min.z;
                        if prop_thick.is_none() {
                            thickness_mm = (bb.max.z - bb.min.z).max(1.0);
                        }
                    }
                } else {
                    let (mut faces, _) = imp.extract_mesh_faces(
                        ent.attr(6),
                        &tf,
                        ElementCategory::Roof,
                        &mut warnings,
                    );
                    if faces.is_empty() {
                        if let Some(children) = imp.aggregates.get(&ent.id) {
                            let mut pts3 = Vec::new();
                            for &cid in children {
                                if let Some(cent) = step.get(cid) {
                                    if let Ok(ctf) = imp.resolve_local_placement(cent.attr(5)) {
                                        if let Some(cext) =
                                            imp.extract_first_extrusion(cent.attr(6))
                                        {
                                            if let Some(cbb) = cext.world_bbox(&ctf) {
                                                pts3.push(cbb.min);
                                                pts3.push(cbb.max);
                                            }
                                        } else {
                                            let (cf, _) = imp.extract_mesh_faces(
                                                cent.attr(6),
                                                &ctf,
                                                ElementCategory::Roof,
                                                &mut warnings,
                                            );
                                            faces.extend(cf);
                                        }
                                    }
                                }
                            }
                            if let Some(bb) = BBox3d::from_points(&pts3) {
                                base_elevation_mm = bb.min.z;
                                if footprint.len() < 3 {
                                    footprint = Document::rect_loop(
                                        bb.min.x,
                                        bb.min.y,
                                        (bb.max.x - bb.min.x).max(1000.0),
                                        (bb.max.y - bb.min.y).max(1000.0),
                                    );
                                }
                            }
                        }
                    }
                    if !faces.is_empty() {
                        let all_pts: Vec<Vec3d> = faces
                            .iter()
                            .flat_map(|f| f.outer_loop.iter().copied())
                            .collect();
                        if let Some(bb) = BBox3d::from_points(&all_pts) {
                            base_elevation_mm = bb.min.z;
                            if footprint.len() < 3 {
                                footprint = Document::rect_loop(
                                    bb.min.x + overhang_mm,
                                    bb.min.y + overhang_mm,
                                    (bb.max.x - bb.min.x - 2.0 * overhang_mm).max(1000.0),
                                    (bb.max.y - bb.min.y - 2.0 * overhang_mm).max(1000.0),
                                );
                            }
                        }
                    }
                }

                if footprint.len() < 3 {
                    continue;
                }

                let roof_kind = match shape_enum {
                    "FLAT_ROOF" => RoofKind::Flat,
                    "SHED_ROOF" => RoofKind::Shed {
                        pitch_deg,
                        overhang_mm,
                    },
                    _ => RoofKind::Gable {
                        pitch_deg,
                        ridge_along_x,
                        overhang_mm,
                    },
                };

                let story_id = pick_story(&doc, ent.id, base_elevation_mm);
                let id = doc.alloc_element_id();
                let name = ent
                    .attr(2)
                    .and_then(StepValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("Roof {id}"));
                let layer = imp
                    .get_prop(ent.id, "Layer")
                    .and_then(StepValue::as_str)
                    .unwrap_or("Roofs")
                    .to_string();
                let material = imp
                    .materials
                    .get(&ent.id)
                    .cloned()
                    .unwrap_or_else(|| "Roof Tile".into());

                ops.push(Op::AddElement {
                    element: BimElement::Roof {
                        id,
                        name,
                        story_id,
                        layer,
                        footprint,
                        thickness_mm: thickness_mm.max(1.0),
                        base_elevation_mm,
                        roof_kind,
                        material,
                    },
                });
            }

            "IFCSTAIR" | "IFCSTAIRFLIGHT" => {
                if ent.name == "IFCSTAIRFLIGHT" && imp.stair_child_flights.contains(&ent.id) {
                    continue;
                }
                let flight_ent = if ent.name == "IFCSTAIR" {
                    imp.aggregates
                        .get(&ent.id)
                        .and_then(|kids| {
                            kids.iter()
                                .filter_map(|&k| step.get(k))
                                .find(|e| e.name == "IFCSTAIRFLIGHT")
                        })
                        .unwrap_or(ent)
                } else {
                    ent
                };

                let stair_prop = |prop_name: &str| -> Option<&StepValue> {
                    imp.get_prop(ent.id, prop_name).or_else(|| {
                        (flight_ent.id != ent.id)
                            .then(|| imp.get_prop(flight_ent.id, prop_name))
                            .flatten()
                    })
                };

                let tf = imp.resolve_local_placement(flight_ent.attr(5))?;
                let riser_count = stair_prop("NumberOfRiser")
                    .and_then(StepValue::as_i64)
                    .or_else(|| {
                        (flight_ent.name == "IFCSTAIRFLIGHT")
                            .then(|| flight_ent.attr(8).and_then(StepValue::as_i64))
                            .flatten()
                    })
                    .unwrap_or(18)
                    .max(1) as u32;

                let riser_h = stair_prop("RiserHeight")
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.scale_mm)
                    .or_else(|| {
                        (flight_ent.name == "IFCSTAIRFLIGHT")
                            .then(|| {
                                flight_ent
                                    .attr(10)
                                    .and_then(StepValue::as_f64)
                                    .map(|v| v * imp.scale_mm)
                            })
                            .flatten()
                    });
                let tread_d = stair_prop("TreadLength")
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.scale_mm)
                    .or_else(|| {
                        (flight_ent.name == "IFCSTAIRFLIGHT")
                            .then(|| {
                                flight_ent
                                    .attr(11)
                                    .and_then(StepValue::as_f64)
                                    .map(|v| v * imp.scale_mm)
                            })
                            .flatten()
                    });

                let ext_bb = imp
                    .extract_first_extrusion(flight_ent.attr(6))
                    .and_then(|e| e.world_bbox(&tf));

                let run_mm = stair_prop("RunLength")
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.scale_mm)
                    .or_else(|| tread_d.map(|t| t * f64::from(riser_count)))
                    .or_else(|| ext_bb.map(|bb| bb.size().x.max(bb.size().y)))
                    .unwrap_or(5040.0)
                    .max(100.0);

                let width_mm = stair_prop("Width")
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.scale_mm)
                    .or_else(|| ext_bb.map(|bb| bb.size().x.min(bb.size().y)))
                    .unwrap_or(1200.0)
                    .max(100.0);

                let total_rise_mm = stair_prop("TotalRise")
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.scale_mm)
                    .or_else(|| riser_h.map(|r| r * f64::from(riser_count)))
                    .or_else(|| ext_bb.map(|bb| bb.size().z))
                    .unwrap_or(3300.0)
                    .max(100.0);

                let slab_thickness_mm = stair_prop("SlabThickness")
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.scale_mm)
                    .unwrap_or(180.0)
                    .max(10.0);

                let start = tf.origin.truncate();
                let mut dir = tf.x_axis.truncate().normalize_or_zero();
                if dir == Vec2d::ZERO {
                    dir = Vec2d::X;
                }
                let end = start + dir * run_mm;

                let story_id = pick_story(&doc, ent.id, tf.origin.z);
                let id = doc.alloc_element_id();
                let name = ent
                    .attr(2)
                    .and_then(StepValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("Stair {id}"));
                let layer = stair_prop("Layer")
                    .and_then(StepValue::as_str)
                    .unwrap_or("Stairs")
                    .to_string();

                ops.push(Op::AddElement {
                    element: BimElement::Stair {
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
                    },
                });
            }

            "IFCSPACE" => {
                let tf = imp.resolve_local_placement(ent.attr(5))?;
                let mut boundary = Vec::new();
                if let Some(ext) = imp.extract_first_extrusion(ent.attr(6)) {
                    let solid_tf = tf.compose(&ext.position);
                    boundary = ensure_ccw_2d(clean_loop_2d(
                        ext.profile
                            .outer_polygon_2d()
                            .into_iter()
                            .map(|p| solid_tf.apply_point(p.extend(0.0)).truncate())
                            .collect(),
                    ));
                } else {
                    let (faces, _) = imp.extract_mesh_faces(
                        ent.attr(6),
                        &tf,
                        ElementCategory::Room,
                        &mut warnings,
                    );
                    if let Some(bottom) = faces
                        .iter()
                        .filter(|f| f.normal.z.abs() > 0.7)
                        .min_by(|a, b| a.outer_loop[0].z.total_cmp(&b.outer_loop[0].z))
                    {
                        boundary = ensure_ccw_2d(clean_loop_2d(
                            bottom.outer_loop.iter().map(|p| p.truncate()).collect(),
                        ));
                    }
                }

                if boundary.len() < 3 {
                    continue;
                }

                let elev = ent
                    .attr(10)
                    .and_then(StepValue::as_f64)
                    .map(|v| v * imp.scale_mm)
                    .unwrap_or(tf.origin.z);
                let story_id = pick_story(&doc, ent.id, elev);
                let id = doc.alloc_element_id();
                let name = ent
                    .attr(7)
                    .and_then(StepValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        ent.attr(2)
                            .and_then(StepValue::as_str)
                            .filter(|s| !s.trim().is_empty())
                    })
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("Room {id}"));
                let category = ent
                    .attr(4)
                    .and_then(StepValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Interior")
                    .to_string();

                ops.push(Op::AddElement {
                    element: BimElement::Room {
                        id,
                        name,
                        story_id,
                        category,
                        boundary,
                    },
                });
            }

            "IFCBUILDINGELEMENTPROXY" => {
                let tf = imp.resolve_local_placement(ent.attr(5))?;
                let (mut faces, mut is_closed) = imp.extract_mesh_faces(
                    ent.attr(6),
                    &tf,
                    ElementCategory::DirectSolid,
                    &mut warnings,
                );

                if faces.is_empty() {
                    if let Some(ext) = imp.extract_first_extrusion(ent.attr(6)) {
                        if let Some(bb) = ext.world_bbox(&tf) {
                            let id = doc.alloc_element_id();
                            let name = ent
                                .attr(2)
                                .and_then(StepValue::as_str)
                                .filter(|s| !s.trim().is_empty())
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("Solid {id}"));
                            let story_id = pick_story(&doc, ent.id, bb.min.z);
                            let layer = imp
                                .get_prop(ent.id, "Layer")
                                .and_then(StepValue::as_str)
                                .unwrap_or("Walls")
                                .to_string();
                            let mesh = mrarch_core::BodyMesh::from_box(
                                id,
                                name.clone(),
                                ElementCategory::DirectSolid,
                                [215, 210, 200, 255],
                                bb.min,
                                bb.max,
                            );
                            ops.push(Op::AddElement {
                                element: BimElement::DirectSolid {
                                    id,
                                    name,
                                    story_id,
                                    layer,
                                    mesh,
                                },
                            });
                            continue;
                        }
                    }
                }

                if faces.is_empty() {
                    continue;
                }
                let id = doc.alloc_element_id();
                let name = ent
                    .attr(2)
                    .and_then(StepValue::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("Solid {id}"));
                let min_z = faces
                    .iter()
                    .flat_map(|f| f.outer_loop.iter().map(|p| p.z))
                    .fold(f64::INFINITY, f64::min);
                let story_id = pick_story(
                    &doc,
                    ent.id,
                    if min_z.is_finite() {
                        min_z
                    } else {
                        tf.origin.z
                    },
                );
                let layer = imp
                    .get_prop(ent.id, "Layer")
                    .and_then(StepValue::as_str)
                    .unwrap_or("Walls")
                    .to_string();
                for (i, f) in faces.iter_mut().enumerate() {
                    f.id = i;
                }
                if faces.len() < 4 {
                    is_closed = false;
                }
                let mesh = build_body_mesh_from_faces(
                    id,
                    name.clone(),
                    ElementCategory::DirectSolid,
                    faces,
                    is_closed,
                );
                ops.push(Op::AddElement {
                    element: BimElement::DirectSolid {
                        id,
                        name,
                        story_id,
                        layer,
                        mesh,
                    },
                });
            }

            _ => {}
        }
    }

    // 4. Pass 2: Reconstruct Hosted Wall Openings (`IFCRELVOIDSELEMENT` + `IFCRELFILLSELEMENT`)
    for (&wall_step, opening_steps) in &imp.element_voids {
        let Some(host) = wall_map.get(&wall_step) else {
            continue;
        };
        let wall_span = host.end - host.start;
        let wall_len = wall_span.length().max(1.0);
        let wall_dir = wall_span / wall_len;
        let wall_left = Vec2d::new(-wall_dir.y, wall_dir.x);

        for &open_step in opening_steps {
            let Some(open_ent) = step.get(open_step) else {
                continue;
            };
            let open_tf = imp.resolve_local_placement(open_ent.attr(5))?;
            let filler_ent = imp
                .opening_fills
                .get(&open_step)
                .and_then(|&fid| step.get(fid));

            let (opening_kind, swing_positive) = match filler_ent.map(|e| e.name.as_str()) {
                Some("IFCWINDOW" | "IFCWINDOWSTANDARDCASE") => (OpeningKind::Window, true),
                Some("IFCDOOR" | "IFCDOORSTANDARDCASE") => {
                    let door_ent = filler_ent.unwrap();
                    let op_enum = door_ent
                        .attr(11)
                        .and_then(StepValue::as_enum)
                        .unwrap_or("SINGLE_SWING_LEFT");
                    let base_left = !op_enum.contains("RIGHT");
                    let fill_tf = if door_ent.attr(5).is_some_and(|v| !v.is_null()) {
                        imp.resolve_local_placement(door_ent.attr(5))?
                    } else {
                        open_tf
                    };
                    let fx = fill_tf.x_axis.truncate().normalize_or_zero();
                    let fy = fill_tf.y_axis.truncate().normalize_or_zero();
                    let dot_x = fx.dot(wall_dir);
                    let dot_y = fy.dot(wall_left);

                    if !matches!(op_enum, "SINGLE_SWING_LEFT" | "SINGLE_SWING_RIGHT") {
                        warnings.push(format!(
                            "Door #{}: operation '{op_enum}' cannot be losslessly represented by single swing boolean",
                            door_ent.id
                        ));
                    }

                    let resolved_swing = if dot_x.abs() < 0.707 || fill_tf.z_axis.z.abs() < 0.707 {
                        warnings.push(format!(
                            "Door #{}: fill placement is skewed relative to host wall #{wall_step}; approximating swing_positive",
                            door_ent.id
                        ));
                        base_left
                    } else if dot_x >= 0.0 && dot_y >= 0.0 {
                        base_left
                    } else {
                        if dot_y < 0.0 {
                            warnings.push(format!(
                                "Door #{}: fill placement swings toward opposite side of host wall #{wall_step}; flipping swing_positive",
                                door_ent.id
                            ));
                        }
                        !base_left
                    };
                    (OpeningKind::Door, resolved_swing)
                }
                _ => (OpeningKind::Archway, true),
            };

            let fill_height = filler_ent
                .and_then(|e| e.attr(8))
                .and_then(StepValue::as_f64)
                .map(|v| v * imp.scale_mm)
                .filter(|&v| v > 1.0);
            let fill_width = filler_ent
                .and_then(|e| e.attr(9))
                .and_then(StepValue::as_f64)
                .map(|v| v * imp.scale_mm)
                .filter(|&v| v > 1.0);

            // Compute rough void bounds in world space first (preserving rough opening size over leaf size!)
            let mut u_min = f64::INFINITY;
            let mut u_max = f64::NEG_INFINITY;
            let mut z_min = f64::INFINITY;
            let mut z_max = f64::NEG_INFINITY;
            let mut has_solid_pts = false;

            if let Some(ext) = imp.extract_first_extrusion(open_ent.attr(6)) {
                let solid_tf = open_tf.compose(&ext.position);
                let delta = ext.direction * ext.depth_mm;
                for p2 in ext.profile.outer_polygon_2d() {
                    for local_p in [p2.extend(0.0), p2.extend(0.0) + delta] {
                        let wp = solid_tf.apply_point(local_p);
                        let u = (wp.truncate() - host.start).dot(wall_dir);
                        u_min = u_min.min(u);
                        u_max = u_max.max(u);
                        z_min = z_min.min(wp.z);
                        z_max = z_max.max(wp.z);
                        has_solid_pts = true;
                    }
                }
            } else {
                let (faces, _) = imp.extract_mesh_faces(
                    open_ent.attr(6),
                    &open_tf,
                    ElementCategory::Opening,
                    &mut warnings,
                );
                for f in &faces {
                    for &wp in &f.outer_loop {
                        let u = (wp.truncate() - host.start).dot(wall_dir);
                        u_min = u_min.min(u);
                        u_max = u_max.max(u);
                        z_min = z_min.min(wp.z);
                        z_max = z_max.max(wp.z);
                        has_solid_pts = true;
                    }
                }
            }

            let measured_void_w = has_solid_pts
                .then_some((u_max - u_min).abs())
                .filter(|&w| w > 1.0);
            let measured_void_h = has_solid_pts
                .then_some((z_max - z_min).abs())
                .filter(|&h| h > 1.0);

            let width_mm = measured_void_w.or(fill_width).unwrap_or(1200.0).max(1.0);
            let height_mm = measured_void_h.or(fill_height).unwrap_or(1500.0).max(1.0);

            let offset_along_mm = if has_solid_pts {
                (u_min + u_max) * 0.5
            } else {
                (open_tf.origin.truncate() - host.start).dot(wall_dir)
            };
            let raw_sill = if has_solid_pts {
                z_min - host.world_base_z
            } else {
                open_tf.origin.z - host.world_base_z
            };
            let sill_height_mm = if raw_sill.abs() < 1e-4 {
                0.0
            } else {
                raw_sill.clamp(0.0, host.height_mm)
            };

            let id = doc.alloc_element_id();
            if let (Some(fw), Some(fh)) = (
                fill_width.or(Some(width_mm)),
                fill_height.or(Some(height_mm)),
            ) {
                if filler_ent.is_some() && (fill_width.is_some() || fill_height.is_some()) {
                    fill_dimensions_mm.insert(id, (fw, fh));
                }
            }

            let default_label = match opening_kind {
                OpeningKind::Window => "Window",
                OpeningKind::Door => "Door",
                OpeningKind::Archway => "Archway",
            };
            let name = filler_ent
                .and_then(|e| e.attr(2))
                .and_then(StepValue::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    open_ent
                        .attr(2)
                        .and_then(StepValue::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{default_label} {id}"));

            ops.push(Op::AddElement {
                element: BimElement::Opening {
                    id,
                    name,
                    host_wall_id: host.element_id,
                    opening_kind,
                    offset_along_mm,
                    width_mm,
                    height_mm,
                    sill_height_mm,
                    swing_positive,
                },
            });
        }
    }

    if !ops.is_empty() {
        doc.apply_op(Op::Batch { ops })?;
    }

    Ok(IfcImportReport {
        document: doc,
        warnings,
        fill_dimensions_mm,
    })
}

/// Reads an ISO 10303-21 STEP `.ifc` file from disk and reconstructs a [`Document`].
pub fn import_ifc_file(path: &Path) -> Result<Document, IfcError> {
    let text = fs::read_to_string(path)?;
    import_ifc_step(&text)
}
