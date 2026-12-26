# AI-Native MCP, CLI & Bilingual Voice Specification

## 1. MCP JSON-RPC 2.0 Server (`mrarch mcp`)

- **Protocol**: Strict line-delimited UTF-8 JSON-RPC 2.0 over `stdio` (`2025-06-18` default, negotiating `2024-11-05` if requested). Zero diagnostic logs on `stdout`.
- **Error Semantics**:
  - `-32700`: Parse error
  - `-32600`: Invalid Request
  - `-32601`: Method not found
  - `-32602`: Invalid params / unknown tool name
  - `-32603`: Internal error
  - Valid tool calls failing domain/geometric rules return `result.isError: true` with actionable warnings and **zero** document mutation.
- **Tool Catalog (18 core + 4 CLI-plugged extensions via `McpExtensionHost`)**:
  - Core (`mrarch-ai`): `project_inspect`, `project_save`, `project_load`, `bim_create_wall`, `bim_create_rect_walls`, `bim_place_opening`, `bim_create_slab`, `bim_column_grid`, `bim_create_roof`, `bim_create_stair`, `bim_define_room`, `direct_box`, `element_transform`, `element_delete`, `section_plane_set`, `rhino_command`, `voice_command`, `history_undo_redo`.
  - Extensions (`mrarch-cli`): `graph_evaluate`, `render_npr`, `export_dxf`, `bim_schedule`.
- **Verification Contract**: Every mutating tool returns a `DeltaReport` (`added_ids`, `modified_ids`, `removed_ids`, `total_elements`, `scene_bbox`, `gross_floor_area_m2`, `glazing_area_m2`, `warnings`).

## 2. Bilingual ZH/EN "Point & Speak" Voice Engine

- **UTF-8 Safety**: All tokenization and scanning use `.char_indices()` and `char` iterators — zero raw byte slicing.
- **Mandarin Numeral Normalization**:
  - `"三点三米"` → `3300 mm`
  - `"两米四"` → `2400 mm`
  - `"两米零五"` → `2050 mm`
  - `"一米半"` → `1500 mm`
  - `"十二米"` → `12000 mm`
  - `"240厚"` / `"300毫米"` → `240 mm` / `300 mm`
- **Deictic & Cardinal Context Binding**:
  - `"这面墙"` / `"当前墙"` / `"this wall"` / `"selected wall"` binds to active `Document.active_selection` when unambiguously selecting a wall.
  - `"南墙"` / `"北墙"` / `"东墙"` / `"西墙"` (`south`/`north`/`east`/`west wall`) resolves by wall centroid bounding extremes.
  - Ambiguous utterances (e.g., `"开一扇窗"` with multiple walls and no selection) return `clarification_question` with **zero** document mutation.
- **Local Adapter Contract**: `VoiceTranscript` JSON payload bridges macOS `whisper.cpp` / `SFSpeechRecognizer` input and shell-injection-safe `/usr/bin/say` spoken confirmation.

## 3. CLI (`mrarch`)

```sh
mrarch new model.mrarch.json
mrarch cmd model.mrarch.json "REC 0,0 12000 8000 thick=240mm h=3300mm"
mrarch voice model.mrarch.json "在南墙正中开一扇2.4米宽、2.1米高的落地窗，窗台高150毫米"
mrarch graph-run pavilion.archgraph.json --bake model.mrarch.json
mrarch render model.mrarch.json --style technical --view iso-ne --size 1024x768 --out view.png --svg view.svg
mrarch export-dxf model.mrarch.json --cut-z 1500 --out plan.dxf
mrarch bim-report model.mrarch.json --csv schedule.csv --ifc-json bim.ifc.json
mrarch demo-showcase --out-dir docs/showcase
mrarch mcp --project model.mrarch.json
```
