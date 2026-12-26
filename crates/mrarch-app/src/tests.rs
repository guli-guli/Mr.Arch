use crate::graph_drawer::GraphCanvasState;
use crate::studio::{ActiveTool, AxisLock, SectionMode, StudioApp, StudioKey};
use crate::viewport_gl::{
    expand_clipped_line_segments, GlLineSegment, LINE_FRAG_GLSL, LINE_VERT_GLSL, MESH_FRAG_GLSL,
    MESH_VERT_GLSL,
};
use crate::watch::{FileWatcher, WatchEvent};
use mrarch_core::{BimElement, CameraPreset, Document, NprStyle, Op, Vec2d, Vec3d, WallJustification};
use mrarch_render::CameraState;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_file(tag: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("mrarch-app-test-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{tag}.mrarch.json"))
}

#[test]
fn glsl_150_shaders_enforce_strict_core_profile_and_no_legacy_syntax() {
    for (name, src) in [
        ("MESH_VERT_GLSL", MESH_VERT_GLSL),
        ("MESH_FRAG_GLSL", MESH_FRAG_GLSL),
        ("LINE_VERT_GLSL", LINE_VERT_GLSL),
        ("LINE_FRAG_GLSL", LINE_FRAG_GLSL),
    ] {
        assert!(
            src.trim_start().starts_with("#version 150"),
            "{name} must start with #version 150"
        );
        assert!(!src.contains("attribute "), "{name} uses legacy attribute");
        assert!(!src.contains("varying "), "{name} uses legacy varying");
        assert!(
            !src.contains("gl_FragColor"),
            "{name} uses legacy gl_FragColor"
        );
        assert!(
            !src.contains("texture2D("),
            "{name} uses legacy texture2D"
        );
    }

    assert!(MESH_FRAG_GLSL.contains("out vec4 out_color;"));
    assert!(LINE_FRAG_GLSL.contains("out vec4 out_color;"));
    assert!(MESH_VERT_GLSL.contains("gl_ClipDistance[0]"));

    // Verify viewport_gl.rs source never uses glVertexAttribDivisor or glLineWidth
    let gl_src = include_str!("viewport_gl.rs");
    assert!(!gl_src.contains("vertex_attrib_divisor"));
    assert!(!gl_src.contains("line_width("));
    assert!(gl_src.contains("bind_frag_data_location"));
}

#[test]
fn gpu_line_quad_expansion_emits_6_vertices_and_clips_near_plane() {
    let cam = CameraState {
        eye: Vec3d::new(0.0, -5000.0, 2000.0),
        target: Vec3d::new(0.0, 0.0, 1500.0),
        up_hint: Vec3d::Z,
        fov_deg: 45.0,
        orthographic: false,
        ortho_half_height: 3000.0,
        near: 100.0,
        far: 100_000.0,
    };
    let frame = cam.build_frame(16.0 / 9.0, Some(Vec3d::ZERO));

    let segs = vec![
        // 1. Fully visible segment in front of camera
        GlLineSegment {
            a: Vec3d::new(-1000.0, 0.0, 0.0),
            b: Vec3d::new(1000.0, 0.0, 0.0),
            color: [0.1, 0.1, 0.1, 1.0],
            width_px: 2.0,
            depth_bias: 0.001,
        },
        // 2. Segment crossing right through camera eye (behind -> front)
        GlLineSegment {
            a: Vec3d::new(0.0, -8000.0, 2000.0),
            b: Vec3d::new(0.0, 1000.0, 1500.0),
            color: [0.9, 0.2, 0.2, 1.0],
            width_px: 2.4,
            depth_bias: 0.001,
        },
        // 3. Segment completely behind camera (must be discarded)
        GlLineSegment {
            a: Vec3d::new(-500.0, -9000.0, 2000.0),
            b: Vec3d::new(500.0, -7000.0, 2000.0),
            color: [0.0, 0.0, 0.0, 1.0],
            width_px: 1.5,
            depth_bias: 0.0,
        },
    ];

    let verts = expand_clipped_line_segments(&segs, &frame, [1280.0, 720.0], 1e-3);
    assert_eq!(
        verts.len(),
        12,
        "2 visible/clipped segments must expand into 12 triangle vertices (6 each)"
    );
    for v in &verts {
        assert!(v.ndc_pos.iter().all(|x| x.is_finite()));
        assert!(v.ndc_pos[0].abs() < 1e4 && v.ndc_pos[1].abs() < 1e4);
    }
}

#[test]
fn headless_studio_alt_1_to_4_switches_styles_without_hijacking_vcb_digits() {
    let mut app = StudioApp::new_headless(Document::new("Shortcut Test"));
    assert_eq!(app.style, NprStyle::TechnicalPen);

    // Bare digits 1..4 must NOT switch NPR style (reserved for VCB numeric entry)
    for k in [
        StudioKey::Digit1,
        StudioKey::Digit2,
        StudioKey::Digit3,
        StudioKey::Digit4,
    ] {
        assert!(!app.handle_shortcut(k, false, false, false, false));
        assert_eq!(app.style, NprStyle::TechnicalPen);
    }

    // Typing digits directly populates VCB buffer cleanly
    for ch in ['3', '3', '0', '0'] {
        assert!(app.handle_vcb_text_char(ch, false));
    }
    assert_eq!(app.vcb_input, "3300");
    assert_eq!(app.style, NprStyle::TechnicalPen);

    // Alt+1..4 switches all 4 NPR styles cleanly
    assert!(app.handle_shortcut(StudioKey::Digit2, true, false, false, false));
    assert_eq!(app.style, NprStyle::InkWashAo);
    assert!(app.handle_shortcut(StudioKey::Digit3, true, false, false, false));
    assert_eq!(app.style, NprStyle::Blueprint);
    assert!(app.handle_shortcut(StudioKey::Digit4, true, false, false, false));
    assert_eq!(app.style, NprStyle::ClayStudio);
    assert!(app.handle_shortcut(StudioKey::Digit1, true, false, false, false));
    assert_eq!(app.style, NprStyle::TechnicalPen);
}

#[test]
fn headless_studio_voice_ptt_respects_text_input_focus() {
    let mut app = StudioApp::new_headless(Document::new("Voice Focus Test"));
    assert!(!app.voice_ptt_active);

    // While typing in command bar or another text input, V must NOT toggle voice PTT
    assert!(!app.handle_shortcut(StudioKey::KeyV, false, false, false, true));
    assert!(!app.voice_ptt_active);

    // When viewport has focus, V toggles PTT on and off
    assert!(app.handle_shortcut(StudioKey::KeyV, false, false, false, false));
    assert!(app.voice_ptt_active);
    assert!(app.handle_shortcut(StudioKey::KeyV, false, false, false, false));
    assert!(!app.voice_ptt_active);
}

#[test]
fn headless_studio_command_bar_autocomplete_execution_and_undo_redo() {
    let mut app = StudioApp::new_headless(Document::new("Cmd Test"));
    app.command_input = "wa".into();
    let sugs = app.autocomplete_suggestions();
    assert!(sugs.iter().any(|(cmd, _)| *cmd == "wall"));

    app.submit_command("wall 0 0 6m 0 3.3m").unwrap();
    app.submit_command("slab 6m 4.5m 200mm").unwrap();
    assert_eq!(app.doc.elements.len(), 2);
    assert_eq!(app.cached_meshes.len(), 2);
    assert!(app.dirty);

    // Cmd+Z undo, Cmd+Shift+Z redo
    assert!(app.handle_shortcut(StudioKey::KeyZ, false, true, false, false));
    assert_eq!(app.doc.elements.len(), 1);
    assert!(app.handle_shortcut(StudioKey::KeyZ, false, true, true, false));
    assert_eq!(app.doc.elements.len(), 2);
}

#[test]
fn headless_studio_vcb_wall_and_axis_lock_workflow() {
    let mut app = StudioApp::new_headless(Document::new("VCB Wall"));
    app.active_tool = ActiveTool::Wall;

    // ArrowLeft locks Y axis
    assert!(app.handle_shortcut(StudioKey::ArrowLeft, false, false, false, false));
    assert_eq!(app.axis_lock, AxisLock::Y);

    for ch in "4.5m".chars() {
        assert!(app.handle_vcb_text_char(ch, false));
    }
    assert!(app.handle_shortcut(StudioKey::Enter, false, false, false, false));
    assert_eq!(app.doc.elements.len(), 1);
    let wall = app.doc.elements.values().next().unwrap();
    match wall {
        BimElement::Wall { start, end, .. } => {
            assert_eq!(*start, Vec2d::ZERO);
            assert!((end.y - 4500.0).abs() < 1e-6);
        }
        other => panic!("Expected Wall, got {other:?}"),
    }
}

#[test]
fn headless_studio_section_mode_and_png_svg_export() {
    let mut app = StudioApp::new_headless(Document::new("Export Test"));
    app.submit_command("demo").unwrap();
    app.style = NprStyle::Blueprint;
    app.set_section_mode(SectionMode::ZCutPlan, 1500.0);
    assert!(app.doc.section_plane.enabled);

    let png = app.export_png_bytes(512, 384).unwrap();
    assert!(png.len() > 24);
    assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
    let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
    assert_eq!((w, h), (512, 384));
    assert_eq!(w % 64, 0);
    assert_eq!(h % 64, 0);

    let svg = app.export_svg_string(512, 384).unwrap();
    assert!(svg.contains(r#"<g id="poche-cut""#));
    assert!(svg.contains("#FFD166"));
}

#[test]
fn gh_graph_drawer_bakes_pavilion_into_document() {
    let mut doc = Document::new("GH Bake");
    let mut graph = GraphCanvasState::default_pavilion_graph();
    graph.nodes[0].slider.as_mut().unwrap().value = 7200.0;
    let msg = graph.bake_to_document(&mut doc).unwrap();
    assert!(msg.contains("7200"));
    // 1 slab + 4 walls + 1 gable roof = 6 elements
    assert_eq!(doc.elements.len(), 6);
    assert!(doc.gross_floor_area_m2() > 30.0);
}

#[test]
fn file_watcher_detects_same_mtime_same_length_rewrite_via_content_digest() {
    let path = temp_file("same-mtime-digest");
    let mut doc = Document::new("Name01");
    doc.save_atomic(&path).unwrap();

    let mut watcher = FileWatcher::new(&path);
    assert!(matches!(watcher.poll_now(false), WatchEvent::NoChange));

    // Rewrite with IDENTICAL byte length ("Name01" -> "Name02") immediately within same filesystem tick
    let orig_len = fs::metadata(&path).unwrap().len();
    doc.metadata.project_name = "Name02".into();
    let json = serde_json::to_vec_pretty(&doc).unwrap();
    assert_eq!(json.len() as u64, orig_len);
    fs::write(&path, &json).unwrap();

    match watcher.poll_now(false) {
        WatchEvent::Reloaded(reloaded) => {
            assert_eq!(reloaded.metadata.project_name, "Name02");
        }
        other => panic!("Expected Reloaded via content digest, got {other:?}"),
    }

    let _ = fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn file_watcher_skips_self_save_guards_dirty_edits_and_preserves_camera_and_selection() {
    let path = temp_file("self-save-and-dirty-guard");
    let mut doc = Document::new("Watch Studio");
    doc.apply_op(Op::AddElement {
        element: BimElement::Wall {
            id: 1,
            name: "Wall 1".into(),
            story_id: 1,
            layer: "Walls".into(),
            start: Vec2d::ZERO,
            end: Vec2d::new(5000.0, 0.0),
            thickness_mm: 240.0,
            height_mm: 3300.0,
            base_offset_mm: 0.0,
            justification: WallJustification::Center,
            exterior_side_left: false,
            material: "Concrete".into(),
        },
    })
    .unwrap();
    doc.save_atomic(&path).unwrap();

    let mut app = StudioApp::new_headless(doc);
    app.watch_file(&path);
    app.doc.active_selection = vec![1, 999]; // 1 exists, 999 does not
    let custom_cam = CameraState::from_preset(
        CameraPreset::Custom {
            eye: Vec3d::new(9999.0, -7777.0, 4444.0),
            target: Vec3d::new(2500.0, 0.0, 1500.0),
            fov_deg: 42.0,
            orthographic: false,
        },
        None,
        16.0 / 9.0,
    );
    app.camera = custom_cam;

    // 1. Self-save must be skipped cleanly via writer_nonce
    app.save_current_file().unwrap();
    app.poll_watcher_now();
    assert!(app.pending_external_doc.is_none());

    // 2. External modification while local buffer is DIRTY must NOT silently overwrite
    app.dirty = true;
    let mut ext = Document::load(&path).unwrap();
    ext.metadata.project_name = "External Rev A".into();
    ext.writer_nonce += 50;
    ext.save_atomic(&path).unwrap();

    app.poll_watcher_now();
    assert_eq!(app.doc.metadata.project_name, "Watch Studio");
    assert!(app.pending_external_doc.is_some());

    // 3. External modification while local buffer is CLEAN reloads, preserves camera & valid selection
    app.dirty = false;
    app.pending_external_doc = None;
    ext.metadata.project_name = "External Rev B".into();
    ext.writer_nonce += 1;
    ext.save_atomic(&path).unwrap();

    app.poll_watcher_now();
    assert_eq!(app.doc.metadata.project_name, "External Rev B");
    assert_eq!(app.camera, custom_cam, "Camera must be preserved on reload");
    assert_eq!(
        app.doc.active_selection,
        vec![1],
        "Valid selection ID #1 kept, missing #999 dropped"
    );

    let _ = fs::remove_dir_all(path.parent().unwrap());
}
