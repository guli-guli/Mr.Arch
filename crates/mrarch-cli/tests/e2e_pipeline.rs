use mrarch_ai::{handle_jsonrpc_message, McpSession};
use mrarch_cli::{run_demo_showcase, CliExtensionHost};
use mrarch_core::Document;
use serde_json::{json, Value};
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("mrarch-e2e-{tag}-{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn e2e_mcp_22_tool_catalog_graph_voice_render_dxf_schedule() {
    let dir = temp_dir("mcp22");
    let png_path = dir.join("e2e-view.png");
    let svg_path = dir.join("e2e-view.svg");
    let dxf_path = dir.join("e2e-plan.dxf");
    let csv_path = dir.join("e2e-schedule.csv");

    let mut session = McpSession::new(Document::new("E2E Test"));
    session.set_extension_host(Box::new(CliExtensionHost));

    // 1. Initialize & handshake
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "e2e-test", "version": "0.1.0" }
        }
    });
    let init_resp: Value =
        serde_json::from_str(&handle_jsonrpc_message(&mut session, &init.to_string()).unwrap())
            .unwrap();
    assert_eq!(init_resp["result"]["protocolVersion"], "2025-06-18");

    let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert!(handle_jsonrpc_message(&mut session, &notif.to_string()).is_none());

    // 2. Verify all 22 tools registered (18 core + 4 CLI extensions)
    let list_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    let list_resp: Value =
        serde_json::from_str(&handle_jsonrpc_message(&mut session, &list_req.to_string()).unwrap())
            .unwrap();
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 22, "expected 18 core + 4 extension tools");

    // 3. Bake courtyard pavilion via graph_evaluate extension
    let bake_req = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": { "name": "graph_evaluate", "arguments": { "bake": true } }
    });
    let bake_resp: Value =
        serde_json::from_str(&handle_jsonrpc_message(&mut session, &bake_req.to_string()).unwrap())
            .unwrap();
    assert_ne!(bake_resp["result"]["isError"], true);
    assert!(session.doc.elements.len() >= 20);

    // 4. Add a Chinese voice room command
    let voice_req = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "voice_command",
            "arguments": { "utterance": "沿X轴建一道6米长、240毫米厚、3.3米高的外墙" }
        }
    });
    let voice_resp: Value = serde_json::from_str(
        &handle_jsonrpc_message(&mut session, &voice_req.to_string()).unwrap(),
    )
    .unwrap();
    assert_ne!(voice_resp["result"]["isError"], true);

    // 5. Render 1000x750 -> must snap to 1024x768 (multiples of 64)
    let render_req = json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "render_npr",
            "arguments": {
                "out_png": png_path.to_str().unwrap(),
                "out_svg": svg_path.to_str().unwrap(),
                "style": "blueprint",
                "view": "plan",
                "width": 1000,
                "height": 750
            }
        }
    });
    let render_resp: Value = serde_json::from_str(
        &handle_jsonrpc_message(&mut session, &render_req.to_string()).unwrap(),
    )
    .unwrap();
    assert_eq!(render_resp["result"]["structuredContent"]["width"], 1024);
    assert_eq!(render_resp["result"]["structuredContent"]["height"], 768);
    assert!(png_path.exists());
    assert!(fs::read_to_string(&svg_path)
        .unwrap()
        .contains("id=\"poche-cut\""));

    // 6. Export AutoCAD R2000 AC1015 DXF
    let dxf_req = json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": {
            "name": "export_dxf",
            "arguments": { "out_dxf": dxf_path.to_str().unwrap(), "cut_z_mm": 1500.0 }
        }
    });
    let dxf_resp: Value =
        serde_json::from_str(&handle_jsonrpc_message(&mut session, &dxf_req.to_string()).unwrap())
            .unwrap();
    assert_ne!(dxf_resp["result"]["isError"], true);
    let dxf_text = fs::read_to_string(&dxf_path).unwrap();
    assert!(dxf_text.contains("AC1015"));
    assert!(dxf_text.contains("AcDbPolyline"));

    // 7. BIM schedule CSV takeoff
    let sched_req = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "bim_schedule",
            "arguments": { "out_csv": csv_path.to_str().unwrap() }
        }
    });
    let sched_resp: Value = serde_json::from_str(
        &handle_jsonrpc_message(&mut session, &sched_req.to_string()).unwrap(),
    )
    .unwrap();
    assert_ne!(sched_resp["result"]["isError"], true);
    assert!(csv_path.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn e2e_demo_showcase_emits_all_deliverables() {
    let dir = temp_dir("showcase");
    let summary = run_demo_showcase(&dir).unwrap();
    assert_eq!(summary.png_files.len(), 4);
    assert!(summary.gfa_m2 > 100.0);
    for png in &summary.png_files {
        assert!(png.exists());
    }
    assert!(dir.join("pavilion.archgraph.json").exists());
    assert!(dir.join("pavilion.mrarch.json").exists());
    assert!(dir.join("pavilion-plan-1500.dxf").exists());
    assert!(dir.join("pavilion-section.dxf").exists());
    assert!(dir.join("pavilion.obj").exists());
    assert!(dir.join("bim-schedule.csv").exists());
    assert!(dir.join("bim-schedule.ifc.json").exists());
    let _ = fs::remove_dir_all(&dir);
}
