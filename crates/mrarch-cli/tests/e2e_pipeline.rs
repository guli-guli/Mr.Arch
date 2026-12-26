use mrarch_ai::{handle_jsonrpc_message, McpSession};
use mrarch_cli::{run_demo_showcase, CliExtensionHost};
use mrarch_core::{BimElement, Document, Op};
use mrarch_ifc::import_ifc_file;
use mrarch_server::{SendRequest, TeamworkError, TeamworkServer};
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

fn mcp_call(session: &mut McpSession, id: u64, name: &str, args: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    serde_json::from_str(&handle_jsonrpc_message(session, &req.to_string()).unwrap()).unwrap()
}

fn init_mcp(session: &mut McpSession) {
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "e2e-test", "version": "0.2.0" }
        }
    });
    let init_resp: Value =
        serde_json::from_str(&handle_jsonrpc_message(session, &init.to_string()).unwrap()).unwrap();
    assert_eq!(init_resp["result"]["protocolVersion"], "2025-06-18");
    let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert!(handle_jsonrpc_message(session, &notif.to_string()).is_none());
}

#[test]
fn e2e_mcp_30_tool_catalog_ifc_sheet_quad_voice_and_dxf() {
    let dir = temp_dir("mcp30");
    let png_path = dir.join("e2e-view.png");
    let svg_path = dir.join("e2e-view.svg");
    let quad_path = dir.join("e2e-quad.png");
    let sheet_pdf = dir.join("e2e-A101.pdf");
    let sheet_svg = dir.join("e2e-A101.svg");
    let sheet_png = dir.join("e2e-A101.png");
    let sheet_dxf = dir.join("e2e-A101.dxf");
    let dxf_path = dir.join("e2e-plan.dxf");
    let ifc_path = dir.join("e2e-pavilion.ifc");
    let vault_ifc = dir.join("e2e-vault.ifc");
    let csv_path = dir.join("e2e-schedule.csv");

    let mut session = McpSession::new(Document::new("E2E Test v0.2"));
    session.set_extension_host(Box::new(CliExtensionHost));
    init_mcp(&mut session);

    // 1. Verify all 30 tools registered (18 core + 12 CLI extensions)
    let list_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    let list_resp: Value =
        serde_json::from_str(&handle_jsonrpc_message(&mut session, &list_req.to_string()).unwrap())
            .unwrap();
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 30, "expected 18 core + 12 extension tools");

    // 2. Bake courtyard pavilion via graph_evaluate extension
    let bake_resp = mcp_call(&mut session, 3, "graph_evaluate", json!({ "bake": true }));
    assert_ne!(bake_resp["result"]["isError"], true);
    let pavilion_count = session.doc.elements.len();
    assert!(pavilion_count >= 20);

    // 3. Add a Chinese voice wall command
    let voice_resp = mcp_call(
        &mut session,
        4,
        "voice_command",
        json!({ "utterance": "沿X轴建一道6米长、240毫米厚、3.3米高的外墙" }),
    );
    assert_ne!(voice_resp["result"]["isError"], true);

    // 4. Render 1000x750 -> must snap to 1024x768 (multiples of 64)
    let render_resp = mcp_call(
        &mut session,
        5,
        "render_npr",
        json!({
            "out_png": png_path.to_str().unwrap(),
            "out_svg": svg_path.to_str().unwrap(),
            "style": "blueprint",
            "view": "plan",
            "width": 1000,
            "height": 750
        }),
    );
    assert_eq!(render_resp["result"]["structuredContent"]["width"], 1024);
    assert_eq!(render_resp["result"]["structuredContent"]["height"], 768);
    assert!(png_path.exists());
    assert!(fs::read_to_string(&svg_path)
        .unwrap()
        .contains("id=\"poche-cut\""));

    // 5. Export AutoCAD R2000 AC1015 DXF
    let dxf_resp = mcp_call(
        &mut session,
        6,
        "export_dxf",
        json!({ "out_dxf": dxf_path.to_str().unwrap(), "cut_z_mm": 1500.0 }),
    );
    assert_ne!(dxf_resp["result"]["isError"], true);
    let dxf_text = fs::read_to_string(&dxf_path).unwrap();
    assert!(dxf_text.contains("AC1015"));
    assert!(dxf_text.contains("AcDbPolyline"));

    // 6. Export Sheet A-101 (PDF 1.4, SVG, PNG 1536x1088, DXF)
    let sheet_resp = mcp_call(
        &mut session,
        7,
        "sheet_generate",
        json!({
            "out_pdf": sheet_pdf.to_str().unwrap(),
            "out_svg": sheet_svg.to_str().unwrap(),
            "out_png": sheet_png.to_str().unwrap(),
            "out_dxf": sheet_dxf.to_str().unwrap(),
            "sheet_number": "A-101",
            "scale_label": "1:100"
        }),
    );
    assert_ne!(sheet_resp["result"]["isError"], true);
    let pdf_bytes = fs::read(&sheet_pdf).unwrap();
    let pdf_text = String::from_utf8_lossy(&pdf_bytes);
    assert!(pdf_text.starts_with("%PDF-1.4"));
    assert!(pdf_text.contains("\nxref\n"));
    assert!(pdf_text.trim_end().ends_with("%%EOF"));
    assert!(sheet_svg.exists());
    assert!(sheet_png.exists());
    assert!(sheet_dxf.exists());

    // 7. Export IFC4 & re-import round-trip (pavilion)
    let ifc_resp = mcp_call(
        &mut session,
        8,
        "ifc_export",
        json!({ "out_ifc": ifc_path.to_str().unwrap() }),
    );
    assert_ne!(ifc_resp["result"]["isError"], true);
    let ifc_text = fs::read_to_string(&ifc_path).unwrap();
    assert!(ifc_text.contains("ISO-10303-21;"));
    assert!(ifc_text.contains("IFC4"));
    assert!(ifc_text.contains("END-ISO-10303-21;"));
    let reimported = import_ifc_file(&ifc_path).unwrap();
    assert!(reimported.elements.len() >= 15);
    assert!(reimported.gross_floor_area_m2() > 100.0);

    // 8. Bake NURBS vault preset, render Rhino 4-Viewport PNG, export & re-import IFC4
    let mut vault_session = McpSession::new(Document::new("Vault E2E"));
    vault_session.set_extension_host(Box::new(CliExtensionHost));
    init_mcp(&mut vault_session);
    let vault_resp = mcp_call(
        &mut vault_session,
        2,
        "nurbs_vault_preset",
        json!({ "bake": true }),
    );
    assert_ne!(vault_resp["result"]["isError"], true);
    assert!(vault_session
        .doc
        .elements
        .values()
        .any(|e| matches!(e, BimElement::NurbsSurface { .. })));

    let quad_resp = mcp_call(
        &mut vault_session,
        3,
        "render_quad_rhino",
        json!({ "out_png": quad_path.to_str().unwrap(), "width": 1024, "height": 768 }),
    );
    assert_ne!(quad_resp["result"]["isError"], true);
    assert_eq!(quad_resp["result"]["structuredContent"]["width"], 1024);
    assert_eq!(quad_resp["result"]["structuredContent"]["height"], 768);
    assert!(quad_path.exists());

    let v_ifc_resp = mcp_call(
        &mut vault_session,
        4,
        "ifc_export",
        json!({ "out_ifc": vault_ifc.to_str().unwrap() }),
    );
    assert_ne!(v_ifc_resp["result"]["isError"], true);
    let v_reimported = import_ifc_file(&vault_ifc).unwrap();
    assert!(v_reimported.elements.len() >= 10);

    // 9. BIM schedule CSV takeoff
    let sched_resp = mcp_call(
        &mut session,
        9,
        "bim_schedule",
        json!({ "out_csv": csv_path.to_str().unwrap() }),
    );
    assert_ne!(sched_resp["result"]["isError"], true);
    assert!(csv_path.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn e2e_live_multi_user_teamwork_workflow_over_tcp() {
    let dir = temp_dir("teamwork");
    let server = TeamworkServer::bind("127.0.0.1:0", &dir).unwrap();
    let base_url = server.base_url();

    // ChengBo creates project & publishes via MCP
    let mut cheng = McpSession::new(Document::new("Teamwork Pavilion"));
    cheng.set_extension_host(Box::new(CliExtensionHost));
    init_mcp(&mut cheng);
    let _ = mcp_call(&mut cheng, 2, "graph_evaluate", json!({ "bake": true }));

    let pub_resp = mcp_call(
        &mut cheng,
        3,
        "teamwork_publish_or_join",
        json!({
            "server_url": base_url,
            "project_id": "pavilion-tw",
            "user": "ChengBo",
            "mode": "publish"
        }),
    );
    assert_ne!(pub_resp["result"]["isError"], true);

    // Find a Wall and a disjoint Column/Slab
    let wall_id = cheng
        .doc
        .elements
        .values()
        .find_map(|e| match e {
            BimElement::Wall { id, .. } => Some(*id),
            _ => None,
        })
        .unwrap();
    let col_id = cheng
        .doc
        .elements
        .values()
        .find_map(|e| match e {
            BimElement::Column { id, .. } => Some(*id),
            _ => None,
        })
        .unwrap();

    // ChengBo reserves the wall (auto-groups hosted openings)
    let res_cheng = mcp_call(
        &mut cheng,
        4,
        "teamwork_reserve_or_release",
        json!({
            "server_url": base_url,
            "project_id": "pavilion-tw",
            "user": "ChengBo",
            "action": "reserve",
            "element_ids": [wall_id]
        }),
    );
    assert_ne!(res_cheng["result"]["isError"], true);

    // LiSixian joins via MCP
    let mut li = McpSession::new(Document::new("Empty"));
    li.set_extension_host(Box::new(CliExtensionHost));
    init_mcp(&mut li);
    let join_li = mcp_call(
        &mut li,
        2,
        "teamwork_publish_or_join",
        json!({
            "server_url": base_url,
            "project_id": "pavilion-tw",
            "user": "LiSixian",
            "mode": "join"
        }),
    );
    assert_ne!(join_li["result"]["isError"], true);
    assert_eq!(li.doc.elements.len(), cheng.doc.elements.len());

    // Direct client verifies 409 ReservationConflict on ChengBo's wall
    let client = mrarch_server::TeamworkClient::new(&base_url).unwrap();
    let conflict = client.reserve("pavilion-tw", "LiSixian", &[wall_id]);
    assert!(matches!(
        conflict,
        Err(TeamworkError::ReservationConflict { .. })
    ));

    // LiSixian reserves disjoint column and edits it; ChengBo concurrently edits wall
    client
        .reserve("pavilion-tw", "LiSixian", &[col_id])
        .unwrap();
    let base_rev = client.fetch_snapshot("pavilion-tw").unwrap().revision;

    let mut wall_edit = cheng.doc.elements[&wall_id].clone();
    if let BimElement::Wall { name, .. } = &mut wall_edit {
        *name = "ChengBo East Wall".into();
    }
    let send_cheng = client
        .send(
            "pavilion-tw",
            &SendRequest::new(
                "ChengBo",
                base_rev,
                vec![Op::UpdateElement { element: wall_edit }],
                false,
            ),
        )
        .unwrap();
    assert!(!send_cheng.rebased);

    let mut col_edit = li.doc.elements[&col_id].clone();
    if let BimElement::Column { name, .. } = &mut col_edit {
        *name = "LiSixian Cedar Col".into();
    }
    let send_li = client
        .send(
            "pavilion-tw",
            &SendRequest::new(
                "LiSixian",
                base_rev,
                vec![Op::UpdateElement { element: col_edit }],
                false,
            ),
        )
        .unwrap();
    assert!(send_li.rebased);

    // Both receive & converge
    let sync_cheng = mcp_call(
        &mut cheng,
        5,
        "teamwork_sync",
        json!({
            "server_url": base_url,
            "project_id": "pavilion-tw",
            "user": "ChengBo",
            "mode": "receive"
        }),
    );
    assert_ne!(sync_cheng["result"]["isError"], true);
    let sync_li = mcp_call(
        &mut li,
        3,
        "teamwork_sync",
        json!({
            "server_url": base_url,
            "project_id": "pavilion-tw",
            "user": "LiSixian",
            "mode": "receive"
        }),
    );
    assert_ne!(sync_li["result"]["isError"], true);
    assert_eq!(cheng.doc.elements[&wall_id].name(), "ChengBo East Wall");
    assert_eq!(cheng.doc.elements[&col_id].name(), "LiSixian Cedar Col");
    assert_eq!(li.doc.elements[&wall_id].name(), "ChengBo East Wall");
    assert_eq!(li.doc.elements[&col_id].name(), "LiSixian Cedar Col");

    // Release all reservations cleanly
    client.release("pavilion-tw", "ChengBo", &[]).unwrap();
    client.release("pavilion-tw", "LiSixian", &[]).unwrap();
    let final_snap = client.fetch_snapshot("pavilion-tw").unwrap();
    assert!(final_snap.reservations.is_empty());

    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn e2e_demo_showcase_emits_all_v02_deliverables() {
    let dir = temp_dir("showcase-v02");
    let summary = run_demo_showcase(&dir).unwrap();
    assert_eq!(summary.png_files.len(), 6);
    assert!(summary.gfa_m2 > 100.0);
    assert!(summary.nurbs_element_count >= 10);
    for png in &summary.png_files {
        assert!(png.exists(), "missing PNG {}", png.display());
    }
    assert!(dir.join("pavilion.archgraph.json").exists());
    assert!(dir.join("pavilion.mrarch.json").exists());
    assert!(dir.join("pavilion.ifc").exists());
    assert!(dir.join("pavilion-plan-1500.dxf").exists());
    assert!(dir.join("pavilion-section.dxf").exists());
    assert!(dir.join("pavilion.obj").exists());
    assert!(dir.join("bim-schedule.csv").exists());
    assert!(dir.join("bim-schedule.ifc.json").exists());
    assert!(dir.join("nurbs-vault.archgraph.json").exists());
    assert!(dir.join("nurbs-vault.mrarch.json").exists());
    assert!(dir.join("nurbs-vault.ifc").exists());
    assert!(dir.join("05-rhino-quad-nurbs.png").exists());
    assert!(dir.join("06-sheet-A101.png").exists());
    assert!(dir.join("sheet-A101.pdf").exists());
    assert!(dir.join("sheet-A101.svg").exists());
    assert!(dir.join("sheet-A101.dxf").exists());
    let _ = fs::remove_dir_all(&dir);
}
