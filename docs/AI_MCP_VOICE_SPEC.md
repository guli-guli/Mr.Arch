# AI-Native MCP, CLI & Bilingual Voice Specification (`v0.2.0`)

## 1. MCP JSON-RPC 2.0 Server (`mrarch mcp` — 30 Tools)

- **Protocol**: Strict line-delimited UTF-8 JSON-RPC 2.0 over `stdio` (`2025-06-18` default, negotiating `2024-11-05` if requested). Zero diagnostic logs on `stdout`.
- **Error Semantics**: `-32700` Parse, `-32600` Invalid Request, `-32601` Method not found, `-32602` Invalid params, `-32603` Internal error. Domain/geometry errors return `result.isError: true` with zero document mutation.
- **Core Tools (`18`, `mrarch-ai`)**: `project_inspect`, `project_save`, `project_load`, `bim_create_wall`, `bim_create_rect_walls`, `bim_place_opening`, `bim_create_slab`, `bim_column_grid`, `bim_create_roof`, `bim_create_stair`, `bim_define_room`, `direct_box`, `element_transform`, `element_delete`, `section_plane_set`, `rhino_command`, `voice_command`, `history_undo_redo`.
- **Extension Tools (`12`, `mrarch-cli`)**: `graph_evaluate`, `render_npr`, `export_dxf`, `bim_schedule`, `ifc_export`, `ifc_import`, `sheet_generate`, `render_quad_rhino`, `nurbs_vault_preset`, `teamwork_publish_or_join`, `teamwork_reserve_or_release`, `teamwork_sync`.

## 2. Rhino NURBS Command Grammar & Bilingual Voice

- **New NURBS Commands (`mrarch-ai`)**: `CIRCLE` (`CIR`), `ARC` (`start=` / `sweep=` signed delta / `end=` / 3-point), `INTERPCRV` (`CRV`/`SPLINE`), `LOFT` (live document curve resolution + homogeneous rational interpolation), `VAULT` (`CANOPY`/`SHELL`), and `SEL nurbs`.
- **Vault Voice Intents**: Unpunctuated ZH/EN prefix & suffix role binding (`"生成跨度12米深8米矢高1.8米的双曲拱顶"`, `"Create a 12m span 8m deep 1.8m rise vaulted canopy"`), barrel vaults (`"筒拱"` / `"barrel vault"`), bare multiplication & unit-omission clarification guards.
- **Cross-Platform TTS**: `tts_say_args` dispatches safely on macOS (`say --`), Windows (`powershell` single-quote-escaped `System.Speech`), and Linux (`spd-say --`).

## 3. CLI (`mrarch`)

```sh
mrarch new model.mrarch.json
mrarch cmd model.mrarch.json "REC 0,0 12000 8000 thick=240mm h=3300mm"
mrarch voice model.mrarch.json "生成跨度12米深8米矢高1.8米的双曲拱顶"
mrarch graph-run vault.archgraph.json --bake model.mrarch.json
mrarch render model.mrarch.json --style technical --view iso-ne --size 1024x768 --out view.png --svg view.svg
mrarch render-quad model.mrarch.json --style technical --size 1024x768 --out quad.png
mrarch export-dxf model.mrarch.json --cut-z 1500 --out plan.dxf --dwg plan.dwg
mrarch export-ifc model.mrarch.json --out model.ifc
mrarch import-ifc model.ifc --out reimported.mrarch.json
mrarch sheet model.mrarch.json --pdf A-101.pdf --svg A-101.svg --png A-101.png --dxf A-101.dxf --dwg A-101.dwg
mrarch teamwork <publish|join|reserve|release|send|receive|status> --server http://127.0.0.1:7878 ...
mrarch demo-showcase --out-dir docs/showcase
mrarch mcp --project model.mrarch.json
```
