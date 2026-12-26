//! Unified `mrarch` CLI & MCP stdio server entry point (v0.2.0).

use mrarch_ai::{execute_rhino_command, parse_and_execute_voice, serve_stdio, McpSession};
use mrarch_cli::{
    diff_documents_to_ops, parse_style, parse_view, run_demo_showcase, write_parent_and_bytes,
    CliExtensionHost,
};
use mrarch_core::{Document, ElementId, Tessellator};
use mrarch_dwg::{
    compose_architectural_sheet, export_dxf_r2000, export_sheet_dxf_r2000, export_sheet_pdf,
    export_sheet_svg, generate_bim_schedule, slice_horizontal_plan, try_convert_dxf_to_dwg,
    SheetOptions,
};
use mrarch_graph::NodeGraph;
use mrarch_ifc::{export_ifc4_file, import_ifc_file};
use mrarch_kernel::DocumentTessellator;
use mrarch_render::{
    render_png, render_quad_viewport_png, render_sheet_preview_png, render_svg,
    QuadViewportOptions, RenderOptions, SheetPreviewOptions, DEFAULT_SHEET_HEIGHT,
    DEFAULT_SHEET_WIDTH,
};
use mrarch_server::{SendRequest, TeamworkClient};
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn usage() -> &'static str {
    "Mr.Arch CLI (v0.2.0 · Projects · 2026.10)
Usage:
  mrarch new <project.mrarch.json> [--name <title>]
  mrarch cmd <project.mrarch.json> \"<Rhino command>\"
  mrarch voice <project.mrarch.json> \"<ZH/EN utterance>\"
  mrarch graph-run <graph.archgraph.json> --bake <project.mrarch.json>
  mrarch render <project.mrarch.json> --style <technical|ink-ao|blueprint|clay> --view <iso-ne|iso-sw|plan|south|east|section> [--size 1024x768] --out <out.png> [--svg <out.svg>]
  mrarch render-quad <project.mrarch.json> [--style technical] [--size 1024x768] --out <out.png>
  mrarch export-dxf <project.mrarch.json> [--cut-z 1500] --out <out.dxf> [--dwg <out.dwg>]
  mrarch export-ifc <project.mrarch.json> --out <out.ifc>
  mrarch import-ifc <in.ifc> --out <project.mrarch.json>
  mrarch sheet <project.mrarch.json> [--pdf <out.pdf>] [--svg <out.svg>] [--png <out.png>] [--dxf <out.dxf>] [--dwg <out.dwg>] [--number A-101] [--scale 1:100] [--cut-z 1500] [--section-y 3600]
  mrarch bim-report <project.mrarch.json> --csv <out.csv> --ifc-json <out.ifc.json>
  mrarch teamwork <publish|join|reserve|release|send|receive|status> --server <url> [--project-id <id>] [--user <name>] [--file <project.mrarch.json>] [--ids 1,2]
  mrarch demo-showcase --out-dir <dir>
  mrarch mcp [--project <project.mrarch.json>]"
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn parse_size(raw: &str) -> Result<(u32, u32), String> {
    let (w, h) = raw
        .split_once('x')
        .or_else(|| raw.split_once('X'))
        .ok_or_else(|| format!("Invalid --size '{raw}', expected WxH (e.g. 1024x768)"))?;
    let width = w.trim().parse::<u32>().map_err(|e| e.to_string())?;
    let height = h.trim().parse::<u32>().map_err(|e| e.to_string())?;
    Ok((width, height))
}

fn parse_ids(raw: &str) -> Result<Vec<ElementId>, String> {
    if raw.trim().is_empty() {
        return Ok(vec![]);
    }
    raw.split(',')
        .map(|tok| tok.trim().parse::<ElementId>().map_err(|e| e.to_string()))
        .collect()
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        return Err(usage().into());
    }

    match args[1].as_str() {
        "-h" | "--help" | "help" => {
            println!("{}", usage());
            Ok(())
        }
        "new" => {
            let path = args.get(2).ok_or_else(|| usage().to_string())?;
            let name = flag_value(&args, "--name").unwrap_or_else(|| "Mr.Arch Project".into());
            let mut doc = Document::new(name);
            doc.save_atomic(Path::new(path))
                .map_err(|e| e.to_string())?;
            println!("Created {path}");
            Ok(())
        }
        "cmd" => {
            let path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let cmd = args.get(3).ok_or_else(|| usage().to_string())?;
            let mut doc = Document::load(path).map_err(|e| e.to_string())?;
            let report = execute_rhino_command(&mut doc, cmd).map_err(|e| e.to_string())?;
            doc.save_atomic(path).map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            Ok(())
        }
        "voice" => {
            let path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let utterance = args.get(3).ok_or_else(|| usage().to_string())?;
            let mut doc = Document::load(path).map_err(|e| e.to_string())?;
            let res = parse_and_execute_voice(&mut doc, utterance);
            if res.executed {
                doc.save_atomic(path).map_err(|e| e.to_string())?;
            }
            println!("{}", serde_json::to_string_pretty(&res).unwrap());
            Ok(())
        }
        "graph-run" => {
            let graph_path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let bake_path = flag_value(&args, "--bake").ok_or_else(|| usage().to_string())?;
            let graph = NodeGraph::load(graph_path).map_err(|e| e.to_string())?;
            let bake_p = Path::new(&bake_path);
            let mut doc = if bake_p.exists() {
                Document::load(bake_p).map_err(|e| e.to_string())?
            } else {
                Document::new(&graph.name)
            };
            let report = graph
                .bake_to_document(&mut doc)
                .map_err(|e| e.to_string())?;
            doc.save_atomic(bake_p).map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            Ok(())
        }
        "render" => {
            let path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let style = parse_style(
                flag_value(&args, "--style")
                    .as_deref()
                    .unwrap_or("technical"),
            )?;
            let view = parse_view(flag_value(&args, "--view").as_deref().unwrap_or("iso-ne"))?;
            let (width, height) = match flag_value(&args, "--size") {
                Some(s) => parse_size(&s)?,
                None => (1024, 768),
            };
            let out = flag_value(&args, "--out").ok_or_else(|| usage().to_string())?;
            let out_svg = flag_value(&args, "--svg");

            let doc = Document::load(path).map_err(|e| e.to_string())?;
            let bodies = DocumentTessellator.tessellate_document(&doc);
            let opts = RenderOptions {
                width,
                height,
                style,
                camera: view,
                section: doc.section_plane,
                title: doc.metadata.project_name.clone(),
                ..Default::default()
            };
            let png = render_png(&bodies, &opts).map_err(|e| e.to_string())?;
            write_parent_and_bytes(Path::new(&out), &png)?;
            if let Some(svg_path) = out_svg {
                let svg = render_svg(&bodies, &opts).map_err(|e| e.to_string())?;
                write_parent_and_bytes(Path::new(&svg_path), svg.as_bytes())?;
            }
            println!("Rendered {out} ({} bytes)", png.len());
            Ok(())
        }
        "render-quad" => {
            let path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let style = parse_style(
                flag_value(&args, "--style")
                    .as_deref()
                    .unwrap_or("technical"),
            )?;
            let (width, height) = match flag_value(&args, "--size") {
                Some(s) => parse_size(&s)?,
                None => (1024, 768),
            };
            let out = flag_value(&args, "--out").ok_or_else(|| usage().to_string())?;
            let doc = Document::load(path).map_err(|e| e.to_string())?;
            let bodies = DocumentTessellator.tessellate_document(&doc);
            let opts = QuadViewportOptions {
                width,
                height,
                style,
                section: doc.section_plane,
                title: doc.metadata.project_name.clone(),
                ..Default::default()
            };
            let png = render_quad_viewport_png(&bodies, &opts).map_err(|e| e.to_string())?;
            write_parent_and_bytes(Path::new(&out), &png)?;
            println!("Rendered 4-viewport {out} ({} bytes)", png.len());
            Ok(())
        }
        "export-dxf" => {
            let path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let cut_z = flag_value(&args, "--cut-z")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(1500.0);
            let out = flag_value(&args, "--out").ok_or_else(|| usage().to_string())?;
            let dwg_out = flag_value(&args, "--dwg");

            let doc = Document::load(path).map_err(|e| e.to_string())?;
            let bodies = DocumentTessellator.tessellate_document(&doc);
            let drawing = slice_horizontal_plan(&doc, &bodies, cut_z);
            let dxf = export_dxf_r2000(&drawing);
            let dxf_path = Path::new(&out);
            write_parent_and_bytes(dxf_path, dxf.as_bytes())?;
            if let Some(dwg) = dwg_out {
                let res = try_convert_dxf_to_dwg(dxf_path, Path::new(&dwg));
                println!("DWG conversion: {res:?}");
            }
            println!("Exported DXF {out}");
            Ok(())
        }
        "export-ifc" => {
            let path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let out = flag_value(&args, "--out").ok_or_else(|| usage().to_string())?;
            let doc = Document::load(path).map_err(|e| e.to_string())?;
            let bodies = DocumentTessellator.tessellate_document(&doc);
            export_ifc4_file(Path::new(&out), &doc, &bodies).map_err(|e| e.to_string())?;
            println!("Exported IFC4 {out} ({} elements)", doc.elements.len());
            Ok(())
        }
        "import-ifc" => {
            let ifc_path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let out = flag_value(&args, "--out").ok_or_else(|| usage().to_string())?;
            let mut doc = import_ifc_file(ifc_path).map_err(|e| e.to_string())?;
            doc.save_atomic(Path::new(&out))
                .map_err(|e| e.to_string())?;
            println!(
                "Imported IFC {} -> {out} ({} elements, GFA {:.2} m²)",
                ifc_path.display(),
                doc.elements.len(),
                doc.gross_floor_area_m2()
            );
            Ok(())
        }
        "sheet" => {
            let path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let doc = Document::load(path).map_err(|e| e.to_string())?;
            let bodies = DocumentTessellator.tessellate_document(&doc);
            let number = flag_value(&args, "--number").unwrap_or_else(|| "A-101".into());
            let scale = flag_value(&args, "--scale").unwrap_or_else(|| "1:100".into());
            let cut_z = flag_value(&args, "--cut-z")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(1500.0);
            let section_y = flag_value(&args, "--section-y")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(3600.0);

            let opts = SheetOptions {
                sheet_number: number.clone(),
                project_name: doc.metadata.project_name.clone(),
                author: doc.metadata.author.clone(),
                scale_label: scale.clone(),
                cut_z_mm: cut_z,
                section_y_mm: section_y,
            };
            let sheet = compose_architectural_sheet(&doc, &bodies, &opts);
            if let Some(p) = flag_value(&args, "--pdf") {
                write_parent_and_bytes(Path::new(&p), &export_sheet_pdf(&sheet))?;
                println!("Exported sheet PDF {p}");
            }
            if let Some(p) = flag_value(&args, "--svg") {
                write_parent_and_bytes(Path::new(&p), export_sheet_svg(&sheet).as_bytes())?;
                println!("Exported sheet SVG {p}");
            }
            if let Some(p) = flag_value(&args, "--dxf") {
                let dxf_path = Path::new(&p);
                write_parent_and_bytes(dxf_path, export_sheet_dxf_r2000(&sheet).as_bytes())?;
                println!("Exported sheet DXF {p}");
                if let Some(dwg) = flag_value(&args, "--dwg") {
                    let res = try_convert_dxf_to_dwg(dxf_path, Path::new(&dwg));
                    println!("Sheet DWG conversion: {res:?}");
                }
            }
            if let Some(p) = flag_value(&args, "--png") {
                let preview = SheetPreviewOptions {
                    width: DEFAULT_SHEET_WIDTH,
                    height: DEFAULT_SHEET_HEIGHT,
                    sheet_number: number,
                    sheet_title: doc.metadata.project_name.clone(),
                    scale_label: scale,
                    plan_cut_z_mm: cut_z,
                    section_cut_y_mm: section_y,
                    ..Default::default()
                };
                let png =
                    render_sheet_preview_png(&doc, &bodies, &preview).map_err(|e| e.to_string())?;
                write_parent_and_bytes(Path::new(&p), &png)?;
                println!("Exported sheet PNG {p} ({} bytes)", png.len());
            }
            Ok(())
        }
        "teamwork" => {
            let sub = args.get(2).ok_or_else(|| usage().to_string())?;
            let server_url = flag_value(&args, "--server").ok_or_else(|| usage().to_string())?;
            let client = TeamworkClient::new(&server_url).map_err(|e| e.to_string())?;
            match sub.as_str() {
                "status" => {
                    let health = client.health().map_err(|e| e.to_string())?;
                    let projects = client.list_projects().map_err(|e| e.to_string())?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "health": health,
                            "projects": projects,
                        }))
                        .unwrap()
                    );
                    Ok(())
                }
                "publish" => {
                    let file = flag_value(&args, "--file").ok_or_else(|| usage().to_string())?;
                    let project_id = flag_value(&args, "--project-id");
                    let doc = Document::load(Path::new(&file)).map_err(|e| e.to_string())?;
                    let resp = client
                        .publish_project_with_id(project_id.as_deref(), &doc)
                        .map_err(|e| e.to_string())?;
                    println!("{}", serde_json::to_string_pretty(&resp).unwrap());
                    Ok(())
                }
                "join" => {
                    let project_id =
                        flag_value(&args, "--project-id").ok_or_else(|| usage().to_string())?;
                    let user = flag_value(&args, "--user").unwrap_or_else(|| "Architect".into());
                    let resp = client.join(&project_id, &user).map_err(|e| e.to_string())?;
                    if let Some(file) = flag_value(&args, "--file") {
                        let mut doc = resp.document.clone();
                        doc.reservations = resp.reservations.clone();
                        doc.teamwork_project_id = Some(resp.project_id.clone());
                        doc.save_atomic(Path::new(&file))
                            .map_err(|e| e.to_string())?;
                    }
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "project_id": resp.project_id,
                            "revision": resp.revision,
                            "active_users": resp.active_users,
                            "reservations": resp.reservations,
                        }))
                        .unwrap()
                    );
                    Ok(())
                }
                "reserve" => {
                    let project_id =
                        flag_value(&args, "--project-id").ok_or_else(|| usage().to_string())?;
                    let user = flag_value(&args, "--user").unwrap_or_else(|| "Architect".into());
                    let ids = parse_ids(&flag_value(&args, "--ids").unwrap_or_default())?;
                    let resp = client
                        .reserve(&project_id, &user, &ids)
                        .map_err(|e| e.to_string())?;
                    println!("{}", serde_json::to_string_pretty(&resp).unwrap());
                    Ok(())
                }
                "release" => {
                    let project_id =
                        flag_value(&args, "--project-id").ok_or_else(|| usage().to_string())?;
                    let user = flag_value(&args, "--user").unwrap_or_else(|| "Architect".into());
                    let ids = parse_ids(&flag_value(&args, "--ids").unwrap_or_default())?;
                    let resp = client
                        .release(&project_id, &user, &ids)
                        .map_err(|e| e.to_string())?;
                    println!("{}", serde_json::to_string_pretty(&resp).unwrap());
                    Ok(())
                }
                "send" => {
                    let project_id =
                        flag_value(&args, "--project-id").ok_or_else(|| usage().to_string())?;
                    let user = flag_value(&args, "--user").unwrap_or_else(|| "Architect".into());
                    let file = flag_value(&args, "--file").ok_or_else(|| usage().to_string())?;
                    let doc = Document::load(Path::new(&file)).map_err(|e| e.to_string())?;
                    let remote = client
                        .fetch_snapshot(&project_id)
                        .map_err(|e| e.to_string())?;
                    let ops = diff_documents_to_ops(&remote, &doc);
                    let resp = client
                        .send(
                            &project_id,
                            &SendRequest::new(user, doc.revision, ops, false),
                        )
                        .map_err(|e| e.to_string())?;
                    println!("{}", serde_json::to_string_pretty(&resp).unwrap());
                    Ok(())
                }
                "receive" => {
                    let project_id =
                        flag_value(&args, "--project-id").ok_or_else(|| usage().to_string())?;
                    let user = flag_value(&args, "--user").unwrap_or_else(|| "Architect".into());
                    let resp = client.join(&project_id, &user).map_err(|e| e.to_string())?;
                    if let Some(file) = flag_value(&args, "--file") {
                        let mut doc = resp.document.clone();
                        doc.reservations = resp.reservations.clone();
                        doc.teamwork_project_id = Some(resp.project_id.clone());
                        doc.save_atomic(Path::new(&file))
                            .map_err(|e| e.to_string())?;
                    }
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "project_id": resp.project_id,
                            "revision": resp.revision,
                            "reservations": resp.reservations,
                        }))
                        .unwrap()
                    );
                    Ok(())
                }
                other => Err(format!(
                    "Unknown teamwork subcommand '{other}'\n\n{}",
                    usage()
                )),
            }
        }
        "bim-report" => {
            let path = Path::new(args.get(2).ok_or_else(|| usage().to_string())?);
            let csv_out = flag_value(&args, "--csv");
            let ifc_out = flag_value(&args, "--ifc-json");
            let doc = Document::load(path).map_err(|e| e.to_string())?;
            let schedule = generate_bim_schedule(&doc);
            if let Some(p) = csv_out {
                write_parent_and_bytes(Path::new(&p), schedule.to_csv().as_bytes())?;
            }
            if let Some(p) = ifc_out {
                write_parent_and_bytes(Path::new(&p), schedule.to_ifc_lite_json().as_bytes())?;
            }
            println!("{}", schedule.to_ifc_lite_json());
            Ok(())
        }
        "demo-showcase" => {
            let out_dir = flag_value(&args, "--out-dir").unwrap_or_else(|| "docs/showcase".into());
            let summary = run_demo_showcase(&PathBuf::from(out_dir))?;
            println!(
                "Showcase generated in {}: {} pavilion + {} vault elements, GFA {:.2} m², glazing {:.2} m², WWR {:.1}%, {} PNGs, DWG={:?}, SheetDWG={:?}",
                summary.out_dir.display(),
                summary.element_count,
                summary.nurbs_element_count,
                summary.gfa_m2,
                summary.glazing_m2,
                summary.wwr * 100.0,
                summary.png_files.len(),
                summary.dwg_result,
                summary.sheet_dwg_result
            );
            Ok(())
        }
        "mcp" => {
            let project_path = flag_value(&args, "--project").map(PathBuf::from);
            let doc = match project_path.as_deref() {
                Some(p) if p.exists() => Document::load(p).map_err(|e| e.to_string())?,
                _ => Document::new("Mr.Arch MCP Session"),
            };
            let mut session = McpSession::new(doc);
            if let Some(p) = project_path {
                session = session.with_project_path(p);
            }
            let mut host = CliExtensionHost;
            session.set_extension_host(Box::new(std::mem::take(&mut host)));
            serve_stdio(&mut session).map_err(|e| e.to_string())
        }
        other => Err(format!("Unknown subcommand '{other}'\n\n{}", usage())),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}
