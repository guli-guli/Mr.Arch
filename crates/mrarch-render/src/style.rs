//! 4 Signature Architectural 3D-to-2D ("三渲二") NPR palettes and shading profiles.

use mrarch_core::{ElementCategory, NprStyle};

/// Color palette and lineweight specification for each `NprStyle`.
#[derive(Debug, Clone, Copy)]
pub struct StylePalette {
    pub style: NprStyle,
    /// Outer margin / paper canvas background.
    pub background: [u8; 3],
    /// Secondary gradient bottom color (used for ClayStudio cyclorama).
    pub background_bottom: [u8; 3],
    /// Ground meter grid line color and opacity (`0.0..=1.0`).
    pub grid_rgb: [u8; 3],
    pub grid_alpha: f32,
    pub grid_dashed: bool,
    /// Ground cast sun shadow color and opacity.
    pub shadow_rgb: [u8; 3],
    pub shadow_alpha: f32,
    pub shadow_soft: bool,
    /// Edge stroke palette & widths (in logical pixels, before 2× SSAA).
    pub section_cut_rgb: [u8; 3],
    pub section_cut_px: f32,
    pub silhouette_rgb: [u8; 3],
    pub silhouette_px: f32,
    pub crease_rgb: [u8; 3],
    pub crease_px: f32,
    pub boundary_rgb: [u8; 3],
    pub boundary_px: f32,
    /// Subtle NURBS isoparametric curve stroke color, width, and opacity (lighter & thinner than creases).
    pub isocurve_rgb: [u8; 3],
    pub isocurve_px: f32,
    pub isocurve_alpha: f32,
    /// Poché section-cut cap fill and optional hatch line color.
    pub poche_fill_rgb: [u8; 3],
    pub poche_hatch_rgb: Option<[u8; 3]>,
    /// Title block text / rule line colors.
    pub title_fg_rgb: [u8; 3],
    pub title_bg_rgb: [u8; 3],
    pub title_rule_rgb: [u8; 3],
    /// Subtle procedural vellum grain amplitude (RGB units).
    pub paper_grain: f32,
    /// Hand-inked micro corner overshoot length (logical pixels).
    pub overshoot_px: f32,
    /// Contact darkening strength near `z = ground_z`.
    pub contact_ao_strength: f32,
    /// Directional sun + sky hemisphere shading intensity.
    pub sun_contrast: f32,
    pub sky_tint: [f32; 3],
    pub sun_tint: [f32; 3],
}

impl StylePalette {
    pub fn for_style(style: NprStyle) -> Self {
        match style {
            // 1. TechnicalPen: Rhino Make2D / ETH Line Drawing
            NprStyle::TechnicalPen => Self {
                style,
                background: [0xFA, 0xF9, 0xF5],
                background_bottom: [0xFA, 0xF9, 0xF5],
                grid_rgb: [0xC8, 0xCC, 0xD0],
                grid_alpha: 0.72,
                grid_dashed: true,
                shadow_rgb: [0x1C, 0x20, 0x26],
                shadow_alpha: 0.12,
                shadow_soft: false,
                section_cut_rgb: [0x14, 0x14, 0x14],
                section_cut_px: 2.4,
                silhouette_rgb: [0x11, 0x13, 0x15],
                silhouette_px: 1.75,
                crease_rgb: [0x2C, 0x30, 0x36],
                crease_px: 0.95,
                boundary_rgb: [0x1C, 0x20, 0x24],
                boundary_px: 1.25,
                isocurve_rgb: [0x6E, 0x6A, 0x62],
                isocurve_px: 0.55,
                isocurve_alpha: 0.52,
                poche_fill_rgb: [0x2A, 0x2A, 0x2E],
                poche_hatch_rgb: None,
                title_fg_rgb: [0x1C, 0x1E, 0x22],
                title_bg_rgb: [0xFA, 0xF9, 0xF5],
                title_rule_rgb: [0x2A, 0x2E, 0x34],
                paper_grain: 0.0,
                overshoot_px: 0.0,
                contact_ao_strength: 0.04,
                sun_contrast: 0.14,
                sky_tint: [0.96, 0.98, 1.00],
                sun_tint: [1.02, 1.00, 0.96],
            },

            // 2. InkWashAo: 水墨硫酸纸 / Atmospheric Vellum Wash
            NprStyle::InkWashAo => Self {
                style,
                background: [0xF3, 0xEF, 0xE6],
                background_bottom: [0xEC, 0xE6, 0xDA],
                grid_rgb: [0xB9, 0xB1, 0xA4],
                grid_alpha: 0.45,
                grid_dashed: true,
                shadow_rgb: [0x24, 0x22, 0x20],
                shadow_alpha: 0.24,
                shadow_soft: true,
                section_cut_rgb: [0x16, 0x14, 0x12],
                section_cut_px: 2.6,
                silhouette_rgb: [0x1E, 0x1C, 0x1A],
                silhouette_px: 1.85,
                crease_rgb: [0x36, 0x32, 0x2E],
                crease_px: 1.05,
                boundary_rgb: [0x24, 0x21, 0x1E],
                boundary_px: 1.35,
                isocurve_rgb: [0x78, 0x70, 0x66],
                isocurve_px: 0.60,
                isocurve_alpha: 0.48,
                poche_fill_rgb: [0x28, 0x25, 0x22],
                poche_hatch_rgb: Some([0x40, 0x3B, 0x36]),
                title_fg_rgb: [0x22, 0x1F, 0x1B],
                title_bg_rgb: [0xF3, 0xEF, 0xE6],
                title_rule_rgb: [0x38, 0x33, 0x2D],
                paper_grain: 5.5,
                overshoot_px: 4.0,
                contact_ao_strength: 0.28,
                sun_contrast: 0.34,
                sky_tint: [0.86, 0.91, 0.98],
                sun_tint: [1.06, 1.01, 0.91],
            },

            // 3. Blueprint: Cyanotype Construction Blueprint
            NprStyle::Blueprint => Self {
                style,
                background: [0x0D, 0x2B, 0x45],
                background_bottom: [0x0A, 0x22, 0x38],
                grid_rgb: [0x1D, 0x4B, 0x73],
                grid_alpha: 0.85,
                grid_dashed: false,
                shadow_rgb: [0x05, 0x14, 0x22],
                shadow_alpha: 0.34,
                shadow_soft: false,
                section_cut_rgb: [0xFF, 0xD1, 0x66],
                section_cut_px: 2.5,
                silhouette_rgb: [0xEB, 0xF6, 0xFF],
                silhouette_px: 1.7,
                crease_rgb: [0x66, 0xC7, 0xF4],
                crease_px: 1.0,
                boundary_rgb: [0xB8, 0xE4, 0xFC],
                boundary_px: 1.25,
                isocurve_rgb: [0x7A, 0xD7, 0xF8],
                isocurve_px: 0.55,
                isocurve_alpha: 0.54,
                poche_fill_rgb: [0xB8, 0x82, 0x1E],
                poche_hatch_rgb: Some([0xFF, 0xD1, 0x66]),
                title_fg_rgb: [0xEB, 0xF6, 0xFF],
                title_bg_rgb: [0x0A, 0x22, 0x38],
                title_rule_rgb: [0x66, 0xC7, 0xF4],
                paper_grain: 1.5,
                overshoot_px: 0.0,
                contact_ao_strength: 0.12,
                sun_contrast: 0.22,
                sky_tint: [0.85, 0.95, 1.08],
                sun_tint: [1.05, 1.08, 1.12],
            },

            // 4. ClayStudio: Museum Plaster Massing Model
            NprStyle::ClayStudio => Self {
                style,
                background: [0xE8, 0xE5, 0xDF],
                background_bottom: [0xD9, 0xD4, 0xCC],
                grid_rgb: [0xC5, 0xC0, 0xB8],
                grid_alpha: 0.42,
                grid_dashed: false,
                shadow_rgb: [0x3A, 0x38, 0x36],
                shadow_alpha: 0.28,
                shadow_soft: false,
                section_cut_rgb: [0x26, 0x24, 0x22],
                section_cut_px: 2.2,
                silhouette_rgb: [0x3E, 0x3C, 0x38],
                silhouette_px: 1.25,
                crease_rgb: [0x4A, 0x48, 0x44],
                crease_px: 0.85,
                boundary_rgb: [0x44, 0x42, 0x3E],
                boundary_px: 1.0,
                isocurve_rgb: [0x7C, 0x78, 0x70],
                isocurve_px: 0.50,
                isocurve_alpha: 0.46,
                poche_fill_rgb: [0x38, 0x36, 0x33],
                poche_hatch_rgb: None,
                title_fg_rgb: [0x34, 0x32, 0x2E],
                title_bg_rgb: [0xE4, 0xE0, 0xD9],
                title_rule_rgb: [0x5A, 0x56, 0x50],
                paper_grain: 2.0,
                overshoot_px: 0.0,
                contact_ao_strength: 0.34,
                sun_contrast: 0.42,
                sky_tint: [0.88, 0.93, 1.02],
                sun_tint: [1.08, 1.02, 0.93],
            },
        }
    }

    /// Computes base RGBA albedo (`[r, g, b, a]` in `0.0..=1.0`) for an architectural element category.
    pub fn material_base_rgba(&self, category: ElementCategory, element_rgba: [u8; 4]) -> [f32; 4] {
        let el = [
            f32::from(element_rgba[0]) / 255.0,
            f32::from(element_rgba[1]) / 255.0,
            f32::from(element_rgba[2]) / 255.0,
            f32::from(element_rgba[3]) / 255.0,
        ];

        match self.style {
            NprStyle::TechnicalPen => match category {
                ElementCategory::Glazing => [
                    0xB8 as f32 / 255.0,
                    0xD4 as f32 / 255.0,
                    0xE8 as f32 / 255.0,
                    0.62,
                ],
                ElementCategory::DoorLeaf | ElementCategory::Roof => blend3(
                    [
                        0xC9 as f32 / 255.0,
                        0xA7 as f32 / 255.0,
                        0x7D as f32 / 255.0,
                    ],
                    el,
                    0.18,
                    1.0,
                ),
                ElementCategory::Slab => blend3(
                    [
                        0xE3 as f32 / 255.0,
                        0xDF as f32 / 255.0,
                        0xD6 as f32 / 255.0,
                    ],
                    el,
                    0.15,
                    1.0,
                ),
                ElementCategory::Column => blend3(
                    [
                        0xDC as f32 / 255.0,
                        0xD8 as f32 / 255.0,
                        0xCF as f32 / 255.0,
                    ],
                    el,
                    0.15,
                    1.0,
                ),
                _ => blend3(
                    [
                        0xEA as f32 / 255.0,
                        0xE7 as f32 / 255.0,
                        0xE0 as f32 / 255.0,
                    ],
                    el,
                    0.16,
                    1.0,
                ),
            },
            NprStyle::InkWashAo => match category {
                ElementCategory::Glazing => [0.68, 0.78, 0.85, 0.56],
                ElementCategory::DoorLeaf | ElementCategory::Roof => {
                    blend3([0.74, 0.64, 0.52], el, 0.22, 1.0)
                }
                ElementCategory::Slab => blend3([0.85, 0.82, 0.76], el, 0.14, 1.0),
                _ => blend3([0.90, 0.87, 0.81], el, 0.15, 1.0),
            },
            NprStyle::Blueprint => match category {
                ElementCategory::Glazing => [0.16, 0.45, 0.68, 0.52],
                ElementCategory::Roof => [
                    0x15 as f32 / 255.0,
                    0x45 as f32 / 255.0,
                    0x6E as f32 / 255.0,
                    0.90,
                ],
                _ => [
                    0x12 as f32 / 255.0,
                    0x3C as f32 / 255.0,
                    0x61 as f32 / 255.0,
                    0.92,
                ],
            },
            NprStyle::ClayStudio => match category {
                ElementCategory::Glazing => [0.64, 0.75, 0.84, 0.58],
                ElementCategory::DoorLeaf | ElementCategory::Roof => [0.76, 0.65, 0.53, 1.0],
                ElementCategory::Slab => [0.85, 0.83, 0.79, 1.0],
                ElementCategory::Column => [0.87, 0.85, 0.82, 1.0],
                _ => [0.91, 0.89, 0.86, 1.0],
            },
        }
    }

    /// Formats an `[u8; 3]` color as `#RRGGBB`.
    pub fn hex(rgb: [u8; 3]) -> String {
        format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
    }
}

#[inline]
fn blend3(base: [f32; 3], tint: [f32; 4], w: f32, alpha: f32) -> [f32; 4] {
    [
        base[0] * (1.0 - w) + tint[0] * w,
        base[1] * (1.0 - w) + tint[1] * w,
        base[2] * (1.0 - w) + tint[2] * w,
        alpha,
    ]
}

/// Deterministic fast integer hash noise in `[-1.0, 1.0]` for vellum paper grain.
#[inline]
pub fn paper_grain_signed(x: u32, y: u32) -> f32 {
    let mut h = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    let u01 = (h & 0xFFFF) as f32 / 65535.0;
    u01 * 2.0 - 1.0
}
