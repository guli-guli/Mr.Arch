use crate::graph_drawer::GraphCanvasState;
use crate::studio::{
    handle_studio_hotkey, ActiveTool, AxisLock, OSnapState, SectionMode, StudioApp, StudioKey,
    TeamworkStatus, TeamworkUiBridge, ViewportLayout, ViewportPane, SKETCHUP_SHORTCUTS,
};
use crate::viewport_gl::{
    build_gl_line_segments, build_gl_mesh_buffers, expand_clipped_line_segments, GlLineSegment,
    LINE_FRAG_GLSL, LINE_VERT_GLSL, MESH_FRAG_GLSL, MESH_VERT_GLSL,
};
use crate::watch::{FileWatcher, WatchEvent};
use mrarch_core::{
    BimElement, BodyMesh, CameraPreset, Document, EdgeKind, ElementCategory, ElementId,
    FeatureEdge, NprStyle, Op, SectionPlane, Vec2d, Vec3d, WallJustification,
};
use mrarch_render::{clip_bodies_for_render, CameraState, StylePalette};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_file(tag: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "mrarch-app-test-{}-{nanos}-{seq}",
        std::process::id()
    ));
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
        assert!(!src.contains("texture2D("), "{name} uses legacy texture2D");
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

#[test]
fn file_watcher_handles_colliding_sequential_nonces_and_retries_after_transient_error() {
    let path = temp_file("nonce-collision-and-retry");
    let mut initial = Document::new("Base");
    initial.save_atomic(&path).unwrap(); // writer_nonce = 1

    // Both Studio A and External CLI B start from the SAME on-disk document (writer_nonce = 1)
    let doc_a = Document::load(&path).unwrap();
    let mut doc_b = Document::load(&path).unwrap();
    assert_eq!(doc_a.writer_nonce, 1);
    assert_eq!(doc_b.writer_nonce, 1);

    let mut app_a = StudioApp::new_headless(doc_a);
    app_a.watch_file(&path);

    // Studio A saves once -> writer_nonce becomes 2
    app_a.doc.metadata.project_name = "Studio A Edit".into();
    app_a.save_current_file().unwrap();
    assert_eq!(app_a.doc.writer_nonce, 2);
    // Immediate poll skips true self-save (nonce == 2 AND digest matches)
    app_a.poll_watcher_now();
    assert_eq!(app_a.doc.metadata.project_name, "Studio A Edit");

    // External B also saves from its nonce=1 copy -> writer_nonce ALSO becomes 2!
    doc_b.metadata.project_name = "External B Edit With Colliding Nonce 2".into();
    doc_b.save_atomic(&path).unwrap();
    assert_eq!(doc_b.writer_nonce, 2);

    // Studio A MUST detect B's external update despite colliding writer_nonce == 2!
    app_a.poll_watcher_now();
    assert_eq!(
        app_a.doc.metadata.project_name,
        "External B Edit With Colliding Nonce 2"
    );

    // Transient mid-write parse failure must NOT latch fingerprint; next poll must retry & succeed
    let good_bytes = fs::read(&path).unwrap();
    fs::write(&path, b"{ truncated json").unwrap();
    let mut watcher = app_a.watcher.take().unwrap();
    assert!(matches!(watcher.poll_now(false), WatchEvent::Error(_)));

    // External writer finishes writing valid update (even with same byte length or fresh JSON)
    let mut doc_c: Document = serde_json::from_slice(&good_bytes).unwrap();
    doc_c.metadata.project_name = "Recovered After Transient Error".into();
    doc_c.save_atomic(&path).unwrap();
    match watcher.poll_now(false) {
        WatchEvent::Reloaded(reloaded) => {
            assert_eq!(
                reloaded.metadata.project_name,
                "Recovered After Transient Error"
            );
        }
        other => panic!("Expected retry Reloaded after transient error, got {other:?}"),
    }

    let _ = fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn conflict_state_blocks_blind_save_until_explicit_resolution() {
    let path = temp_file("conflict-save-guard");
    let mut initial = Document::new("Shared Project");
    initial.save_atomic(&path).unwrap();

    let mut app = StudioApp::new_headless(Document::load(&path).unwrap());
    app.watch_file(&path);

    // Local dirty edit in Studio
    app.submit_command("WA 0,0 5000,0").unwrap();
    assert!(app.dirty);

    // External save arrives on disk
    let mut ext = Document::load(&path).unwrap();
    ext.metadata.project_name = "External Author B".into();
    ext.save_atomic(&path).unwrap();

    // Poll detects conflict without overwriting local buffer
    app.poll_watcher_now();
    assert!(app.pending_external_doc.is_some());

    // Blind Cmd+S MUST be blocked and disk file MUST remain External Author B
    assert!(app.save_current_file().is_err());
    assert_eq!(
        Document::load(&path).unwrap().metadata.project_name,
        "External Author B"
    );

    // User clicks "Keep Local" -> accepts B as baseline
    app.accept_local_over_external();
    assert!(app.pending_external_doc.is_none());

    // If Author C writes BEFORE Studio saves, save_current_file catches C and blocks again!
    ext.metadata.project_name = "External Author C".into();
    ext.save_atomic(&path).unwrap();
    assert!(app.save_current_file().is_err());
    assert_eq!(
        Document::load(&path).unwrap().metadata.project_name,
        "External Author C"
    );
    assert!(app.pending_external_doc.is_some());

    // User accepts C and saves -> succeeds
    app.accept_local_over_external();
    app.save_current_file().unwrap();
    assert!(!app.dirty);
    assert_eq!(
        Document::load(&path).unwrap().metadata.project_name,
        "Shared Project"
    );

    let _ = fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn export_cancel_and_invalid_dims_never_touch_existing_files_on_disk() {
    let dir = temp_file("export-cancel-sentinel")
        .parent()
        .unwrap()
        .to_path_buf();
    let png_path = dir.join("mrarch-render-1024x768.png");
    let svg_path = dir.join("mrarch-render.svg");
    let png_sentinel = b"EXISTING-PNG-DO-NOT-OVERWRITE";
    let svg_sentinel = b"<svg>EXISTING-SVG-DO-NOT-OVERWRITE</svg>";
    fs::write(&png_path, png_sentinel).unwrap();
    fs::write(&svg_path, svg_sentinel).unwrap();

    let mut app = StudioApp::new_headless(Document::new("Cancel Export"));
    app.submit_command("demo").unwrap();

    // Cancelling save dialog returns Ok(None) and leaves existing files 100% untouched
    let res_png = app.export_png_to_selected_path(1024, 768, || None).unwrap();
    assert!(res_png.is_none());
    assert_eq!(fs::read(&png_path).unwrap(), png_sentinel);

    let res_svg = app.export_svg_to_selected_path(1024, 768, || None).unwrap();
    assert!(res_svg.is_none());
    assert_eq!(fs::read(&svg_path).unwrap(), svg_sentinel);

    // Invalid dimensions error BEFORE touching target path on disk
    let bad_png = app.export_png_to_selected_path(0, 768, || Some(png_path.clone()));
    assert!(bad_png.is_err());
    assert_eq!(fs::read(&png_path).unwrap(), png_sentinel);

    let bad_svg = app.export_svg_to_selected_path(5000, 768, || Some(svg_path.clone()));
    assert!(bad_svg.is_err());
    assert_eq!(fs::read(&svg_path).unwrap(), svg_sentinel);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn gh_drawer_bake_is_idempotent_and_reuses_manifest_ids() {
    let mut doc = Document::new("Idempotent GH Bake");
    let mut graph = GraphCanvasState::default_pavilion_graph();

    // Bake #1: 6000 × 4500 mm = 27.0 m²
    graph.bake_to_document(&mut doc).unwrap();
    assert_eq!(doc.elements.len(), 6);
    assert!((doc.gross_floor_area_m2() - 27.0).abs() < 1e-6);
    let ids_after_first: Vec<u64> = doc.elements.keys().copied().collect();
    let rev_after_first = doc.revision;

    // Bake #2 with identical sliders: zero duplicates, same IDs, same GFA, same revision
    graph.bake_to_document(&mut doc).unwrap();
    assert_eq!(doc.elements.len(), 6);
    assert!((doc.gross_floor_area_m2() - 27.0).abs() < 1e-6);
    assert_eq!(
        doc.elements.keys().copied().collect::<Vec<_>>(),
        ids_after_first
    );
    assert_eq!(doc.revision, rev_after_first);

    // Adjust Bay Width to 8000 mm -> Bake #3 updates in place (same 6 IDs, GFA = 36.0 m²)
    graph.nodes[0].slider.as_mut().unwrap().value = 8000.0;
    graph.bake_to_document(&mut doc).unwrap();
    assert_eq!(doc.elements.len(), 6);
    assert!((doc.gross_floor_area_m2() - 36.0).abs() < 1e-6);
    assert_eq!(
        doc.elements.keys().copied().collect::<Vec<_>>(),
        ids_after_first
    );
}

#[test]
fn vcb_comma_pairs_imperial_cjk_suffixes_and_amend_last_op_work() {
    let mut app = StudioApp::new_headless(Document::new("VCB Amend"));
    app.set_active_tool(ActiveTool::Wall);

    // VCB must preserve imperial quotes, uppercase 'M', CJK suffixes, and commas
    for ch in "10'\"3.3M米,4000".chars() {
        assert!(
            app.handle_vcb_text_char(ch, false),
            "VCB dropped valid char '{ch}'"
        );
    }
    app.vcb_input.clear();

    // Commit Wall 6m -> creates 1 wall (ID #1)
    for ch in "6M".chars() {
        assert!(app.handle_vcb_text_char(ch, false));
    }
    app.submit_vcb().unwrap();
    assert_eq!(app.doc.elements.len(), 1);
    let wall_id = *app.doc.elements.keys().next().unwrap();

    // Consecutive VCB 4m amends the SAME wall via amend_last_op (still 1 element, same ID!)
    for ch in "4米".chars() {
        assert!(app.handle_vcb_text_char(ch, false));
    }
    app.submit_vcb().unwrap();
    assert_eq!(app.doc.elements.len(), 1);
    assert_eq!(*app.doc.elements.keys().next().unwrap(), wall_id);
    if let BimElement::Wall { end, .. } = app.doc.elements.get(&wall_id).unwrap() {
        assert!((end.x - 4000.0).abs() < 1e-6 && end.y.abs() < 1e-6);
    } else {
        panic!("Expected Wall");
    }

    // Trailing comma-only update ",4000" preserves X=4000 and amends Y=4000
    app.vcb_input = ",4000".into();
    app.submit_vcb().unwrap();
    assert_eq!(app.doc.elements.len(), 1);
    if let BimElement::Wall { end, .. } = app.doc.elements.get(&wall_id).unwrap() {
        assert!((end.x - 4000.0).abs() < 1e-6 && (end.y - 4000.0).abs() < 1e-6);
    } else {
        panic!("Expected Wall");
    }

    // Rect tool supports 6000,4000 and ,5000 retroactive amendment
    app.set_active_tool(ActiveTool::Rect);
    app.vcb_input = "6000,4000".into();
    app.submit_vcb().unwrap();
    assert_eq!(app.doc.elements.len(), 2);
    assert!((app.doc.gross_floor_area_m2() - 24.0).abs() < 1e-6);

    app.vcb_input = ",5000".into();
    app.submit_vcb().unwrap();
    assert_eq!(app.doc.elements.len(), 2);
    assert!((app.doc.gross_floor_area_m2() - 30.0).abs() < 1e-6);

    // Imperial 10' (3048 mm)
    app.set_active_tool(ActiveTool::Wall);
    app.vcb_input = "10'".into();
    app.submit_vcb().unwrap();
    assert_eq!(app.doc.elements.len(), 3);
    let imp_wall = app.doc.elements.values().last().unwrap();
    if let BimElement::Wall { end, .. } = imp_wall {
        assert!((end.x - 3048.0).abs() < 1e-6);
    } else {
        panic!("Expected imperial Wall");
    }
}

#[test]
fn focus_isolation_gates_cmd_z_tool_keys_voice_hud_autocomplete_and_clean_dirty_state() {
    let mut app = StudioApp::new_headless(Document::new("Focus & Dirty Test"));
    assert!(!app.dirty);

    // Section preview must NOT mark clean document dirty
    app.set_section_mode(SectionMode::ZCutPlan, 1500.0);
    assert!(app.doc.section_plane.enabled);
    assert!(
        !app.dirty,
        "Section preview must not dirty a clean document"
    );

    // Add one wall via Voice HUD utterance bar
    assert!(app.handle_shortcut(StudioKey::KeyV, false, false, false, false));
    assert!(app.voice_ptt_active);
    // Digits typed while Voice HUD is open must not leak into VCB
    assert!(!app.handle_vcb_text_char('5', false));
    assert!(app.vcb_input.is_empty());

    app.submit_voice_utterance("WA 0,0 @6m<90").unwrap();
    assert!(!app.voice_ptt_active);
    assert_eq!(app.doc.elements.len(), 1);
    assert!(app.dirty);

    // Cmd+Z when text_input_focused == true MUST NOT undo the 3D wall!
    assert!(!app.handle_shortcut(StudioKey::KeyZ, false, true, false, true));
    assert_eq!(app.doc.elements.len(), 1);

    // Space/W/R/P gated on !text_input_focused
    assert!(!app.handle_shortcut(StudioKey::KeyW, false, false, false, true));
    assert_eq!(app.active_tool, ActiveTool::Select);
    assert!(app.handle_shortcut(StudioKey::KeyW, false, false, false, false));
    assert_eq!(app.active_tool, ActiveTool::Wall);
    assert!(app.handle_shortcut(StudioKey::KeyR, false, false, false, false));
    assert_eq!(app.active_tool, ActiveTool::Rect);
    assert!(app.handle_shortcut(StudioKey::KeyP, false, false, false, false));
    assert_eq!(app.active_tool, ActiveTool::PushPull);
    assert!(app.handle_shortcut(StudioKey::Space, false, false, false, false));
    assert_eq!(app.active_tool, ActiveTool::Select);

    // Cmd+Z when viewport focused undoes the wall and restores dirty == false!
    assert!(app.handle_shortcut(StudioKey::KeyZ, false, true, false, false));
    assert_eq!(app.doc.elements.len(), 0);
    assert!(
        !app.dirty,
        "Undoing back to exact saved state must clear dirty flag"
    );

    // Autocomplete includes Rhino short aliases and hides once arguments start
    app.command_input = "wa".into();
    let sugs = app.autocomplete_suggestions();
    assert!(sugs.iter().any(|(cmd, _)| *cmd == "WA"));
    app.command_input = "WA 0,0".into();
    assert!(app.autocomplete_suggestions().is_empty());
}

#[test]
fn gl_viewport_sorts_translucent_glass_back_to_front_and_guard_saves_blend_and_clear_color() {
    // Two parallel glazing panels at y = 0 (near) and y = 4000 (far) viewed from y = -8000
    let near_glass = BodyMesh::from_box(
        1,
        "Near Glass",
        ElementCategory::Glazing,
        [180, 212, 232, 140],
        Vec3d::new(-1000.0, 0.0, 0.0),
        Vec3d::new(1000.0, 20.0, 2500.0),
    );
    let far_glass = BodyMesh::from_box(
        2,
        "Far Glass",
        ElementCategory::Glazing,
        [180, 212, 232, 140],
        Vec3d::new(-1000.0, 4000.0, 0.0),
        Vec3d::new(1000.0, 4020.0, 2500.0),
    );
    // Intentionally supply NEAR glass first, FAR glass second
    let scene = clip_bodies_for_render(&[near_glass, far_glass], &SectionPlane::default());
    let cam = CameraState {
        eye: Vec3d::new(0.0, -8000.0, 1250.0),
        target: Vec3d::new(0.0, 2000.0, 1250.0),
        up_hint: Vec3d::Z,
        fov_deg: 40.0,
        orthographic: false,
        ortho_half_height: 3000.0,
        near: 50.0,
        far: 50_000.0,
    };
    let origin = scene.bbox.unwrap().center();
    let frame = cam.build_frame(16.0 / 9.0, Some(origin));
    let palette = StylePalette::for_style(NprStyle::TechnicalPen);

    let (_opaque, _poche, glass_verts) = build_gl_mesh_buffers(&scene, &frame, &palette);
    assert!(glass_verts.len() >= 72);
    // First glass triangle must come from the FAR glass (y_rel > 0 -> y ≈ 4000),
    // and last glass triangle from the NEAR glass (y_rel < 0 -> y ≈ 0)!
    let first_y_world = f64::from(glass_verts[0].pos_rel[1]) + origin.y;
    let last_y_world = f64::from(glass_verts.last().unwrap().pos_rel[1]) + origin.y;
    assert!(
        first_y_world > 3500.0 && last_y_world < 500.0,
        "Translucent glass must be sorted back-to-front (first_y={first_y_world}, last_y={last_y_world})"
    );

    // Verify GlStateGuard saves/restores separate RGB/Alpha blend funcs, equations, clear color, & polygon offset
    let gl_src = include_str!("viewport_gl.rs");
    for required in [
        "BLEND_SRC_RGB",
        "BLEND_DST_RGB",
        "BLEND_SRC_ALPHA",
        "BLEND_DST_ALPHA",
        "BLEND_EQUATION_RGB",
        "BLEND_EQUATION_ALPHA",
        "COLOR_CLEAR_VALUE",
        "blend_func_separate",
        "blend_equation_separate",
        "POLYGON_OFFSET_FILL",
        "polygon_offset",
    ] {
        assert!(
            gl_src.contains(required),
            "viewport_gl.rs missing required GL state safeguard: {required}"
        );
    }
}

#[test]
fn default_backends_support_rhino_aliases_and_window_opening_section_cut() {
    let mut app = StudioApp::new_headless(Document::new("Aliases & Opening"));
    app.submit_command("WA 0,0 @6m<90 3.3m").unwrap();
    app.submit_command("WIN 1 1.5m 1.2m 0.9m").unwrap();
    assert_eq!(app.doc.elements.len(), 2);

    // Wall with window must tessellate into wall segments + translucent glazing pane
    assert!(
        app.cached_meshes
            .iter()
            .any(|m| m.category == ElementCategory::Glazing),
        "Expected translucent glazing mesh for hosted window"
    );
    app.set_section_mode(SectionMode::ZCutPlan, 1500.0);
    assert!(!app.cached_scene.poche_triangles.is_empty());

    // Orthographic zoom must be reflected in export_png_bytes
    app.camera = CameraState::from_preset(
        CameraPreset::SouthElevation,
        app.doc.estimate_scene_bbox(),
        1.0,
    );
    let opts_before = app.current_render_options(256, 256);
    app.camera.zoom(0.5);
    let opts_after = app.current_render_options(256, 256);
    assert!(
        opts_after.camera_state.unwrap().ortho_half_height
            < opts_before.camera_state.unwrap().ortho_half_height * 0.6
    );
}

#[test]
fn all_sketchup_single_key_shortcuts_activate_expected_tools_and_table_is_complete() {
    let mut app = StudioApp::new_headless(Document::new("SketchUp Shortcuts"));
    let cases = [
        (StudioKey::Space, ActiveTool::Select),
        (StudioKey::KeyL, ActiveTool::Wall),
        (StudioKey::KeyR, ActiveTool::Rect),
        (StudioKey::KeyC, ActiveTool::Circle),
        (StudioKey::KeyA, ActiveTool::Arc),
        (StudioKey::KeyP, ActiveTool::PushPull),
        (StudioKey::KeyM, ActiveTool::Move),
        (StudioKey::KeyQ, ActiveTool::Rotate),
        (StudioKey::KeyS, ActiveTool::Scale),
        (StudioKey::KeyF, ActiveTool::Offset),
        (StudioKey::KeyT, ActiveTool::TapeMeasure),
        (StudioKey::KeyE, ActiveTool::Eraser),
        (StudioKey::KeyB, ActiveTool::PaintBucket),
        (StudioKey::KeyO, ActiveTool::Orbit),
        (StudioKey::KeyH, ActiveTool::Pan),
        (StudioKey::KeyZ, ActiveTool::Zoom),
    ];

    for (key, expected_tool) in cases {
        // Blocked when text_input_focused == true
        let prev = app.active_tool;
        assert!(
            !handle_studio_hotkey(&mut app, key, false, false, false, true),
            "Key {key:?} must not fire while text input is focused"
        );
        assert_eq!(app.active_tool, prev);

        // Fires cleanly when viewport has focus
        assert!(
            handle_studio_hotkey(&mut app, key, false, false, false, false),
            "Key {key:?} should activate {expected_tool:?}"
        );
        assert_eq!(app.active_tool, expected_tool);
    }

    assert!(
        SKETCHUP_SHORTCUTS.len() >= 18,
        "SKETCHUP_SHORTCUTS table must document all SketchUp & Rhino Studio keys"
    );
    for required_key in [
        "Space",
        "L",
        "R",
        "C",
        "A",
        "P",
        "M",
        "Q",
        "S",
        "F",
        "T",
        "E",
        "B",
        "O",
        "H",
        "Z",
        "Alt+1..4",
        "Cmd/Ctrl+4",
    ] {
        assert!(
            SKETCHUP_SHORTCUTS.iter().any(|e| e.key == required_key),
            "SKETCHUP_SHORTCUTS missing entry for {required_key}"
        );
    }
}

#[test]
fn sketchup_arrow_keys_lock_x_y_z_and_perpendicular_free() {
    let mut app = StudioApp::new_headless(Document::new("Arrows"));
    assert_eq!(app.axis_lock, AxisLock::Free);

    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::ArrowRight,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.axis_lock, AxisLock::X);
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::ArrowLeft,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.axis_lock, AxisLock::Y);
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::ArrowUp,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.axis_lock, AxisLock::Z);
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::ArrowDown,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.axis_lock, AxisLock::Perpendicular);
    // Second ArrowDown toggles back to Free
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::ArrowDown,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.axis_lock, AxisLock::Free);

    // Gated on !text_input_focused
    assert!(!handle_studio_hotkey(
        &mut app,
        StudioKey::ArrowRight,
        false,
        false,
        false,
        true
    ));
    assert_eq!(app.axis_lock, AxisLock::Free);
}

#[test]
fn shift_z_zoom_extents_and_slash_colon_cmd_k_focus_command_bar() {
    let mut app = StudioApp::new_headless(Document::new("Zoom & Command Focus"));
    app.submit_command("demo").unwrap();

    // Zoom way out, then press Shift+Z -> Zoom Extents refits camera tightly
    app.camera.ortho_half_height = 90_000.0;
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::KeyZ,
        false,
        false,
        true,
        false
    ));
    assert!(
        app.camera.ortho_half_height < 20_000.0,
        "Shift+Z must fit camera to scene bounds, got {}",
        app.camera.ortho_half_height
    );

    // `/` and `:` focus Command Bar when viewport focused, ignored when typing in text input
    assert!(!handle_studio_hotkey(
        &mut app,
        StudioKey::Slash,
        false,
        false,
        false,
        true
    ));
    assert!(!app.command_focus_requested);
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::Slash,
        false,
        false,
        false,
        false
    ));
    assert!(app.command_focus_requested);

    app.command_focus_requested = false;
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::Colon,
        false,
        false,
        false,
        false
    ));
    assert!(app.command_focus_requested);

    // Cmd/Ctrl+K focuses Command Bar even while another input has focus
    app.command_focus_requested = false;
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::KeyK,
        false,
        true,
        false,
        true
    ));
    assert!(app.command_focus_requested);
}

#[test]
fn eraser_shortcut_deletes_selected_wall_and_hosted_opening_safely_with_undo() {
    let mut app = StudioApp::new_headless(Document::new("Eraser Test"));
    app.submit_command("WA 0,0 6m,0 3.3m").unwrap();
    app.submit_command("WIN 1 1.5m 1.2m 0.9m").unwrap();
    assert_eq!(app.doc.elements.len(), 2);

    // Select both wall #1 and hosted window #2; Eraser must handle cascade safely without rollback
    app.doc.active_selection = vec![1, 2];
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::KeyE,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.active_tool, ActiveTool::Eraser);
    assert!(app.doc.elements.is_empty());
    assert!(app.doc.active_selection.is_empty());

    // Undo restores both elements cleanly
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::KeyZ,
        false,
        true,
        false,
        false
    ));
    assert_eq!(app.doc.elements.len(), 2);
}

#[test]
fn vcb_digits_and_unit_suffixes_never_collide_with_sketchup_shortcuts() {
    let mut app = StudioApp::new_headless(Document::new("VCB Zero Collision"));
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::KeyL,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.active_tool, ActiveTool::Wall);

    // Bare digits 1..4 stay 100% free for focusless VCB entry (`3600`, `2.4m`)
    for d in [
        StudioKey::Digit1,
        StudioKey::Digit2,
        StudioKey::Digit3,
        StudioKey::Digit4,
    ] {
        assert!(!handle_studio_hotkey(
            &mut app, d, false, false, false, false
        ));
    }
    assert_eq!(app.style, NprStyle::TechnicalPen);
    assert_eq!(app.active_tool, ActiveTool::Wall);

    // While actively entering `2.4m` into VCB, pressing `M` must NOT switch tool to Move!
    for ch in "2.4".chars() {
        assert!(app.handle_vcb_text_char(ch, false));
    }
    assert!(!handle_studio_hotkey(
        &mut app,
        StudioKey::KeyM,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.active_tool, ActiveTool::Wall);
    assert!(app.handle_vcb_text_char('m', false));
    assert_eq!(app.vcb_input, "2.4m");
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::Enter,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.doc.elements.len(), 1);
    assert!(app.vcb_input.is_empty());

    // Once VCB is empty again, `M` immediately activates Move!
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::KeyM,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.active_tool, ActiveTool::Move);
}

#[test]
fn cmd_ctrl_4_and_double_click_maximize_restore_quad_four_viewport_layout() {
    let mut app = StudioApp::new_headless(Document::new("Quad Viewport"));
    assert_eq!(app.viewport_layout, ViewportLayout::Single);

    // Cmd/Ctrl+4 toggles into Rhino 4-Viewport mode (while bare 4 stays free for VCB)
    assert!(!handle_studio_hotkey(
        &mut app,
        StudioKey::Digit4,
        false,
        false,
        false,
        false
    ));
    assert_eq!(app.viewport_layout, ViewportLayout::Single);

    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::Digit4,
        false,
        true,
        false,
        false
    ));
    assert_eq!(app.viewport_layout, ViewportLayout::QuadFourView);

    // Double-clicking `[Top]` maximizes Top pane into Single mode
    app.toggle_maximize_viewport(ViewportPane::Top);
    assert_eq!(app.viewport_layout, ViewportLayout::Single);
    assert_eq!(app.active_viewport, ViewportPane::Top);
    assert_eq!(app.cplane_label, "World Top");
    assert!(app.camera.orthographic);

    // Double-clicking `[Top]` again restores 4-Viewport mode
    app.toggle_maximize_viewport(ViewportPane::Top);
    assert_eq!(app.viewport_layout, ViewportLayout::QuadFourView);

    // Double-clicking `[Front]` and `[Right]` updates active pane & CPlane label
    app.toggle_maximize_viewport(ViewportPane::Front);
    assert_eq!(app.viewport_layout, ViewportLayout::Single);
    assert_eq!(app.active_viewport, ViewportPane::Front);
    assert_eq!(app.cplane_label, "World Front");

    app.toggle_maximize_viewport(ViewportPane::Right);
    assert_eq!(app.viewport_layout, ViewportLayout::QuadFourView);
    assert_eq!(app.cplane_label, "World Right");

    // Cmd/Ctrl+4 returns to Single
    assert!(handle_studio_hotkey(
        &mut app,
        StudioKey::Digit4,
        false,
        true,
        false,
        false
    ));
    assert_eq!(app.viewport_layout, ViewportLayout::Single);
}

#[test]
fn quad_viewport_panes_keep_independent_cameras_and_sync_active_camera() {
    let mut app = StudioApp::new_headless(Document::new("Independent Quad Cameras"));
    app.submit_command("demo").unwrap();
    app.toggle_viewport_layout();
    assert_eq!(app.viewport_layout, ViewportLayout::QuadFourView);

    let orig_top = app.viewport_camera(ViewportPane::Top);
    let orig_front = app.viewport_camera(ViewportPane::Front);
    let orig_right = app.viewport_camera(ViewportPane::Right);

    // Mutate Perspective camera; Top/Front/Right must remain untouched
    app.quad_cameras[ViewportPane::Perspective.index()].orbit(0.6, 0.25);
    assert_eq!(app.viewport_camera(ViewportPane::Top), orig_top);
    assert_eq!(app.viewport_camera(ViewportPane::Front), orig_front);
    assert_eq!(app.viewport_camera(ViewportPane::Right), orig_right);

    app.set_active_viewport(ViewportPane::Front);
    assert_eq!(app.camera, orig_front);
}

#[test]
fn osnap_state_defaults_and_toggles_work_cleanly() {
    let mut app = StudioApp::new_headless(Document::new("OSnap Test"));
    assert_eq!(app.cplane_label, "World Top");
    assert_eq!(app.osnap, OSnapState::default());
    assert!(
        app.osnap.end
            && app.osnap.mid
            && app.osnap.cen
            && app.osnap.int
            && app.osnap.perp
            && app.osnap.grid
    );
    assert!(!app.osnap.ortho && app.osnap.smart_track);

    app.osnap.ortho = true;
    app.osnap.grid = false;
    assert!(app.osnap.ortho && !app.osnap.grid);
}

#[test]
fn teamwork_offline_mode_reads_and_updates_doc_reservations() {
    let mut doc = Document::new("Offline Teamwork");
    doc.teamwork_project_id = Some("proj-mist-01".into());
    doc.reservations.insert(99, "Lin".into());

    let mut app = StudioApp::new_headless(doc);
    app.submit_command("WA 0,0 5m,0").unwrap();
    app.teamwork_username = "Bo".into();

    let summary = app.teamwork_summary();
    assert!(!summary.connected);
    assert_eq!(summary.project_id.as_deref(), Some("proj-mist-01"));
    assert_eq!(summary.reserved_count, 1);

    // Offline Join and Send & Receive return clear offline errors without panicking
    assert!(app.teamwork_join().is_err());
    assert!(app.teamwork_send_and_receive().is_err());

    // Reserve element #1 locally for Bo
    app.doc.active_selection = vec![1];
    let st = app.teamwork_reserve_selected().unwrap();
    assert_eq!(st.reserved_count, 2);
    assert_eq!(app.doc.reservations.get(&1).map(String::as_str), Some("Bo"));

    // Release All removes only Bo's reservations (Lin's #99 remains intact)
    let st2 = app.teamwork_release_all().unwrap();
    assert_eq!(st2.reserved_count, 1);
    assert!(!app.doc.reservations.contains_key(&1));
    assert_eq!(
        app.doc.reservations.get(&99).map(String::as_str),
        Some("Lin")
    );
}

struct MockTeamworkBridge {
    connected: bool,
    server_url: String,
    username: String,
    sync_calls: usize,
}

impl TeamworkUiBridge for MockTeamworkBridge {
    fn join(
        &mut self,
        server_url: &str,
        username: &str,
        doc: &mut Document,
    ) -> Result<TeamworkStatus, String> {
        self.connected = true;
        self.server_url = server_url.to_string();
        self.username = username.to_string();
        doc.teamwork_project_id = Some("live-proj-42".into());
        Ok(self.status(doc))
    }

    fn reserve(
        &mut self,
        element_ids: &[ElementId],
        username: &str,
        doc: &mut Document,
    ) -> Result<TeamworkStatus, String> {
        for &id in element_ids {
            doc.reservations.insert(id, username.to_string());
        }
        Ok(self.status(doc))
    }

    fn send_and_receive(
        &mut self,
        _username: &str,
        doc: &mut Document,
    ) -> Result<TeamworkStatus, String> {
        self.sync_calls += 1;
        Ok(self.status(doc))
    }

    fn release_all(
        &mut self,
        username: &str,
        doc: &mut Document,
    ) -> Result<TeamworkStatus, String> {
        doc.reservations.retain(|_, owner| owner != username);
        Ok(self.status(doc))
    }

    fn status(&self, doc: &Document) -> TeamworkStatus {
        TeamworkStatus {
            connected: self.connected,
            server_url: self.server_url.clone(),
            username: self.username.clone(),
            project_id: doc.teamwork_project_id.clone(),
            active_users: vec![self.username.clone()],
            reserved_count: doc.reservations.len(),
            last_sync_revision: doc.revision,
            message: format!(
                "{} · syncs={} · reserved={}",
                if self.connected { "Connected" } else { "Idle" },
                self.sync_calls,
                doc.reservations.len()
            ),
        }
    }
}

#[test]
fn teamwork_ui_bridge_trait_hooks_join_reserve_sync_and_release() {
    let mut app = StudioApp::new_headless(Document::new("Live Teamwork Bridge"));
    app.submit_command("WA 0,0 6m,0").unwrap();
    app.teamwork_server_url = "http://127.0.0.1:9001".into();
    app.teamwork_username = "MistLead".into();
    app.set_teamwork_bridge(Box::new(MockTeamworkBridge {
        connected: false,
        server_url: String::new(),
        username: String::new(),
        sync_calls: 0,
    }));

    let s1 = app.teamwork_join().unwrap();
    assert!(s1.connected);
    assert_eq!(s1.project_id.as_deref(), Some("live-proj-42"));

    app.doc.active_selection = vec![1];
    let s2 = app.teamwork_reserve_selected().unwrap();
    assert_eq!(s2.reserved_count, 1);

    let s3 = app.teamwork_send_and_receive().unwrap();
    assert!(s3.message.contains("syncs=1"));

    let s4 = app.teamwork_release_all().unwrap();
    assert_eq!(s4.reserved_count, 0);
}

#[test]
fn gl_line_segments_style_isocurves_thinner_and_translucent_with_world_axes() {
    let mut body = BodyMesh::from_box(
        1,
        "NURBS Shell",
        ElementCategory::NurbsSurface,
        [235, 232, 224, 255],
        Vec3d::ZERO,
        Vec3d::new(3000.0, 2000.0, 2000.0),
    );
    body.edges.push(FeatureEdge {
        a: Vec3d::new(1500.0, 0.0, 0.0),
        b: Vec3d::new(1500.0, 0.0, 2000.0),
        kind: EdgeKind::Isocurve,
        normal_a: Some(Vec3d::NEG_Y),
        normal_b: Some(Vec3d::NEG_Y),
    });

    let scene = clip_bodies_for_render(&[body], &SectionPlane::default());
    let cam = CameraState::from_preset(CameraPreset::IsometricNE, scene.bbox, 4.0 / 3.0);
    let frame = cam.build_frame(4.0 / 3.0, scene.bbox.map(|b| b.center()));

    for style in [NprStyle::TechnicalPen, NprStyle::Blueprint] {
        let pal = StylePalette::for_style(style);
        let segs = build_gl_line_segments(&scene, &frame, &pal, false, true);
        let iso = segs
            .iter()
            .find(|s| (s.a - Vec3d::new(1500.0, 0.0, 0.0)).length() < 1e-3)
            .expect("Expected Isocurve GL segment");
        assert!(
            iso.width_px < pal.crease_px,
            "GL Isocurve width ({}) must be thinner than crease ({})",
            iso.width_px,
            pal.crease_px
        );
        assert!(
            iso.color[3] < 0.7 && iso.color[3] > 0.3,
            "GL Isocurve must be subtly translucent"
        );
        if style == NprStyle::Blueprint {
            assert!(
                iso.color[2] > iso.color[0] + 0.2,
                "Blueprint GL Isocurve must be sky cyan"
            );
        } else {
            assert!(
                iso.color[0] >= iso.color[2],
                "TechnicalPen GL Isocurve must be warm graphite"
            );
        }

        // Verify Red +X and Green +Y world axes emitted
        assert!(segs
            .iter()
            .any(|s| s.color[0] > 0.7 && s.color[1] < 0.35 && s.color[2] < 0.35));
        assert!(segs
            .iter()
            .any(|s| s.color[1] > 0.55 && s.color[0] < 0.35 && s.color[2] < 0.45));
    }
}
