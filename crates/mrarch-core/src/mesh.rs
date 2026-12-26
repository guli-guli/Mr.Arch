//! Dual-representation `BodyMesh`: planar `FacePolygon` loops for SketchUp
//! direct push-pull synchronized with triangulated buffers and classified
//! `FeatureEdge`s carrying optional adjacent face normals for GPU/NPR rendering.

use crate::bim::{ElementCategory, ElementId};
use crate::units::{BBox3d, Vec3d};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EdgeKind {
    SharpCrease,
    Boundary,
    GridLine,
    SectionCut,
    /// Subtle U/V isoparametric curve on rational NURBS surfaces (Rhino display style).
    Isocurve,
}

/// Planar architectural face loop in world `f64` millimeters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FacePolygon {
    pub id: usize,
    pub outer_loop: Vec<Vec3d>,
    pub holes: Vec<Vec<Vec3d>>,
    pub normal: Vec3d,
    pub category: ElementCategory,
    /// Marks concealed miter/butt contact faces inside joined walls so
    /// renderers and pickers suppress interior seams.
    #[serde(default)]
    pub internal_contact: bool,
}

/// Feature edge with pre-resolved adjacent face normals for silhouette detection.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FeatureEdge {
    pub a: Vec3d,
    pub b: Vec3d,
    pub kind: EdgeKind,
    #[serde(default)]
    pub normal_a: Option<Vec3d>,
    #[serde(default)]
    pub normal_b: Option<Vec3d>,
}

/// Authoritative geometric mesh emitted by `mrarch-kernel` for rendering,
/// raycasting, push-pull, DXF slicing, and OBJ/STL export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BodyMesh {
    pub name: String,
    pub element_id: ElementId,
    pub category: ElementCategory,
    pub color_rgba: [u8; 4],
    pub vertices: Vec<Vec3d>,
    pub normals: Vec<Vec3d>,
    pub triangles: Vec<[u32; 3]>,
    pub faces: Vec<FacePolygon>,
    pub edges: Vec<FeatureEdge>,
    #[serde(default = "default_true")]
    pub is_closed_solid: bool,
}

fn default_true() -> bool {
    true
}

impl BodyMesh {
    pub fn bbox(&self) -> Option<BBox3d> {
        BBox3d::from_points(&self.vertices)
    }

    /// Signed tetrahedral volume in cubic millimeters (`mm³`), using `vertices[0]`
    /// as a local origin to avoid precision loss far from world zero.
    pub fn volume_mm3(&self) -> f64 {
        if self.triangles.is_empty() || self.vertices.is_empty() {
            return 0.0;
        }
        let origin = self.vertices[0];
        let mut sum = 0.0;
        for &[i0, i1, i2] in &self.triangles {
            let (Some(&a), Some(&b), Some(&c)) = (
                self.vertices.get(i0 as usize),
                self.vertices.get(i1 as usize),
                self.vertices.get(i2 as usize),
            ) else {
                continue;
            };
            let v0 = a - origin;
            let v1 = b - origin;
            let v2 = c - origin;
            sum += v0.dot(v1.cross(v2));
        }
        (sum / 6.0).abs()
    }

    /// Constructs a watertight axis-aligned box `BodyMesh` with planar faces,
    /// outward face normals, and sharp crease edges with pre-resolved adjacent normals.
    pub fn from_box(
        element_id: ElementId,
        name: impl Into<String>,
        category: ElementCategory,
        color_rgba: [u8; 4],
        min: Vec3d,
        max: Vec3d,
    ) -> Self {
        let p = [
            Vec3d::new(min.x, min.y, min.z), // 0
            Vec3d::new(max.x, min.y, min.z), // 1
            Vec3d::new(max.x, max.y, min.z), // 2
            Vec3d::new(min.x, max.y, min.z), // 3
            Vec3d::new(min.x, min.y, max.z), // 4
            Vec3d::new(max.x, min.y, max.z), // 5
            Vec3d::new(max.x, max.y, max.z), // 6
            Vec3d::new(min.x, max.y, max.z), // 7
        ];
        // Outward-wound quads (CCW viewed from outside)
        let quads: [([usize; 4], Vec3d); 6] = [
            ([0, 3, 2, 1], Vec3d::NEG_Z), // bottom
            ([4, 5, 6, 7], Vec3d::Z),     // top
            ([0, 1, 5, 4], Vec3d::NEG_Y), // south
            ([2, 3, 7, 6], Vec3d::Y),     // north
            ([1, 2, 6, 5], Vec3d::X),     // east
            ([3, 0, 4, 7], Vec3d::NEG_X), // west
        ];

        let mut vertices = Vec::with_capacity(24);
        let mut normals = Vec::with_capacity(24);
        let mut triangles = Vec::with_capacity(12);
        let mut faces = Vec::with_capacity(6);

        for (fid, (idx, n)) in quads.iter().enumerate() {
            let base = vertices.len() as u32;
            let mut loop_pts = Vec::with_capacity(4);
            for &vi in idx {
                vertices.push(p[vi]);
                normals.push(*n);
                loop_pts.push(p[vi]);
            }
            triangles.push([base, base + 1, base + 2]);
            triangles.push([base, base + 2, base + 3]);
            faces.push(FacePolygon {
                id: fid,
                outer_loop: loop_pts,
                holes: Vec::new(),
                normal: *n,
                category,
                internal_contact: false,
            });
        }

        let edge_defs: [(usize, usize, Vec3d, Vec3d); 12] = [
            (0, 1, Vec3d::NEG_Z, Vec3d::NEG_Y),
            (1, 2, Vec3d::NEG_Z, Vec3d::X),
            (2, 3, Vec3d::NEG_Z, Vec3d::Y),
            (3, 0, Vec3d::NEG_Z, Vec3d::NEG_X),
            (4, 5, Vec3d::Z, Vec3d::NEG_Y),
            (5, 6, Vec3d::Z, Vec3d::X),
            (6, 7, Vec3d::Z, Vec3d::Y),
            (7, 4, Vec3d::Z, Vec3d::NEG_X),
            (0, 4, Vec3d::NEG_Y, Vec3d::NEG_X),
            (1, 5, Vec3d::NEG_Y, Vec3d::X),
            (2, 6, Vec3d::Y, Vec3d::X),
            (3, 7, Vec3d::Y, Vec3d::NEG_X),
        ];

        let edges = edge_defs
            .into_iter()
            .map(|(a, b, na, nb)| FeatureEdge {
                a: p[a],
                b: p[b],
                kind: EdgeKind::SharpCrease,
                normal_a: Some(na),
                normal_b: Some(nb),
            })
            .collect();

        Self {
            name: name.into(),
            element_id,
            category,
            color_rgba,
            vertices,
            normals,
            triangles,
            faces,
            edges,
            is_closed_solid: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_mesh_has_exact_volume_faces_and_edges() {
        let m = BodyMesh::from_box(
            1,
            "Test Box",
            ElementCategory::DirectSolid,
            [220, 215, 205, 255],
            Vec3d::new(1000.0, 2000.0, 0.0),
            Vec3d::new(4000.0, 4000.0, 3000.0),
        );
        assert_eq!(m.faces.len(), 6);
        assert_eq!(m.edges.len(), 12);
        assert_eq!(m.triangles.len(), 12);
        assert!((m.volume_mm3() - 18_000_000_000.0).abs() < 1e-3);
        let bb = m.bbox().unwrap();
        assert_eq!(bb.size(), Vec3d::new(3000.0, 2000.0, 3000.0));
    }
}
