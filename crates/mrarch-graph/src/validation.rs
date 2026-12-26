use super::*;

impl PortValue {
    pub(super) fn validate(&self, port: &str) -> Result<()> {
        if self.finite() {
            Ok(())
        } else {
            Err(GraphError::Input(format!("non-finite value on {port}")))
        }
    }

    fn finite(&self) -> bool {
        match self {
            Self::Number(x) => x.is_finite(),
            Self::Vec2(p) => p.is_finite(),
            Self::Vec3(p) => p.is_finite(),
            Self::Polyline(p) => p.iter().all(|q| q.is_finite()),
            Self::List(l) => l.iter().all(Self::finite),
            Self::Element(e) => finite_element(e),
            Self::Mesh(m) => finite_mesh(m),
            Self::Bool(_) | Self::Text(_) | Self::Int(_) => true,
        }
    }
}

fn finite_mesh(m: &BodyMesh) -> bool {
    m.vertices.iter().chain(&m.normals).all(|p| p.is_finite())
        && m.faces.iter().all(|f| {
            f.normal.is_finite()
                && f.outer_loop
                    .iter()
                    .chain(f.holes.iter().flatten())
                    .all(|p| p.is_finite())
        })
        && m.edges.iter().all(|e| {
            e.a.is_finite()
                && e.b.is_finite()
                && e.normal_a
                    .into_iter()
                    .chain(e.normal_b)
                    .all(|n| n.is_finite())
        })
}

fn finite_element(e: &BimElement) -> bool {
    use BimElement::*;
    match e {
        Wall {
            start,
            end,
            thickness_mm,
            height_mm,
            base_offset_mm,
            ..
        } => {
            start.is_finite()
                && end.is_finite()
                && thickness_mm.is_finite()
                && height_mm.is_finite()
                && base_offset_mm.is_finite()
        }
        Opening {
            offset_along_mm,
            width_mm,
            height_mm,
            sill_height_mm,
            ..
        } => {
            offset_along_mm.is_finite()
                && width_mm.is_finite()
                && height_mm.is_finite()
                && sill_height_mm.is_finite()
        }
        Slab {
            outer_loop,
            holes,
            thickness_mm,
            offset_mm,
            ..
        } => {
            outer_loop
                .iter()
                .chain(holes.iter().flatten())
                .all(|p| p.is_finite())
                && thickness_mm.is_finite()
                && offset_mm.is_finite()
        }
        Column {
            center,
            width_mm,
            depth_mm,
            height_mm,
            ..
        } => {
            center.is_finite()
                && width_mm.is_finite()
                && depth_mm.is_finite()
                && height_mm.is_finite()
        }
        Roof {
            footprint,
            thickness_mm,
            base_elevation_mm,
            roof_kind,
            ..
        } => {
            footprint.iter().all(|p| p.is_finite())
                && thickness_mm.is_finite()
                && base_elevation_mm.is_finite()
                && match roof_kind {
                    RoofKind::Flat => true,
                    RoofKind::Gable {
                        pitch_deg,
                        overhang_mm,
                        ..
                    }
                    | RoofKind::Shed {
                        pitch_deg,
                        overhang_mm,
                    } => pitch_deg.is_finite() && overhang_mm.is_finite(),
                }
        }
        Stair {
            start,
            end,
            width_mm,
            total_rise_mm,
            slab_thickness_mm,
            ..
        } => {
            start.is_finite()
                && end.is_finite()
                && width_mm.is_finite()
                && total_rise_mm.is_finite()
                && slab_thickness_mm.is_finite()
        }
        Room { boundary, .. } => boundary.iter().all(|p| p.is_finite()),
        DirectSolid { mesh, .. } => finite_mesh(mesh),
        NurbsSurface { surface, .. } => {
            surface.thickness_mm.is_finite()
                && surface.control_grid.iter().flatten().all(|p| p.is_finite())
                && surface.weight_grid.iter().flatten().all(|w| w.is_finite())
                && surface.knots_u.iter().all(|k| k.is_finite())
                && surface.knots_v.iter().all(|k| k.is_finite())
        }
    }
}
