//! Double-precision rational NURBS data representation shared across
//! `mrarch-kernel` (math & tessellation), `mrarch-graph` (parametric nodes),
//! `mrarch-ifc` (Archicad/Revit transfer), and `mrarch-render` (isocurves).

use crate::units::{BBox3d, Vec3d};
use serde::{Deserialize, Serialize};

/// Rational NURBS curve in right-handed Z-up `f64` millimeters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NurbsCurveData {
    pub degree: usize,
    pub control_points: Vec<Vec3d>,
    pub weights: Vec<f64>,
    pub knots: Vec<f64>,
}

impl NurbsCurveData {
    pub fn is_valid_shape(&self) -> bool {
        let n = self.control_points.len();
        self.degree >= 1
            && n > self.degree
            && self.weights.len() == n
            && self.knots.len() == n + self.degree + 1
    }

    pub fn control_bbox(&self) -> Option<BBox3d> {
        BBox3d::from_points(&self.control_points)
    }
}

/// Tensor-product rational NURBS surface in right-handed Z-up `f64` millimeters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NurbsSurfaceData {
    pub degree_u: usize,
    pub degree_v: usize,
    /// Rows along `u`, columns along `v` (`control_grid[i][j]`).
    pub control_grid: Vec<Vec<Vec3d>>,
    /// Matching rational weights (`weight_grid[i][j]`).
    pub weight_grid: Vec<Vec<f64>>,
    pub knots_u: Vec<f64>,
    pub knots_v: Vec<f64>,
    /// Optional architectural shell thickness along analytical normal (`mm`).
    #[serde(default)]
    pub thickness_mm: f64,
}

impl NurbsSurfaceData {
    pub fn is_valid_shape(&self) -> bool {
        let nu = self.control_grid.len();
        if self.degree_u < 1 || self.degree_v < 1 || nu <= self.degree_u {
            return false;
        }
        let nv = self.control_grid[0].len();
        if nv <= self.degree_v {
            return false;
        }
        self.control_grid.iter().all(|row| row.len() == nv)
            && self.weight_grid.len() == nu
            && self.weight_grid.iter().all(|row| row.len() == nv)
            && self.knots_u.len() == nu + self.degree_u + 1
            && self.knots_v.len() == nv + self.degree_v + 1
    }

    pub fn control_bbox(&self) -> Option<BBox3d> {
        let mut pts = Vec::new();
        for row in &self.control_grid {
            pts.extend_from_slice(row);
        }
        BBox3d::from_points(&pts)
    }
}
