# Dual-Speed Interaction Design (`SketchUp Shortcuts × Rhino 4-View Precision`)

## 1. Exact SketchUp Single-Key Shortcuts (`mrarch-app`)

When no text input owns focus (`!text_input_focused`), bare single keys activate tools directly while digits `1..4` and unit suffixes (`2.4m`, `20cm`, `10ft`, `'`, `"`, CJK IME commits) remain collision-free for focusless VCB entry:

- **Modeling & Modify**: `Space` Select · `L`/`W` Line/Wall · `R` Rect · `C` Circle · `A` 2-Pt Arc · `P` Push/Pull · `M` Move · `Q` Rotate · `S` Scale · `F` Offset · `T` Tape Measure · `E` Eraser (cascade-safe) · `B` Material
- **Navigation & View**: `O` Orbit · `H` Pan · `Z` Zoom · `Shift+Z` Zoom Extents · `Cmd/Ctrl+4` Toggle Rhino 4-Viewport
- **Axis Locks**: `→` X · `←` Y · `↑` Z · `↓` Perpendicular / Free
- **NPR Styles & AI**: `Alt+1` Technical Pen · `Alt+2` Ink & Wash AO · `Alt+3` Cyanotype Blueprint · `Alt+4` Clay Studio · `/` or `:` or `Cmd/Ctrl+K` Command Bar · `V` Voice HUD

## 2. Rhino 4-Viewport, CPlanes & OSnap Bar

- **Layout**: `Top` (XY) | `Perspective` (true perspective) / `Front` (XZ) | `Right` (YZ), rendered via isolated per-pane `viewport ∩ clip_rect` OpenGL 3.2 Core / GLSL 150 scissor clearing and pane-aware CPlane grids/axes.
- **Maximize / Restore**: Double-click any `[Top]`/`[Perspective]`/`[Front]`/`[Right]` pill (interaction registered before tool clicks so zero accidental clicks leak into the viewport).
- **3D Picking**: Double-sided Möller–Trumbore raycasting against visible section-clipped triangles & Poché caps ensures `Select` and `Eraser` never pick empty corners of diagonal walls.
- **Status Bar**: Displays live pane-plane `X/Y/Z mm`, `CPlane`, `OSnap: End · Mid · Cen · Int · Perp · Grid`, `Ortho`, and `SmartTrack`.

## 3. Single-Pass Event Ordering & Teamwork Bar

- `egui::Event::Key`, `Event::Text`, and `Event::Ime(ImeEvent::Commit(_))` run in a single chronological pass so fast typing (`6000`+`Enter`, `2m`, `"3米"`) never reorders digits or loses suffixes.
- Compact **Teamwork Bar** (`Server`, `User`, `Join`, `Reserve`, `Send & Receive`, `Release All`) bridges to `mrarch-server` via `LiveTeamworkBridge` (2 s timeout), surfacing all server/conflict errors directly in the status bar and reconciling selection/section/digest after sync.
