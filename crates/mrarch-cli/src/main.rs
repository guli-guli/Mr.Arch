//! Unified `mrarch` CLI & MCP stdio server entry point.

use mrarch_ai::{execute_rhino_command, parse_and_execute_voice, serve_stdio, McpSession};
use mrarch_cli::{
    parse_style, parse_view, run_demo_showcase, write_parent_and_bytes, CliExtensionHost,
};
use mrarch_core::{Document, Tessellator};
use mrarch_dwg::{
    export_dxf_r2000, generate_bim_schedule, slice_horizontal_plan, try_convert_dxf_to_dwg,
};
use mrarch_graph::NodeGraph;
use mrarch_kernel::DocumentTessellator;
use mrarch_render::{render_png, render_svg, RenderOptions};
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn usage() -> &'static str {
    "Mr.Arch CLI (v0.1.0 · Projects · 2026.10)
Usage:
  mrarch new <project.mrarch.json> [--name <title>]
  mrarch cmd <project.mrarch.json> \"<Rhino command>\"
  mrarch voice <project.mrarch.json> \"<ZH/EN utterance>\"
  mrarch graph-run <graph.archgraph.json> --bake <project.mrarch.json>
  mrarch render <project.mrarch.json> --style <technical|ink-ao|blueprint|clay> --view <iso-ne|iso-sw|plan|south|east|section> [--size 1024x768] --out <out.png> [--svg <out.svg>]
  mrarch export-dxf <project.mrarch.json> [--cut-z 1500] --out <out.dxf> [--dwg <out.dwg>]
  mrarch bim-report <project.mrarch.json> --csv <out.csv> --ifc-json <out.ifc.json>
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
                "Showcase generated in {}: {} elements, GFA {:.2} m², glazing {:.2} m², WWR {:.1}%, {} PNGs, DWG={:?}",
                summary.out_dir.display(),
                summary.element_count,
                summary.gfa_m2,
                summary.glazing_m2,
                summary.wwr * 100.0,
                summary.png_files.len(),
                summary.dwg_result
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
