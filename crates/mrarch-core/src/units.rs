//! Right-handed Z-up double-precision millimeter units, geometry primitives,
//! 64-pixel export alignment, and AutoCAD `AC1015` lineweight quantization.

use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub type Vec2d = DVec2;
pub type Vec3d = DVec3;

/// Maximum PNG canvas dimension allowed on either axis (multiple of 64).
pub const MAX_EXPORT_DIM: u32 = 4096;

/// Valid AutoCAD R2000 (`AC1015`) group `370` integer lineweights (1/100 mm).
pub const DXF_LINEWEIGHT_TABLE: &[i32] = &[
    0, 5, 9, 13, 15, 18, 20, 25, 30, 35, 40, 50, 53, 60, 70, 80, 90, 100,
];

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("Invalid length literal: {0}")]
    InvalidLength(String),
    #[error("Invalid image dimensions: {width}x{height} ({reason})")]
    InvalidDimensions {
        width: u32,
        height: u32,
        reason: &'static str,
    },
    #[error("Element {0} not found")]
    ElementNotFound(u64),
    #[error("Story {0} not found")]
    StoryNotFound(u32),
    #[error("Host wall {0} not found or is not a Wall")]
    InvalidHostWall(u64),
    #[error("Revision conflict: expected {expected}, actual {actual}")]
    RevisionConflict { expected: u64, actual: u64 },
    #[error("Nothing to undo")]
    NothingToUndo,
    #[error("Nothing to redo")]
    NothingToRedo,
    #[error("Nothing to amend")]
    NothingToAmend,
    #[error("Invalid geometry: {0}")]
    InvalidGeometry(String),
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Unit {
    #[default]
    Millimeter,
    Centimeter,
    Meter,
    Foot,
    Inch,
}

impl Unit {
    /// Millimeters per 1 unit.
    pub fn to_mm_factor(self) -> f64 {
        match self {
            Unit::Millimeter => 1.0,
            Unit::Centimeter => 10.0,
            Unit::Meter => 1000.0,
            Unit::Foot => 304.8,
            Unit::Inch => 25.4,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Unit::Millimeter => "mm",
            Unit::Centimeter => "cm",
            Unit::Meter => "m",
            Unit::Foot => "ft",
            Unit::Inch => "in",
        }
    }
}

/// Parses an architectural length string into canonical millimeters (`mm`).
///
/// Accepts plain numbers (interpreted as `default_unit`), or explicit suffixes:
/// `mm`, `cm`, `m`, `ft`, `'`, `in`, `"`, `毫米`, `厘米`, `米`.
pub fn parse_length_mm(raw: &str) -> Result<f64, CoreError> {
    parse_length_mm_with_default(raw, Unit::Millimeter)
}

pub fn parse_length_mm_with_default(raw: &str, default_unit: Unit) -> Result<f64, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidLength(raw.to_string()));
    }
    let lower = trimmed.to_lowercase();
    let suffixes: &[(&str, f64)] = &[
        ("毫米", 1.0),
        ("厘米", 10.0),
        ("公尺", 1000.0),
        ("mm", 1.0),
        ("cm", 10.0),
        ("ft", 304.8),
        ("in", 25.4),
        ("米", 1000.0),
        ("m", 1000.0),
        ("'", 304.8),
        ("\"", 25.4),
    ];

    for (suf, factor) in suffixes {
        if let Some(num_str) = lower.strip_suffix(suf) {
            let v = num_str
                .trim()
                .parse::<f64>()
                .map_err(|_| CoreError::InvalidLength(raw.to_string()))?;
            if !v.is_finite() {
                return Err(CoreError::InvalidLength(raw.to_string()));
            }
            return Ok(v * factor);
        }
    }

    let v = trimmed
        .parse::<f64>()
        .map_err(|_| CoreError::InvalidLength(raw.to_string()))?;
    if !v.is_finite() {
        return Err(CoreError::InvalidLength(raw.to_string()));
    }
    Ok(v * default_unit.to_mm_factor())
}

/// Quantizes a millimeter pen weight into the closest legal AutoCAD R2000 group `370` integer.
pub fn snap_mm_to_dxf_370(weight_mm: f64) -> i32 {
    if !weight_mm.is_finite() || weight_mm <= 0.0 {
        return 0;
    }
    let hundredths = (weight_mm * 100.0).round() as i32;
    *DXF_LINEWEIGHT_TABLE
        .iter()
        .min_by_key(|&&cand| (cand - hundredths).abs())
        .unwrap_or(&25)
}

/// 64-pixel-aligned canvas dimensions guaranteeing `canvas_w % 64 == 0 && canvas_h % 64 == 0`
/// while preserving the requested aspect ratio inside a centered content viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlignedDims {
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub content_x: u32,
    pub content_y: u32,
    pub content_w: u32,
    pub content_h: u32,
}

impl AlignedDims {
    /// Rounds requested dimensions up to the nearest multiple of 64 within `64..=MAX_EXPORT_DIM`,
    /// centering the original image rectangle without distorting aspect ratio.
    pub fn snap_to_64(req_w: u32, req_h: u32) -> Result<Self, CoreError> {
        if req_w == 0 || req_h == 0 {
            return Err(CoreError::InvalidDimensions {
                width: req_w,
                height: req_h,
                reason: "dimensions must be non-zero",
            });
        }
        if req_w > MAX_EXPORT_DIM || req_h > MAX_EXPORT_DIM {
            return Err(CoreError::InvalidDimensions {
                width: req_w,
                height: req_h,
                reason: "exceeds MAX_EXPORT_DIM (4096)",
            });
        }
        let canvas_w = req_w.div_ceil(64) * 64;
        let canvas_h = req_h.div_ceil(64) * 64;
        let content_x = (canvas_w - req_w) / 2;
        let content_y = (canvas_h - req_h) / 2;
        Ok(Self {
            canvas_w,
            canvas_h,
            content_x,
            content_y,
            content_w: req_w,
            content_h: req_h,
        })
    }

    pub fn is_valid(&self) -> bool {
        self.canvas_w > 0
            && self.canvas_h > 0
            && self.canvas_w.is_multiple_of(64)
            && self.canvas_h.is_multiple_of(64)
            && self.content_x + self.content_w <= self.canvas_w
            && self.content_y + self.content_h <= self.canvas_h
    }
}

/// Axis-aligned 3D bounding box in `f64` millimeters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BBox3d {
    pub min: Vec3d,
    pub max: Vec3d,
}

impl BBox3d {
    pub fn from_points(points: &[Vec3d]) -> Option<Self> {
        let first = *points.first()?;
        let mut bbox = Self {
            min: first,
            max: first,
        };
        for &p in &points[1..] {
            bbox.expand_point(p);
        }
        Some(bbox)
    }

    pub fn expand_point(&mut self, p: Vec3d) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }

    pub fn union(&self, other: &Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    pub fn center(&self) -> Vec3d {
        (self.min + self.max) * 0.5
    }

    pub fn size(&self) -> Vec3d {
        self.max - self.min
    }

    pub fn diagonal(&self) -> f64 {
        self.size().length()
    }
}

/// Oriented 3D plane: kept half-space satisfies `(p - origin) · normal <= 0`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Plane3d {
    pub origin: Vec3d,
    pub normal: Vec3d,
}

impl Plane3d {
    pub fn new(origin: Vec3d, normal: Vec3d) -> Result<Self, CoreError> {
        let len = normal.length();
        if !len.is_finite() || len <= 1e-12 {
            return Err(CoreError::InvalidGeometry(
                "plane normal cannot be zero".into(),
            ));
        }
        Ok(Self {
            origin,
            normal: normal / len,
        })
    }

    pub fn signed_distance(&self, p: Vec3d) -> f64 {
        (p - self.origin).dot(self.normal)
    }

    pub fn horizontal_at(z_mm: f64) -> Self {
        Self {
            origin: Vec3d::new(0.0, 0.0, z_mm),
            normal: Vec3d::Z,
        }
    }

    pub fn vertical_y_at(y_mm: f64) -> Self {
        Self {
            origin: Vec3d::new(0.0, y_mm, 0.0),
            normal: Vec3d::NEG_Y,
        }
    }
}

/// Signed area of a 2D polygon loop using origin-shifted shoelace summation
/// to avoid catastrophic cancellation far from `(0, 0)`.
pub fn signed_area_2d(pts: &[Vec2d]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let o = pts[0];
    let mut sum = 0.0;
    for i in 0..pts.len() {
        let a = pts[i] - o;
        let b = pts[(i + 1) % pts.len()] - o;
        sum += a.x * b.y - b.x * a.y;
    }
    0.5 * sum
}

pub fn polygon_area_2d(pts: &[Vec2d]) -> f64 {
    signed_area_2d(pts).abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_parsing_supports_metric_imperial_and_chinese_units() {
        assert!((parse_length_mm("240").unwrap() - 240.0).abs() < 1e-9);
        assert!((parse_length_mm("240mm").unwrap() - 240.0).abs() < 1e-9);
        assert!((parse_length_mm("24cm").unwrap() - 240.0).abs() < 1e-9);
        assert!((parse_length_mm("3.3m").unwrap() - 3300.0).abs() < 1e-9);
        assert!((parse_length_mm("3.3米").unwrap() - 3300.0).abs() < 1e-9);
        assert!((parse_length_mm("150毫米").unwrap() - 150.0).abs() < 1e-9);
        assert!((parse_length_mm("10ft").unwrap() - 3048.0).abs() < 1e-9);
        assert!((parse_length_mm("12in").unwrap() - 304.8).abs() < 1e-9);
        assert!(parse_length_mm("").is_err());
        assert!(parse_length_mm("NaNm").is_err());
    }

    #[test]
    fn aligned_dims_enforce_64px_multiples_and_bounds() {
        let exact = AlignedDims::snap_to_64(1024, 768).unwrap();
        assert_eq!(
            exact,
            AlignedDims {
                canvas_w: 1024,
                canvas_h: 768,
                content_x: 0,
                content_y: 0,
                content_w: 1024,
                content_h: 768,
            }
        );
        let padded = AlignedDims::snap_to_64(1000, 750).unwrap();
        assert!(padded.is_valid());
        assert_eq!((padded.canvas_w, padded.canvas_h), (1024, 768));
        assert_eq!((padded.content_x, padded.content_y), (12, 9));
        assert!(AlignedDims::snap_to_64(0, 768).is_err());
        assert!(AlignedDims::snap_to_64(5000, 768).is_err());
    }

    #[test]
    fn dxf_lineweights_snap_to_valid_ac1015_table() {
        assert_eq!(snap_mm_to_dxf_370(0.0), 0);
        assert_eq!(snap_mm_to_dxf_370(0.18), 18);
        assert_eq!(snap_mm_to_dxf_370(0.24), 25);
        assert_eq!(snap_mm_to_dxf_370(0.50), 50);
        assert_eq!(snap_mm_to_dxf_370(2.0), 100);
        assert!(DXF_LINEWEIGHT_TABLE.contains(&snap_mm_to_dxf_370(0.37)));
    }

    #[test]
    fn shifted_shoelace_preserves_precision_far_from_origin() {
        let far = Vec2d::new(50_000_000.0, 50_000_000.0);
        let quad = vec![
            far,
            far + Vec2d::new(1000.0, 0.0),
            far + Vec2d::new(1000.0, 500.0),
            far + Vec2d::new(0.0, 500.0),
        ];
        assert!((polygon_area_2d(&quad) - 500_000.0).abs() < 1e-6);
    }
}
