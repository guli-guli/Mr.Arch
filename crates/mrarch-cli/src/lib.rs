//! Unified CLI library, 30-tool MCP extension host, and v0.2.0 showcase generator for **Mr.Arch**.

use mrarch_ai::{
    execute_rhino_command, parse_and_execute_voice, McpExtensionHost, McpToolDef, McpToolError,
};
use mrarch_core::{
    AlignedDims, BimElement, CameraPreset, Document, ElementId, NprStyle, Op, Plane3d,
    SectionPlane, Tessellator, Vec3d,
};
use mrarch_dwg::{
    compose_architectural_sheet, export_dxf_r2000, export_obj, export_sheet_dxf_r2000,
    export_sheet_pdf, export_sheet_svg, generate_bim_schedule, slice_horizontal_plan,
    slice_vertical_section, try_convert_dxf_to_dwg, DwgConversionResult, SheetOptions,
};
use mrarch_graph::{preset_courtyard_pavilion_graph, preset_nurbs_vault_pavilion_graph, NodeGraph};
use mrarch_ifc::{export_ifc4_file, import_ifc_file};
use mrarch_kernel::DocumentTessellator;
use mrarch_render::{
    render_png, render_quad_viewport_png, render_sheet_preview_png, render_svg,
    QuadViewportOptions, RenderOptions, SheetPreviewOptions, DEFAULT_SHEET_HEIGHT,
    DEFAULT_SHEET_WIDTH,
};
use mrarch_server::{SendRequest, TeamworkClient};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Computes deterministic, cascade-safe [`Op`] deltas transforming `base` into `target`.
pub fn diff_documents_to_ops(base: &Document, target: &Document) -> Vec<Op> {
    let mut ops = Vec::new();

    for (sid, story) in &target.stories {
        if base.stories.get(sid) != Some(story) {
            ops.push(Op::AddStory {
                story: story.clone(),
            });
        }
    }

    let removed_ids: BTreeSet<ElementId> = base
        .elements
        .keys()
        .copied()
        .filter(|id| !target.elements.contains_key(id))
        .collect();
    for &id in &removed_ids {
        if let Some(BimElement::Opening { host_wall_id, .. }) = base.elements.get(&id) {
            if removed_ids.contains(host_wall_id) {
                continue;
            }
        }
        ops.push(Op::RemoveElement { id });
    }

    let mut added_non_openings = Vec::new();
    let mut added_openings = Vec::new();
    for (id, el) in &target.elements {
        if !base.elements.contains_key(id) {
            if matches!(el, BimElement::Opening { .. }) {
                added_openings.push(el.clone());
            } else {
                added_non_openings.push(el.clone());
            }
        }
    }
    for el in added_non_openings {
        ops.push(Op::AddElement { element: el });
    }
    for el in added_openings {
        ops.push(Op::AddElement { element: el });
    }

    for (id, el) in &target.elements {
        if let Some(old_el) = base.elements.get(id) {
            if old_el != el {
                ops.push(Op::UpdateElement {
                    element: el.clone(),
                });
            }
        }
    }

    ops
}

/// Extension host mounting 12 high-level engineering, IFC4, sheet, NURBS, and Teamwork tools
/// onto `mrarch-ai`'s 18 core MCP tools (**30 tools total**).
#[derive(Debug, Default)]
pub struct CliExtensionHost;

impl McpExtensionHost for CliExtensionHost {
    fn extra_tools(&self) -> Vec<McpToolDef> {
        vec![
            McpToolDef::new(
                "graph_evaluate",
                "Evaluate an .archgraph.json parametric DAG (or built-in courtyard / nurbs-vault preset) and optionally bake it idempotently into the active document.",
                json!({
                    "type": "object",
                    "properties": {
                        "graph_path": { "type": "string", "description": "Path to .archgraph.json" },
                        "preset": { "type": "string", "enum": ["courtyard", "nurbs-vault"], "default": "courtyard" },
                        "bake": { "type": "boolean", "default": true }
                    }
                }),
            ),
            McpToolDef::new(
                "render_npr",
                "Render the active document to a 64px-aligned architectural 3D-to-2D NPR PNG (and optional layered vector SVG).",
                json!({
                    "type": "object",
                    "required": ["out_png"],
                    "properties": {
                        "out_png": { "type": "string" },
                        "out_svg": { "type": "string" },
                        "style": { "type": "string", "enum": ["technical", "ink-ao", "blueprint", "clay"], "default": "technical" },
                        "view": { "type": "string", "enum": ["iso-ne", "iso-sw", "plan", "south", "east", "section"], "default": "iso-ne" },
                        "width": { "type": "integer", "default": 1024 },
                        "height": { "type": "integer", "default": 768 },
                        "title": { "type": "string" }
                    }
                }),
            ),
            McpToolDef::new(
                "export_dxf",
                "Slice the active document and export an AutoCAD R2000 (AC1015) DXF plan or section (plus optional binary DWG via LibreDWG/ODA).",
                json!({
                    "type": "object",
                    "required": ["out_dxf"],
                    "properties": {
                        "out_dxf": { "type": "string" },
                        "out_dwg": { "type": "string" },
                        "cut_z_mm": { "type": "number", "default": 1500.0 },
                        "section_y_mm": { "type": "number" }
                    }
                }),
            ),
            McpToolDef::new(
                "bim_schedule",
                "Generate BIM-Lite quantity takeoff (GFA, room areas, gross/net wall area, directional WWR excluding archways, Blondel stair checks).",
                json!({
                    "type": "object",
                    "properties": {
                        "out_csv": { "type": "string" },
                        "out_ifc_json": { "type": "string" }
                    }
                }),
            ),
            McpToolDef::new(
                "ifc_export",
                "Export the active BIM document to ISO 10303-21 IFC4 (ReferenceView_V1.2) compatible with Archicad 27/29 and Autodesk Revit.",
                json!({
                    "type": "object",
                    "required": ["out_ifc"],
                    "properties": {
                        "out_ifc": { "type": "string" }
                    }
                }),
            ),
            McpToolDef::new(
                "ifc_import",
                "Import an IFC4 or IFC2X3 STEP file into the active document (optionally replacing the current model).",
                json!({
                    "type": "object",
                    "required": ["ifc_path"],
                    "properties": {
                        "ifc_path": { "type": "string" },
                        "replace": { "type": "boolean", "default": true }
                    }
                }),
            ),
            McpToolDef::new(
                "sheet_generate",
                "Generate a coordinated A3 construction drawing sheet (Sheet A-101) as vector PDF 1.4, SVG, 64px-aligned PNG, AC1015 DXF, and optional DWG.",
                json!({
                    "type": "object",
                    "properties": {
                        "out_pdf": { "type": "string" },
                        "out_svg": { "type": "string" },
                        "out_png": { "type": "string" },
                        "out_dxf": { "type": "string" },
                        "out_dwg": { "type": "string" },
                        "sheet_number": { "type": "string", "default": "A-101" },
                        "scale_label": { "type": "string", "default": "1:100" },
                        "cut_z_mm": { "type": "number", "default": 1500.0 },
                        "section_y_mm": { "type": "number", "default": 3600.0 }
                    }
                }),
            ),
            McpToolDef::new(
                "render_quad_rhino",
                "Render a 64px-aligned Rhino 4-Viewport composite PNG (Top | Perspective / Front | Right) showing CPlane grids, world axes, and NURBS isocurves.",
                json!({
                    "type": "object",
                    "required": ["out_png"],
                    "properties": {
                        "out_png": { "type": "string" },
                        "style": { "type": "string", "enum": ["technical", "ink-ao", "blueprint", "clay"], "default": "technical" },
                        "width": { "type": "integer", "default": 1024 },
                        "height": { "type": "integer", "default": 768 },
                        "title": { "type": "string" }
                    }
                }),
            ),
            McpToolDef::new(
                "nurbs_vault_preset",
                "Evaluate and optionally bake the built-in Water Court rational NURBS timber vault pavilion preset.",
                json!({
                    "type": "object",
                    "properties": {
                        "bake": { "type": "boolean", "default": true },
                        "out_graph": { "type": "string" }
                    }
                }),
            ),
            McpToolDef::new(
                "teamwork_publish_or_join",
                "Publish the active document to a Mr.Arch Teamwork server or join an existing collaborative project.",
                json!({
                    "type": "object",
                    "required": ["server_url", "project_id", "user", "mode"],
                    "properties": {
                        "server_url": { "type": "string" },
                        "project_id": { "type": "string" },
                        "user": { "type": "string" },
                        "mode": { "type": "string", "enum": ["publish", "join"] }
                    }
                }),
            ),
            McpToolDef::new(
                "teamwork_reserve_or_release",
                "Reserve or release exclusive BIM element locks (auto-grouping host walls and hosted openings) on a Teamwork server.",
                json!({
                    "type": "object",
                    "required": ["server_url", "project_id", "user", "action"],
                    "properties": {
                        "server_url": { "type": "string" },
                        "project_id": { "type": "string" },
                        "user": { "type": "string" },
                        "action": { "type": "string", "enum": ["reserve", "release"] },
                        "element_ids": { "type": "array", "items": { "type": "integer" }, "default": [] }
                    }
                }),
            ),
            McpToolDef::new(
                "teamwork_sync",
                "Send local document deltas, receive remote updates, or perform combined send-and-receive synchronization with a Teamwork server.",
                json!({
                    "type": "object",
                    "required": ["server_url", "project_id", "user", "mode"],
                    "properties": {
                        "server_url": { "type": "string" },
                        "project_id": { "type": "string" },
                        "user": { "type": "string" },
                        "mode": { "type": "string", "enum": ["send", "receive", "send_and_receive"] },
                        "release_after_send": { "type": "boolean", "default": false }
                    }
                }),
            ),
        ]
    }

    fn call_tool(
        &mut self,
        name: &str,
        args: Value,
        doc: &mut Document,
    ) -> Option<Result<Value, McpToolError>> {
        match name {
            "graph_evaluate" => Some(handle_graph_evaluate(args, doc)),
            "render_npr" => Some(handle_render_npr(args, doc)),
            "export_dxf" => Some(handle_export_dxf(args, doc)),
            "bim_schedule" => Some(handle_bim_schedule(args, doc)),
            "ifc_export" => Some(handle_ifc_export(args, doc)),
            "ifc_import" => Some(handle_ifc_import(args, doc)),
            "sheet_generate" => Some(handle_sheet_generate(args, doc)),
            "render_quad_rhino" => Some(handle_render_quad_rhino(args, doc)),
            "nurbs_vault_preset" => Some(handle_nurbs_vault_preset(args, doc)),
            "teamwork_publish_or_join" => Some(handle_teamwork_publish_or_join(args, doc)),
            "teamwork_reserve_or_release" => Some(handle_teamwork_reserve_or_release(args, doc)),
            "teamwork_sync" => Some(handle_teamwork_sync(args, doc)),
            _ => None,
        }
    }
}

fn handle_graph_evaluate(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let graph = match args.get("graph_path").and_then(Value::as_str) {
        Some(p) => NodeGraph::load(Path::new(p))
            .map_err(|e| McpToolError::domain(format!("failed to load graph: {e}")))?,
        None => match args
            .get("preset")
            .and_then(Value::as_str)
            .unwrap_or("courtyard")
        {
            "courtyard" => preset_courtyard_pavilion_graph(),
            "nurbs-vault" | "vault" => preset_nurbs_vault_pavilion_graph(),
            other => {
                return Err(McpToolError::invalid_params(format!(
                    "unknown preset '{other}', expected 'courtyard' or 'nurbs-vault'"
                )))
            }
        },
    };
    let eval = graph
        .evaluate()
        .map_err(|e| McpToolError::domain(format!("graph evaluation failed: {e}")))?;
    let do_bake = args.get("bake").and_then(Value::as_bool).unwrap_or(true);
    let delta = if do_bake {
        Some(
            graph
                .bake_to_document(doc)
                .map_err(|e| McpToolError::domain(format!("graph bake failed: {e}")))?,
        )
    } else {
        None
    };
    Ok(json!({
        "graph_name": graph.name,
        "stats": eval.stats,
        "delta_report": delta,
    }))
}

fn handle_nurbs_vault_preset(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let graph = preset_nurbs_vault_pavilion_graph();
    if let Some(out_graph) = args.get("out_graph").and_then(Value::as_str) {
        let p = Path::new(out_graph);
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| McpToolError::domain(e.to_string()))?;
            }
        }
        graph
            .save(p)
            .map_err(|e| McpToolError::domain(e.to_string()))?;
    }
    let eval = graph
        .evaluate()
        .map_err(|e| McpToolError::domain(format!("vault evaluation failed: {e}")))?;
    let do_bake = args.get("bake").and_then(Value::as_bool).unwrap_or(true);
    let delta = if do_bake {
        Some(
            graph
                .bake_to_document(doc)
                .map_err(|e| McpToolError::domain(format!("vault bake failed: {e}")))?,
        )
    } else {
        None
    };
    Ok(json!({
        "graph_name": graph.name,
        "stats": eval.stats,
        "delta_report": delta,
    }))
}

fn handle_render_npr(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let out_png = args
        .get("out_png")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'out_png'"))?;
    let s = args
        .get("style")
        .and_then(Value::as_str)
        .unwrap_or("technical");
    let style = parse_style(s).map_err(McpToolError::invalid_params)?;
    let v = args.get("view").and_then(Value::as_str).unwrap_or("iso-ne");
    let view = parse_view(v).map_err(McpToolError::invalid_params)?;
    let req_w = args.get("width").and_then(Value::as_u64).unwrap_or(1024) as u32;
    let req_h = args.get("height").and_then(Value::as_u64).unwrap_or(768) as u32;
    let dims = AlignedDims::snap_to_64(req_w, req_h)
        .map_err(|e| McpToolError::invalid_params(e.to_string()))?;
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&doc.metadata.project_name)
        .to_string();

    let tess = DocumentTessellator;
    let bodies = tess.tessellate_document(doc);
    let opts = RenderOptions {
        width: req_w,
        height: req_h,
        style,
        camera: view,
        section: doc.section_plane,
        title,
        ..Default::default()
    };

    let png = render_png(&bodies, &opts)
        .map_err(|e| McpToolError::domain(format!("PNG render failed: {e}")))?;
    write_parent_and_bytes(Path::new(out_png), &png).map_err(McpToolError::domain)?;

    let out_svg = args.get("out_svg").and_then(Value::as_str);
    if let Some(svg_path) = out_svg {
        let svg = render_svg(&bodies, &opts)
            .map_err(|e| McpToolError::domain(format!("SVG render failed: {e}")))?;
        write_parent_and_bytes(Path::new(svg_path), svg.as_bytes())
            .map_err(McpToolError::domain)?;
    }

    Ok(json!({
        "png_path": out_png,
        "svg_path": out_svg,
        "width": dims.canvas_w,
        "height": dims.canvas_h,
        "style": style.label(),
        "bytes": png.len(),
    }))
}

fn handle_render_quad_rhino(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let out_png = args
        .get("out_png")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'out_png'"))?;
    let s = args
        .get("style")
        .and_then(Value::as_str)
        .unwrap_or("technical");
    let style = parse_style(s).map_err(McpToolError::invalid_params)?;
    let req_w = args.get("width").and_then(Value::as_u64).unwrap_or(1024) as u32;
    let req_h = args.get("height").and_then(Value::as_u64).unwrap_or(768) as u32;
    let dims = AlignedDims::snap_to_64(req_w, req_h)
        .map_err(|e| McpToolError::invalid_params(e.to_string()))?;
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&doc.metadata.project_name)
        .to_string();

    let bodies = DocumentTessellator.tessellate_document(doc);
    let opts = QuadViewportOptions {
        width: req_w,
        height: req_h,
        style,
        section: doc.section_plane,
        title,
        ..Default::default()
    };
    let png = render_quad_viewport_png(&bodies, &opts)
        .map_err(|e| McpToolError::domain(format!("quad viewport render failed: {e}")))?;
    write_parent_and_bytes(Path::new(out_png), &png).map_err(McpToolError::domain)?;

    Ok(json!({
        "png_path": out_png,
        "width": dims.canvas_w,
        "height": dims.canvas_h,
        "style": style.label(),
        "bytes": png.len(),
    }))
}

fn handle_export_dxf(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let out_dxf = args
        .get("out_dxf")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'out_dxf'"))?;
    let tess = DocumentTessellator;
    let bodies = tess.tessellate_document(doc);

    let drawing = if let Some(y_mm) = args.get("section_y_mm").and_then(Value::as_f64) {
        let plane = Plane3d::vertical_y_at(y_mm);
        slice_vertical_section(doc, &bodies, &plane)
    } else {
        let cut_z = args
            .get("cut_z_mm")
            .and_then(Value::as_f64)
            .unwrap_or(1500.0);
        slice_horizontal_plan(doc, &bodies, cut_z)
    };
    let dxf = export_dxf_r2000(&drawing);
    let dxf_path = Path::new(out_dxf);
    write_parent_and_bytes(dxf_path, dxf.as_bytes()).map_err(McpToolError::domain)?;

    let dwg_status = if let Some(out_dwg) = args.get("out_dwg").and_then(Value::as_str) {
        let dwg_path = Path::new(out_dwg);
        if let Some(parent) = dwg_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        Some(try_convert_dxf_to_dwg(dxf_path, dwg_path))
    } else {
        None
    };

    Ok(json!({
        "dxf_path": out_dxf,
        "polylines": drawing.polylines.len(),
        "lines": drawing.lines.len(),
        "arcs": drawing.arcs.len(),
        "circles": drawing.circles.len(),
        "texts": drawing.texts.len(),
        "dwg_conversion": dwg_status,
    }))
}

fn handle_ifc_export(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let out_ifc = args
        .get("out_ifc")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'out_ifc'"))?;
    let bodies = DocumentTessellator.tessellate_document(doc);
    let path = Path::new(out_ifc);
    export_ifc4_file(path, doc, &bodies)
        .map_err(|e| McpToolError::domain(format!("IFC4 export failed: {e}")))?;
    let bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Ok(json!({
        "ifc_path": out_ifc,
        "schema": "IFC4",
        "elements": doc.elements.len(),
        "bytes": bytes,
    }))
}

fn handle_ifc_import(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let ifc_path = args
        .get("ifc_path")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'ifc_path'"))?;
    let replace = args.get("replace").and_then(Value::as_bool).unwrap_or(true);
    let imported = import_ifc_file(Path::new(ifc_path))
        .map_err(|e| McpToolError::domain(format!("IFC import failed: {e}")))?;
    let imported_count = imported.elements.len();
    if replace {
        *doc = imported;
    } else {
        for story in imported.stories.values() {
            if !doc.stories.contains_key(&story.id) {
                let _ = doc.apply_op(Op::AddStory {
                    story: story.clone(),
                });
            }
        }
        let mut id_map = std::collections::BTreeMap::new();
        for (&old_id, el) in &imported.elements {
            if matches!(el, BimElement::Opening { .. }) {
                continue;
            }
            let new_id = doc.alloc_element_id();
            id_map.insert(old_id, new_id);
            let mut copy = el.clone();
            rewrite_id(&mut copy, new_id);
            let _ = doc.apply_op(Op::AddElement { element: copy });
        }
        for (&old_id, el) in &imported.elements {
            if let BimElement::Opening { host_wall_id, .. } = el {
                if let Some(&new_host) = id_map.get(host_wall_id) {
                    let new_id = doc.alloc_element_id();
                    let mut copy = el.clone();
                    rewrite_id(&mut copy, new_id);
                    if let BimElement::Opening {
                        host_wall_id: hw, ..
                    } = &mut copy
                    {
                        *hw = new_host;
                    }
                    let _ = doc.apply_op(Op::AddElement { element: copy });
                    id_map.insert(old_id, new_id);
                }
            }
        }
    }
    Ok(json!({
        "ifc_path": ifc_path,
        "imported_elements": imported_count,
        "total_elements": doc.elements.len(),
        "gfa_m2": doc.gross_floor_area_m2(),
    }))
}

fn rewrite_id(el: &mut BimElement, id: ElementId) {
    match el {
        BimElement::Wall { id: eid, .. }
        | BimElement::Opening { id: eid, .. }
        | BimElement::Slab { id: eid, .. }
        | BimElement::Column { id: eid, .. }
        | BimElement::Roof { id: eid, .. }
        | BimElement::Stair { id: eid, .. }
        | BimElement::Room { id: eid, .. }
        | BimElement::NurbsSurface { id: eid, .. } => *eid = id,
        BimElement::DirectSolid { id: eid, mesh, .. } => {
            *eid = id;
            mesh.element_id = id;
        }
    }
}

fn handle_sheet_generate(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let sheet_number = args
        .get("sheet_number")
        .and_then(Value::as_str)
        .unwrap_or("A-101")
        .to_string();
    let scale_label = args
        .get("scale_label")
        .and_then(Value::as_str)
        .unwrap_or("1:100")
        .to_string();
    let cut_z_mm = args
        .get("cut_z_mm")
        .and_then(Value::as_f64)
        .unwrap_or(1500.0);
    let section_y_mm = args
        .get("section_y_mm")
        .and_then(Value::as_f64)
        .unwrap_or(3600.0);

    let bodies = DocumentTessellator.tessellate_document(doc);
    let opts = SheetOptions {
        sheet_number: sheet_number.clone(),
        project_name: doc.metadata.project_name.clone(),
        author: doc.metadata.author.clone(),
        scale_label: scale_label.clone(),
        cut_z_mm,
        section_y_mm,
    };
    let sheet = compose_architectural_sheet(doc, &bodies, &opts);

    let out_pdf = args.get("out_pdf").and_then(Value::as_str);
    if let Some(p) = out_pdf {
        let bytes = export_sheet_pdf(&sheet);
        write_parent_and_bytes(Path::new(p), &bytes).map_err(McpToolError::domain)?;
    }

    let out_svg = args.get("out_svg").and_then(Value::as_str);
    if let Some(p) = out_svg {
        let svg = export_sheet_svg(&sheet);
        write_parent_and_bytes(Path::new(p), svg.as_bytes()).map_err(McpToolError::domain)?;
    }

    let out_dxf = args.get("out_dxf").and_then(Value::as_str);
    let mut dwg_status = None;
    if let Some(p) = out_dxf {
        let dxf = export_sheet_dxf_r2000(&sheet);
        let dxf_path = Path::new(p);
        write_parent_and_bytes(dxf_path, dxf.as_bytes()).map_err(McpToolError::domain)?;
        if let Some(dwg) = args.get("out_dwg").and_then(Value::as_str) {
            let dwg_path = Path::new(dwg);
            if let Some(parent) = dwg_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            dwg_status = Some(try_convert_dxf_to_dwg(dxf_path, dwg_path));
        }
    }

    let out_png = args.get("out_png").and_then(Value::as_str);
    if let Some(p) = out_png {
        let preview_opts = SheetPreviewOptions {
            width: DEFAULT_SHEET_WIDTH,
            height: DEFAULT_SHEET_HEIGHT,
            sheet_number: sheet_number.clone(),
            sheet_title: doc.metadata.project_name.clone(),
            scale_label: scale_label.clone(),
            plan_cut_z_mm: cut_z_mm,
            section_cut_y_mm: section_y_mm,
            ..Default::default()
        };
        let png = render_sheet_preview_png(doc, &bodies, &preview_opts)
            .map_err(|e| McpToolError::domain(format!("sheet PNG failed: {e}")))?;
        write_parent_and_bytes(Path::new(p), &png).map_err(McpToolError::domain)?;
    }

    Ok(json!({
        "sheet_number": sheet_number,
        "scale_label": scale_label,
        "scale_denominator": sheet.scale_denominator,
        "pdf_path": out_pdf,
        "svg_path": out_svg,
        "png_path": out_png,
        "dxf_path": out_dxf,
        "dwg_conversion": dwg_status,
    }))
}

fn handle_teamwork_publish_or_join(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let server_url = args
        .get("server_url")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'server_url'"))?;
    let project_id = args
        .get("project_id")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'project_id'"))?;
    let user = args
        .get("user")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'user'"))?;
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'mode'"))?;

    let client =
        TeamworkClient::new(server_url).map_err(|e| McpToolError::domain(e.to_string()))?;
    match mode {
        "publish" => {
            let pub_resp = client
                .publish_project_with_id(Some(project_id), doc)
                .map_err(|e| McpToolError::domain(e.to_string()))?;
            let join_resp = client
                .join(&pub_resp.project_id, user)
                .map_err(|e| McpToolError::domain(e.to_string()))?;
            *doc = join_resp.document;
            doc.reservations = join_resp.reservations.clone();
            doc.teamwork_project_id = Some(join_resp.project_id.clone());
            Ok(json!({
                "mode": "publish",
                "project_id": join_resp.project_id,
                "revision": join_resp.revision,
                "active_users": join_resp.active_users,
                "reservations": join_resp.reservations,
            }))
        }
        "join" => {
            let join_resp = client
                .join(project_id, user)
                .map_err(|e| McpToolError::domain(e.to_string()))?;
            *doc = join_resp.document;
            doc.reservations = join_resp.reservations.clone();
            doc.teamwork_project_id = Some(join_resp.project_id.clone());
            Ok(json!({
                "mode": "join",
                "project_id": join_resp.project_id,
                "revision": join_resp.revision,
                "active_users": join_resp.active_users,
                "reservations": join_resp.reservations,
                "elements": doc.elements.len(),
            }))
        }
        other => Err(McpToolError::invalid_params(format!(
            "unknown mode '{other}', expected 'publish' or 'join'"
        ))),
    }
}

fn handle_teamwork_reserve_or_release(
    args: Value,
    doc: &mut Document,
) -> Result<Value, McpToolError> {
    let server_url = args
        .get("server_url")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'server_url'"))?;
    let project_id = args
        .get("project_id")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'project_id'"))?;
    let user = args
        .get("user")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'user'"))?;
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'action'"))?;
    let ids: Vec<ElementId> = args
        .get("element_ids")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();

    let client =
        TeamworkClient::new(server_url).map_err(|e| McpToolError::domain(e.to_string()))?;
    match action {
        "reserve" => {
            let resp = client
                .reserve(project_id, user, &ids)
                .map_err(|e| McpToolError::domain(e.to_string()))?;
            doc.reservations = resp.reservations.clone();
            Ok(json!({
                "action": "reserve",
                "project_id": resp.project_id,
                "reserved_ids": resp.reserved_ids,
                "reservations": resp.reservations,
            }))
        }
        "release" => {
            let resp = client
                .release(project_id, user, &ids)
                .map_err(|e| McpToolError::domain(e.to_string()))?;
            doc.reservations = resp.reservations.clone();
            Ok(json!({
                "action": "release",
                "project_id": resp.project_id,
                "released_ids": resp.released_ids,
                "reservations": resp.reservations,
            }))
        }
        other => Err(McpToolError::invalid_params(format!(
            "unknown action '{other}', expected 'reserve' or 'release'"
        ))),
    }
}

fn handle_teamwork_sync(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let server_url = args
        .get("server_url")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'server_url'"))?;
    let project_id = args
        .get("project_id")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'project_id'"))?;
    let user = args
        .get("user")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'user'"))?;
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| McpToolError::invalid_params("missing required string 'mode'"))?;
    let release_after_send = args
        .get("release_after_send")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let client =
        TeamworkClient::new(server_url).map_err(|e| McpToolError::domain(e.to_string()))?;
    match mode {
        "send" | "send_and_receive" => {
            let remote = client
                .fetch_snapshot(project_id)
                .map_err(|e| McpToolError::domain(e.to_string()))?;
            let ops = diff_documents_to_ops(&remote, doc);
            let send_resp = if !ops.is_empty() {
                Some(
                    client
                        .send(
                            project_id,
                            &SendRequest::new(user, doc.revision, ops, release_after_send),
                        )
                        .map_err(|e| McpToolError::domain(e.to_string()))?,
                )
            } else {
                None
            };
            if mode == "send_and_receive" {
                let joined = client
                    .join(project_id, user)
                    .map_err(|e| McpToolError::domain(e.to_string()))?;
                *doc = joined.document;
                doc.reservations = joined.reservations.clone();
                doc.teamwork_project_id = Some(joined.project_id.clone());
                Ok(json!({
                    "mode": mode,
                    "project_id": joined.project_id,
                    "revision": joined.revision,
                    "sent": send_resp,
                    "reservations": joined.reservations,
                }))
            } else {
                Ok(json!({
                    "mode": mode,
                    "project_id": project_id,
                    "sent": send_resp,
                }))
            }
        }
        "receive" => {
            let joined = client
                .join(project_id, user)
                .map_err(|e| McpToolError::domain(e.to_string()))?;
            *doc = joined.document;
            doc.reservations = joined.reservations.clone();
            doc.teamwork_project_id = Some(joined.project_id.clone());
            Ok(json!({
                "mode": "receive",
                "project_id": joined.project_id,
                "revision": joined.revision,
                "elements": doc.elements.len(),
                "reservations": joined.reservations,
            }))
        }
        other => Err(McpToolError::invalid_params(format!(
            "unknown mode '{other}', expected 'send', 'receive', or 'send_and_receive'"
        ))),
    }
}

fn handle_bim_schedule(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let sched = generate_bim_schedule(doc);
    let csv = sched.to_csv();
    let ifc = sched.to_ifc_lite_json();
    if let Some(csv_path) = args.get("out_csv").and_then(Value::as_str) {
        write_parent_and_bytes(Path::new(csv_path), csv.as_bytes())
            .map_err(McpToolError::domain)?;
    }
    if let Some(ifc_path) = args.get("out_ifc_json").and_then(Value::as_str) {
        write_parent_and_bytes(Path::new(ifc_path), ifc.as_bytes())
            .map_err(McpToolError::domain)?;
    }
    serde_json::to_value(&sched).map_err(|e| McpToolError::domain(e.to_string()))
}

pub fn parse_style(raw: &str) -> Result<NprStyle, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "technical" | "technical-pen" | "make2d" | "pen" => Ok(NprStyle::TechnicalPen),
        "ink-ao" | "ink" | "ink-wash" | "vellum" => Ok(NprStyle::InkWashAo),
        "blueprint" | "cyanotype" | "bp" => Ok(NprStyle::Blueprint),
        "clay" | "clay-studio" | "massing" => Ok(NprStyle::ClayStudio),
        other => Err(format!(
            "Unknown style '{other}'; expected technical|ink-ao|blueprint|clay"
        )),
    }
}

pub fn parse_view(raw: &str) -> Result<CameraPreset, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "iso-ne" | "iso" | "isometric" => Ok(CameraPreset::IsometricNE),
        "iso-sw" => Ok(CameraPreset::IsometricSW),
        "plan" | "top" => Ok(CameraPreset::TopPlan),
        "south" | "front" => Ok(CameraPreset::SouthElevation),
        "east" | "side" => Ok(CameraPreset::EastElevation),
        "section" | "sec" => Ok(CameraPreset::SectionPerspective),
        other => Err(format!(
            "Unknown view '{other}'; expected iso-ne|iso-sw|plan|south|east|section"
        )),
    }
}

pub fn write_parent_and_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    fs::write(path, bytes).map_err(|e| e.to_string())
}

pub struct ShowcaseSummary {
    pub out_dir: PathBuf,
    pub element_count: usize,
    pub gfa_m2: f64,
    pub glazing_m2: f64,
    pub wwr: f64,
    pub png_files: Vec<PathBuf>,
    pub dwg_result: DwgConversionResult,
    pub sheet_dwg_result: DwgConversionResult,
    pub nurbs_element_count: usize,
}

/// Builds the complete **v0.2.0** showcase end-to-end:
/// - *Mist Courtyard Pavilion*: 4 NPR `1024×768` PNGs/SVGs, R2000 DXF/DWG, OBJ, BIM CSV/IFC-JSON,
///   ISO 10303-21 `pavilion.ifc`, and **A-101 Construction Sheet** (`1536×1088` PNG + PDF 1.4 + SVG + DXF + DWG).
/// - *Water Court Timber Vault*: rational NURBS canopy (`nurbs-vault.{archgraph.json,mrarch.json,ifc}`)
///   and **Rhino 4-Viewport composite** (`05-rhino-quad-nurbs.png`, `1024×768`).
pub fn run_demo_showcase(out_dir: &Path) -> Result<ShowcaseSummary, String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;

    // 1. Evaluate & bake parametric courtyard pavilion graph
    let graph = preset_courtyard_pavilion_graph();
    graph
        .save(&out_dir.join("pavilion.archgraph.json"))
        .map_err(|e| e.to_string())?;

    let mut doc = Document::new("Mist Courtyard Pavilion · 云栖庭院茶亭");
    graph
        .bake_to_document(&mut doc)
        .map_err(|e| e.to_string())?;

    // 2. Layer a Rhino command (stone garden stepping entry) and bilingual voice note (tea deck stair)
    let _ = execute_rhino_command(&mut doc, "RM TeaVeranda 4500,0 7500 1800 cat=Veranda");
    let _ = parse_and_execute_voice(&mut doc, "在南边建一条1.8米宽、高260毫米的入口石阶");

    doc.save_atomic(&out_dir.join("pavilion.mrarch.json"))
        .map_err(|e| e.to_string())?;

    let tess = DocumentTessellator;
    let bodies = tess.tessellate_document(&doc);

    let full_section = SectionPlane::default();
    let plan_cut = SectionPlane {
        enabled: true,
        origin: Vec3d::new(0.0, 0.0, 1500.0),
        normal: Vec3d::Z,
        poche_rgb: [28, 28, 32],
    };
    let section_persp_cut = SectionPlane {
        enabled: true,
        origin: Vec3d::new(0.0, 3600.0, 0.0),
        normal: Vec3d::Y,
        poche_rgb: [158, 52, 42],
    };

    let shots: [(&str, NprStyle, CameraPreset, SectionPlane, &str); 4] = [
        (
            "01-technical-pen-iso",
            NprStyle::TechnicalPen,
            CameraPreset::IsometricNE,
            full_section,
            "Mist Courtyard Pavilion · Make2D Isometric",
        ),
        (
            "02-ink-wash-section-persp",
            NprStyle::InkWashAo,
            CameraPreset::SectionPerspective,
            section_persp_cut,
            "Mist Courtyard Pavilion · Section Ink & Wash",
        ),
        (
            "03-blueprint-plan-cut",
            NprStyle::Blueprint,
            CameraPreset::TopPlan,
            plan_cut,
            "Mist Courtyard Pavilion · Plan Cut +1.50m",
        ),
        (
            "04-clay-studio-massing",
            NprStyle::ClayStudio,
            CameraPreset::IsometricSW,
            full_section,
            "Mist Courtyard Pavilion · Clay Massing",
        ),
    ];

    let mut png_files = Vec::with_capacity(6);
    for (stem, style, camera, section, title) in shots {
        let opts = RenderOptions {
            width: 1024,
            height: 768,
            style,
            camera,
            section,
            show_grid: !matches!(style, NprStyle::ClayStudio),
            show_shadows: true,
            show_title_block: true,
            title: title.into(),
            ..Default::default()
        };
        let png = render_png(&bodies, &opts).map_err(|e| e.to_string())?;
        let svg = render_svg(&bodies, &opts).map_err(|e| e.to_string())?;
        let png_path = out_dir.join(format!("{stem}.png"));
        let svg_path = out_dir.join(format!("{stem}.svg"));
        write_parent_and_bytes(&png_path, &png)?;
        write_parent_and_bytes(&svg_path, svg.as_bytes())?;
        png_files.push(png_path);
    }

    // 3. AutoCAD R2000 DXF plan & section + optional LibreDWG binary DWG
    let plan_dwg_2d = slice_horizontal_plan(&doc, &bodies, 1500.0);
    let plan_dxf = export_dxf_r2000(&plan_dwg_2d);
    let plan_dxf_path = out_dir.join("pavilion-plan-1500.dxf");
    write_parent_and_bytes(&plan_dxf_path, plan_dxf.as_bytes())?;

    let section_plane = Plane3d::vertical_y_at(3600.0);
    let sec_dwg_2d = slice_vertical_section(&doc, &bodies, &section_plane);
    let sec_dxf = export_dxf_r2000(&sec_dwg_2d);
    write_parent_and_bytes(&out_dir.join("pavilion-section.dxf"), sec_dxf.as_bytes())?;

    let dwg_result =
        try_convert_dxf_to_dwg(&plan_dxf_path, &out_dir.join("pavilion-plan-1500.dwg"));

    // 4. Wavefront OBJ, BIM-Lite quantity takeoff & IFC4 STEP export
    let obj = export_obj(&bodies);
    write_parent_and_bytes(&out_dir.join("pavilion.obj"), obj.as_bytes())?;

    let schedule = generate_bim_schedule(&doc);
    write_parent_and_bytes(
        &out_dir.join("bim-schedule.csv"),
        schedule.to_csv().as_bytes(),
    )?;
    write_parent_and_bytes(
        &out_dir.join("bim-schedule.ifc.json"),
        schedule.to_ifc_lite_json().as_bytes(),
    )?;
    export_ifc4_file(&out_dir.join("pavilion.ifc"), &doc, &bodies).map_err(|e| e.to_string())?;

    // 5. Water Court rational NURBS timber vault + Rhino 4-Viewport composite PNG
    let vault_graph = preset_nurbs_vault_pavilion_graph();
    vault_graph
        .save(&out_dir.join("nurbs-vault.archgraph.json"))
        .map_err(|e| e.to_string())?;
    let mut vault_doc = Document::new("Water Court Timber Vault");
    vault_graph
        .bake_to_document(&mut vault_doc)
        .map_err(|e| e.to_string())?;
    vault_doc
        .save_atomic(&out_dir.join("nurbs-vault.mrarch.json"))
        .map_err(|e| e.to_string())?;
    let vault_bodies = tess.tessellate_document(&vault_doc);
    export_ifc4_file(&out_dir.join("nurbs-vault.ifc"), &vault_doc, &vault_bodies)
        .map_err(|e| e.to_string())?;

    let quad_opts = QuadViewportOptions {
        width: 1024,
        height: 768,
        style: NprStyle::TechnicalPen,
        section: SectionPlane::default(),
        title: "Mist Water Court - Rational NURBS Timber Vault (Rhino 4-View)".into(),
        ..Default::default()
    };
    let quad_png =
        render_quad_viewport_png(&vault_bodies, &quad_opts).map_err(|e| e.to_string())?;
    let quad_png_path = out_dir.join("05-rhino-quad-nurbs.png");
    write_parent_and_bytes(&quad_png_path, &quad_png)?;
    png_files.push(quad_png_path);

    // 6. One-stop A3 Construction Sheet (Sheet A-101: PNG 1536×1088, PDF 1.4, SVG, DXF, DWG)
    let sheet_opts = SheetOptions {
        sheet_number: "A-101".into(),
        project_name: doc.metadata.project_name.clone(),
        author: doc.metadata.author.clone(),
        scale_label: "1:100".into(),
        cut_z_mm: 1500.0,
        section_y_mm: 3600.0,
    };
    let sheet = compose_architectural_sheet(&doc, &bodies, &sheet_opts);
    write_parent_and_bytes(&out_dir.join("sheet-A101.pdf"), &export_sheet_pdf(&sheet))?;
    write_parent_and_bytes(
        &out_dir.join("sheet-A101.svg"),
        export_sheet_svg(&sheet).as_bytes(),
    )?;
    let sheet_dxf_path = out_dir.join("sheet-A101.dxf");
    write_parent_and_bytes(&sheet_dxf_path, export_sheet_dxf_r2000(&sheet).as_bytes())?;
    let sheet_dwg_result = try_convert_dxf_to_dwg(&sheet_dxf_path, &out_dir.join("sheet-A101.dwg"));

    // Use pure ASCII project name for the 5x7 bitmap micro-font header on the PNG preview.
    let mut sheet_png_doc = doc.clone();
    sheet_png_doc.metadata.project_name = "Mist Courtyard Pavilion".into();
    let sheet_preview_opts = SheetPreviewOptions {
        width: DEFAULT_SHEET_WIDTH,
        height: DEFAULT_SHEET_HEIGHT,
        sheet_number: "A-101".into(),
        sheet_title: "MIST COURTYARD PAVILION".into(),
        scale_label: "1:100".into(),
        plan_cut_z_mm: 1500.0,
        section_cut_y_mm: 3600.0,
        ..Default::default()
    };
    let sheet_png = render_sheet_preview_png(&sheet_png_doc, &bodies, &sheet_preview_opts)
        .map_err(|e| e.to_string())?;
    let sheet_png_path = out_dir.join("06-sheet-A101.png");
    write_parent_and_bytes(&sheet_png_path, &sheet_png)?;
    png_files.push(sheet_png_path);

    Ok(ShowcaseSummary {
        out_dir: out_dir.to_path_buf(),
        element_count: doc.elements.len(),
        gfa_m2: schedule.gross_floor_area_m2,
        glazing_m2: schedule.glazing_area_m2,
        wwr: schedule.wwr,
        png_files,
        dwg_result,
        sheet_dwg_result,
        nurbs_element_count: vault_doc.elements.len(),
    })
}
