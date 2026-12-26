//! Unified CLI library, 22-tool MCP extension host, and showcase generator for **Mr.Arch**.

use mrarch_ai::{
    execute_rhino_command, parse_and_execute_voice, McpExtensionHost, McpToolDef, McpToolError,
};
use mrarch_core::{
    AlignedDims, CameraPreset, Document, NprStyle, Plane3d, SectionPlane, Tessellator, Vec3d,
};
use mrarch_dwg::{
    export_dxf_r2000, export_obj, generate_bim_schedule, slice_horizontal_plan,
    slice_vertical_section, try_convert_dxf_to_dwg, DwgConversionResult,
};
use mrarch_graph::{preset_courtyard_pavilion_graph, NodeGraph};
use mrarch_kernel::DocumentTessellator;
use mrarch_render::{render_png, render_svg, RenderOptions};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// Extension host mounting 4 high-level engineering/rendering tools onto `mrarch-ai`'s
/// 18 core MCP tools (**22 tools total**).
#[derive(Debug, Default)]
pub struct CliExtensionHost;

impl McpExtensionHost for CliExtensionHost {
    fn extra_tools(&self) -> Vec<McpToolDef> {
        vec![
            McpToolDef::new(
                "graph_evaluate",
                "Evaluate an .archgraph.json parametric DAG (or built-in courtyard pavilion preset) and optionally bake it idempotently into the active document.",
                json!({
                    "type": "object",
                    "properties": {
                        "graph_path": { "type": "string", "description": "Path to .archgraph.json (omit to use built-in courtyard pavilion preset)" },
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
            _ => None,
        }
    }
}

fn handle_graph_evaluate(args: Value, doc: &mut Document) -> Result<Value, McpToolError> {
    let graph = match args.get("graph_path").and_then(Value::as_str) {
        Some(p) => NodeGraph::load(Path::new(p))
            .map_err(|e| McpToolError::domain(format!("failed to load graph: {e}")))?,
        None => preset_courtyard_pavilion_graph(),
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
}

/// Builds the signature **"Mist Courtyard Pavilion · 云栖庭院茶亭"** showcase end-to-end:
/// Graph bake -> Rhino command -> bilingual voice -> 4 NPR 1024×768 PNGs & SVGs ->
/// AutoCAD R2000 DXF & binary DWG -> OBJ -> BIM CSV/IFC-JSON.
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

    let mut png_files = Vec::with_capacity(shots.len());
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

    // 4. Wavefront OBJ & BIM-Lite quantity takeoff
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

    Ok(ShowcaseSummary {
        out_dir: out_dir.to_path_buf(),
        element_count: doc.elements.len(),
        gfa_m2: schedule.gross_floor_area_m2,
        glazing_m2: schedule.glazing_area_m2,
        wwr: schedule.wwr,
        png_files,
        dwg_result,
    })
}
