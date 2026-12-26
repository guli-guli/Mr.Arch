# Dual-Speed Interaction Design (`Rhino Efficiency × SketchUp Simplicity`)

## Core Workflow

1. **Mode-Less Direct Modeling (SketchUp)**:
   - Hovering over a planar face, edge, or BIM element highlights it live without switching tools.
   - `Space` selects; `W` draws walls; `R` starts rectangles; `P` triggers face-normal push-pull; arrow keys lock axes (`→ X`, `← Y`, `↑ Z`).
   - Post-commit numeric typing routes directly into the bottom-right **VCB** (`6000,4000`, `,4000`, `2.4m`, `300mm`) and calls `Document::amend_last_op(expected_revision, ...)` safely.
2. **High-Efficiency Command Grammar (Rhino)**:
   - Top persistent `Command:` bar supports case-insensitive aliases (`WA`, `REC`, `WIN`, `DR`, `SL`, `COL`, `COLGRID`, `RF`, `ST`, `RM`, `BOX`, `M`, `RO`, `DEL`, `SEL`, `SEC`, `UNDO`, `REDO`, `STORY`).
   - Relative (`@dx,dy`) and polar (`@len<deg`) coordinates normalize automatically to millimeters.
   - Live alias autocomplete pops beneath the Command Bar without blocking the viewport.
3. **Shortcut Hygiene (Zero VCB Conflicts)**:
   - **Never** bind bare digits `1`–`4` or `X` globally when typing inside VCB/Command/Voice inputs.
   - NPR Styles switch via the live **4-Style Pill** or `Alt+1` (*Technical Pen*), `Alt+2` (*Ink & Wash AO*), `Alt+3` (*Cyanotype Blueprint*), `Alt+4` (*Clay Studio*).
   - `V` focuses/toggles the Voice Command HUD only when no text input owns keyboard focus.
4. **Viewport-First Chrome**:
   - Canvas occupies `≥ 80%` of the Studio window.
   - Collapsible bottom drawer hosts the Grasshopper-like **Node Graph Canvas** with Bezier wires, sliders, and `Bake to BIM`.
   - Active `.mrarch.json` watcher polls metadata + bounded content digest every 250 ms while respecting `writer_nonce` and dirty local edits.
