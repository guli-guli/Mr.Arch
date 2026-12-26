use super::*;
use NodeKind::*;
use PortValue::{Int as I, Number as N, Text as T, Vec2 as P};

fn node(g: &mut NodeGraph, kind: NodeKind, inputs: Vec<(&str, PortValue)>) -> u64 {
    let id = g.add_node(kind);
    for (k, v) in inputs {
        g.set_input(id, k, v).unwrap();
    }
    id
}
/// A deep veranda around a recessed water court. The two wall runs are
/// outboard of the post grid, keeping the sliding screens clear of the timber.
pub fn preset_courtyard_pavilion_graph() -> NodeGraph {
    let mut g = NodeGraph::new("Mist Courtyard Pavilion · 云栖庭院茶亭");
    g.graph_id = "mist-courtyard-pavilion".into();
    let height = node(&mut g, NumberSlider, vec![("value", N(3300.))]);
    let pitch = node(&mut g, NumberSlider, vec![("value", N(15.))]);
    let rect = |g: &mut NodeGraph, x, y, w, d| {
        node(
            g,
            Rect2D,
            vec![
                ("origin", P(Vec2d::new(x, y))),
                ("width", N(w)),
                ("depth", N(d)),
            ],
        )
    };
    let deck = rect(&mut g, -1500., -1500., 15000., 10200.);
    let court = rect(&mut g, 4550., 1900., 2900., 3400.);
    let slab = node(
        &mut g,
        SlabNode,
        vec![
            ("thickness", N(260.)),
            ("name", T("Floating limestone terrace".into())),
        ],
    );
    g.connect(deck, slab, "curve").unwrap();
    g.connect(court, slab, "holes").unwrap();
    let grid = node(
        &mut g,
        ColumnGridNode,
        vec![
            ("nx", I(4)),
            ("ny", I(3)),
            ("dx", N(4000.)),
            ("dy", N(3600.)),
            ("width", N(260.)),
            ("name", T("Cedar".into())),
        ],
    );
    g.connect(height, grid, "height").unwrap();
    let frame = rect(&mut g, 0., 0., 12000., 7200.);
    let roof = node(
        &mut g,
        RoofNode,
        vec![
            ("overhang", N(1120.)),
            ("thickness", N(170.)),
            ("material", T("Charcoal tile".into())),
            ("name", T("Folded eaves".into())),
        ],
    );
    g.connect(frame, roof, "curve").unwrap();
    g.connect(height, roof, "base").unwrap();
    g.connect(pitch, roof, "pitch_deg").unwrap();
    for (a, b, k, n, width, h, sill) in [
        (
            (12500., 7700.),
            (-500., 7700.),
            "Window",
            5,
            2050.,
            2050.,
            480.,
        ),
        (
            (-500., 7700.),
            (-500., -500.),
            "Archway",
            3,
            1950.,
            2600.,
            0.,
        ),
        (
            (12500., -500.),
            (12500., 7700.),
            "Door",
            2,
            1450.,
            2450.,
            0.,
        ),
    ] {
        let wall = node(
            &mut g,
            WallNode,
            vec![
                ("start", P(a.into())),
                ("end", P(b.into())),
                ("name", T("Lime plaster screen".into())),
                ("thickness", N(180.)),
            ],
        );
        g.connect(height, wall, "height").unwrap();
        let openings = node(
            &mut g,
            OpeningArrayNode,
            vec![
                ("kind", T(k.into())),
                ("name", T(k.into())),
                ("count", I(n)),
                ("width", N(width)),
                ("height", N(h)),
                ("sill", N(sill)),
            ],
        );
        g.connect(wall, openings, "host").unwrap();
    }
    let tea = rect(&mut g, 180., 180., 3600., 6840.);
    let room = node(&mut g, RoomNode, vec![("name", T("茶室".into()))]);
    g.connect(tea, room, "curve").unwrap();
    g
}

/// A 14 m timber canopy with a lifted crown over a recessed water court.
/// The eave slider drives the bearing height and both cedar colonnades.
pub fn preset_nurbs_vault_pavilion_graph() -> NodeGraph {
    let mut g = NodeGraph::new("Water Court · Timber Vault");
    g.graph_id = "mist-water-court-vault".into();
    let eave = node(&mut g, NumberSlider, vec![("value", N(3300.))]);
    let crown = node(&mut g, NumberSlider, vec![("value", N(1050.))]);
    let deck = node(
        &mut g,
        Rect2D,
        vec![
            ("origin", P(Vec2d::new(-650., -600.))),
            ("width", N(15300.)),
            ("depth", N(10200.)),
        ],
    );
    let pool = node(
        &mut g,
        Rect2D,
        vec![
            ("origin", P(Vec2d::new(4500., 2600.))),
            ("width", N(5000.)),
            ("depth", N(3800.)),
        ],
    );
    let terrace = node(
        &mut g,
        SlabNode,
        vec![
            ("name", T("Water court terrace".into())),
            ("material", T("Honed limestone".into())),
            ("thickness", N(280.)),
        ],
    );
    g.connect(deck, terrace, "curve").unwrap();
    g.connect(pool, terrace, "holes").unwrap();
    let grid = node(
        &mut g,
        ColumnGridNode,
        vec![
            ("origin", P(Vec2d::new(700., 150.))),
            ("nx", I(5)),
            ("ny", I(2)),
            ("dx", N(3150.)),
            ("dy", N(8700.)),
            ("width", N(300.)),
            ("circular", PortValue::Bool(true)),
            ("name", T("Cedar".into())),
            ("material", T("Western red cedar".into())),
        ],
    );
    let shell = node(
        &mut g,
        NurbsVaultRoofNode,
        vec![
            ("width", N(14000.)),
            ("depth", N(9000.)),
            ("rise", N(1800.)),
            ("thickness", N(150.)),
            ("material", T("Laminated cedar".into())),
            ("name", T("Water court vault".into())),
        ],
    );
    g.connect(eave, grid, "height").unwrap();
    g.connect(eave, shell, "base").unwrap();
    g.connect(crown, shell, "crown").unwrap();
    node(
        &mut g,
        RoomNode,
        vec![
            ("name", T("Tea gallery".into())),
            (
                "curve",
                PortValue::Polyline(Document::rect_loop(450., 550., 3650., 7900.)),
            ),
        ],
    );
    g
}
