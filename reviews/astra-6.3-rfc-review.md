# Round 2 · Astra 6.3 cross-review

**Request changes on both RFCs.** Adopt Carbon’s interaction model and Neon’s presentation model. Freeze one edit protocol and one section query first. Otherwise an input correction can erase someone else’s edit, and the same wall can be solid in DXF and hollow on screen.

Reviewed [Carbon #3](../proposals/carbon/RFC.md) at `b1b5734` (C), [Neon #4](../proposals/neon/RFC.md) at `e7527a6` (N), against [Astra](../proposals/astra-6.3/RFC.md) at `62e54cf` (A). Numbers below are RFC lines. This is a specification review with numerical counterexamples. The checkout has no Rust workspace or runnable GL backend. P0 blocks integration. P1 blocks shipping the affected feature.

## 1. Scorecard

| Dimension / 10 | Carbon | Neon |
|---|---:|---:|
| Precision / correctness | 6 | 5 |
| Architectural fit | 8 | 8 |
| Implementation feasibility in v0.1.0 | 4 | 5 |
| Open-source longevity | 7 | 8 |
| Seam compatibility with `mrarch-core` | 4 | 5 |

Carbon’s headless reducer is easy to test. Its second document authority, unchecked replay and 24-tool promise drive the deductions. Neon’s CPU path and optional GPU tests give contributors a good entry point. Its minimum GL version, cut orientation and depth guarantee fail concrete cases. Both assume incompatible IDs and invalidation rules.

## 2. Concrete bugs, math, spec and edge cases

### Carbon

**P0 · Exactly one consumer per input event** (C78–128, 214–248, 255–281, N468–474). `RE` prefixes both `REC` and `REDO`. MRU ranking must never decide whether Enter edits history. Normalize keydown and committed text into one logical event, suppress shortcut repeats and route IME composition to text. Use one registry in Studio, CLI and tests. Neon’s global style keys would swallow the first digit of a dimension.

| Replay | Required outcome |
|---|---|
| `R`, hover, click | Arm immediately, freeze point 1. No document edit yet. |
| `R Enter`, then `F` | Rectangle confirmed. Promotion closed even at zero points. |
| `RE Enter` | Remain ambiguous, zero edits. Tab may complete visibly. |
| `REC / RF / RM / RO / REDO` + Enter | Rectangle / roof / room / rotate / redo exactly once. Disabled commands give an explicit error. |
| `R`, click, `M` | No promotion or Move. Keep gesture or report bad input. |
| After commit, `,4000 Enter`, then `P` | Preserve X, amend Y, seal once, arm push-pull. |

The grammar admits a leading comma but the gate drops it. Reject all-empty tuples. Accept `+` consistently, keep `2.4m` inside VCB and parse `6000,4000` by prompt type (point versus size). Typing owns caret keys. Clarification owns choice digits. Dispatch viewport shortcuts only after those consumers decline.

**P0 · Amend the tip atomically** (C83–86, 599–602, 836, N616). Commit A at revision 11, accept MCP edit B at 12, then Enter on A’s stale token. Popping the stack loses B. Applying A’s inverse can orphan B’s references. Bind the token to document, session, tip transaction and revision. Rebuild privately from A’s original before-image with frozen plane, anchors, dependencies and allocated IDs. Compare the tip again at publication. Success replaces its after-image, rotates the token, advances revision and emits the delta from the *previous visible state*. A second correction still uses A’s original baseline. Undo once restores pre-A content at a **new** revision. Redo restores the final correction. Invalid input preserves the last commit and editable buffer. Esc drops typing. Intervening edit, undo, reload or session change expires the token. No transient rollback may reach autosave or observers.

**P0 · The stated punch test cannot pass** (C291–297, 838). With outward-positive travel, `abs(-240 - 240) = 480`. Require `d < 0 && abs(d + thickness) <= 0.05 mm` for a UI snap, then validate a host-aligned rectangle through the actual solid. Reject rotated bounding-box substitutions and cuts through joins. A sill of −200 passes `sill <= 5` and a legal +4 mm web vanishes. Snap only within kernel ε, reject negative/out-of-bounds or undersized webs, preserve positive legal sills. A bare void must not silently add glass to WWR.

**P0 · Make the schema capable of producing its own report** (C321–413, 490–536, 563–586, 713, 840–842).

- The fixture binds the top to `sty_rf`. Changing only 1F floor-to-floor height leaves that top at 3300. Move RF explicitly for 3600. Resolve height as top minus base including both offsets. Validate IDs against map keys, references, layer cycles and locks before evaluation. Top-level `flatten` cannot preserve unknown nested fields on rewrite. Preserve them recursively or open unsupported schemas read-only.
- `L × H` measures nominal axis area. A 3000 mm branch butting a perpendicular 200 mm host exposes only 2900 mm along a full-height side. Report nominal and evaluated exposed areas separately. Reject overlapping openings before subtraction. For C842 specify overlapping vertical ranges too. A transom above the first window can share its station.
- C713’s **3.600 m²** opening gives gross WWR `3.6 / 19.8 = 0.181818…`. A 60 mm perimeter frame leaves at most **3.1464 m²** before mullions. Supply mullion widths or return unknown visible glass. Store exterior side explicitly. Reversing a baseline must flip the side and map center `s → L − s`, preserving compass bucket. Use the same half-open buckets in voice and takeoff. Return absent ratios for empty denominators.
- Translate loops before shoelace sums. Reject crossed, exterior or overlapping voids instead of clamping invalid area to zero. Intersect a room with the **union** of columns present at the measurement elevation. Two coincident 1 m² footprints must deduct at most 1 m². Reject overlapping counted floor regions until a weighted union policy exists. Define canopy `true` and bound factors to [0,1].
- C512’s circular segment is correct for the stated minor arc with nonnegative jamb. Handle zero rise separately and guard cancellation for shallow arcs. C841’s forced rise `3300 / 15 = 220` exceeds C525’s hard 200 limit. Reject before commit. The optimum needs a specified preferred tread. At 290 it selects 20 risers, at 300 it selects 21. Bound the search by both riser limits.

**P1 · Fix the MCP transcript** (C608–628, 658, 706–713, 826, 843–844).

- [2025-06-18 stdio](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports) requires one UTF-8 JSON message per line. Escape embedded newlines, flush replies, keep logs and sample comments off stdout. Buffer split multibyte reads until the delimiter. Reject [batch arrays](https://modelcontextprotocol.io/specification/2025-06-18/changelog) without executing any item. A domain batch fits inside one call.
- Replace T-MCP-01’s double initialize with independent [sessions](https://modelcontextprotocol.io/specification/2025-06-18/basic/lifecycle). Run initialize → negotiated capabilities/version → `notifications/initialized` → tools/list → tools/call. Offer a supported version on mismatch. Allow ping during negotiation. [Notifications](https://modelcontextprotocol.io/specification/2025-06-18/basic) receive no reply. Echo string or integer IDs exactly, reject null request IDs and keep retry keys separate from session-unique RPC IDs.
- [JSON-RPC](https://www.jsonrpc.org/specification) assigns −32700 to parse failure (unknown ID → null), −32600 to invalid envelopes, −32601 to unknown methods, −32602 to invalid params and −32603 to internal errors. Pre-init −32002 is local policy. A known `tools/call` with unknown tool follows the [MCP −32602 example](https://modelcontextprotocol.io/specification/2025-06-18/server/tools), contradicting C826. A valid call with impossible geometry returns `result.isError=true`, diagnostics and no commit. Validate structured output against any declared schema and include serialized JSON text for compatibility.
- C658 omits `auto_snap_grid`. A schema enforcing `multipleOf:64` rejects 1000 before the snapping code runs. Accept bounded integers plus an explicit mode, enforce alignment in the tool and test both outcomes.

**P1 · Never turn uncertainty into an edit** (C718–745, 763–780, 845–847). Decode bytes before text fuzzing. Lone surrogates belong in escaped JSON tests. Track original spans through normalization, fold numeric punctuation outside quoted names, and match longest units first. Require full token consumption. Test `两米零五 → 2050`, `一米半 → 1500`, `２米４厘米 → 2040`, `三点零五米 → 3050`. Clarify `一百二`, bare 30–49, missing units without a session default, or a missing sill/height without a preset. Keep signed deltas distinct from positive dimensions.

Freeze document revision, story, north, camera, hover face and witness, selection and ordered candidates at capture. A quoted label containing “这面墙” stays a label. A face needs more than an entity ID. At 45° choose east once. Zero candidates require a new target. Two candidates require a session-bound choice. If either changes before “第一面”, reject stale context and re-query. Publish chained intents together only after every slot resolves and validates.

### Neon

**P0 · The GL 3.2 baseline lacks the proposed attribute rate** (N112–116, 172–201, 294–337, 618). [Core 3.2](https://registry.khronos.org/OpenGL/specs/gl/glspec32.core.pdf) supports instanced draws. Advancing `i_p0…i_color` once per edge requires [3.3 divisors](https://docs.gl/gl3/glVertexAttribDivisor) or [ARB_instanced_arrays](https://registry.khronos.org/OpenGL/extensions/ARB/ARB_instanced_arrays.txt) with a loaded entry point. Probe the actual macOS context and function availability. Ship six expanded triangle vertices per edge on strict 3.2. Force that path even on a newer Apple Silicon context.

- Keep live VAOs including the fullscreen draw, capture element binding in the VAO and bind attributes before link or query afterwards. Keep [pre-link fragment bindings](https://docs.gl/gl3/glBindFragDataLocation) for GLSL 150. Pin the compatible [glow API](https://docs.rs/glow/latest/glow/trait.HasContext.html#tymethod.bind_frag_data_location) through the UI dependency. Check compile/link logs and actual output locations. No wide-line error assumption is needed.
- Shadow depth-only FBO needs draw **and** read set to `NONE`. Main FBO needs draw buffers [COLOR_ATTACHMENT0, COLOR_ATTACHMENT1] and compatible depth storage. Check completeness on creation and resize. Restrict color-only passes to attachment 0. Restore caller draw/read FBOs, viewport, scissor box, active texture/bindings, depth function, blend factors and masks as well as N184’s enables. T-GL-08 must read distinct colors from both outputs, then draw an egui sentinel after a 2× resize. A clean error flag alone passes a blank frame.
- Clip segments against the near plane and section before dividing by `w`. Reject empty viewports and zero projected length. Use matching `noperspective` qualifiers for screen distances and dash phase. Apply Retina scaling once. A segment crossing the eye must never streak across the viewport.

**P0 · Translation has the wrong sign and frame** (N54–68, 601, 612). For world-to-view rotation R and origin O, use `R(p−O) − R(eye−O)`. With identity R, eye 10 and point 12 relative to O, N68’s literal translation gives 22 instead of 2. An eye threshold does not bound vertices. At 50,000,000 mm, adjacent f32 values are 4 mm apart. Adding 1 mm rounds away. Keep stable tile-local vertices (≤8192 mm), compute tile-to-eye and rotation in f64 before packing, and cull or budget distant error in pixels. If O changes, update **every** dependent buffer or transform together, including caps and overlays. Test a nearby 1 mm gap translated 50 km with the camera, then cross the rebase threshold with zero dirty entities. Reject zero view direction before normalization.

**P0 · Poché winding is reversed** (N365–374, A329–351). Take cut normal +Z and outward face +X. The right edge of a CCW square runs +Y. N371 requires `(+Y × +X) · +Z > 0`, which evaluates to −1. Direct edges along `n_cut × n_face` in a basis with `u × v = n_cut`. For the kept side `n·p ≤ d`, [GLSL 1.50](https://registry.khronos.org/OpenGL/specs/gl/GLSLangSpec.1.50.pdf) needs `gl_ClipDistance[0] = (d − n·O) − dot(n, p_rel)` with the constant computed in f64. Write it in every enabled pass or disable clipping for already clipped geometry.

Use A’s retained-side limit. Count `00−`, skip `00+` and `000`, cancel opposite incidences. A cube spanning z=0…100 yields **0, 1, 1** loops at 0, 50, 100. A grid key alone splits 0.000499 and 0.000501 mm under nearest rounding. Search adjacent cells, check actual distance and topology, cache shared intersections, split T contacts, union material across joins. Use containment depth for islands. Feed Earcut each outer and its direct holes with vertex offsets. Verify winding, area, boundary coverage and opposite interior pairs. A 100² square minus 40² leaves 8400 mm² and an uncovered center. Open chains get a diagnostic and no fill. Use those same loops in DXF, CPU and GL.

**P0 · Fixed bias draws hidden ink** (N328–336, 376–385, 398). The multiplication by clip `w` correctly produces a constant NDC shift. Its magnitude breaks visibility. Standard GL perspective depth at positive distance t is `(f+n)/(f−n) − 2fn/((f−n)t)`. With near 10 and far 100000 mm, the gap from 10000 to 11000 mm is **0.00018184**. Subtracting 0.0003 makes a line one metre behind win. In orthographic depth spanning 100000 mm the same bias moves ink 15 mm. N383 also moves outlines into the discarded half-space. Keep exact cut positions, suppress duplicate coplanar coverage, depth-test against unbiased opaque depth, and resolve ties only for the owning surface/cap using a bounded depth tolerance and explicit fill-before-ink order. Test the hidden line and a coincident visible rim in both backends.

**P1 · Alignment passes while composition fails** (N122–166, 395, 611, C814). Clamping makes 9999 shrink to 8192 and zero become 64. Carbon’s unchecked addition can overflow. Return a checked plan with canvas and content rectangle. Default to strict rejection. Explicit padding maps 1000×750 to 1024×768 at (12,9) with unchanged framing and white margins. Reject zero, over-limit or over-budget inputs before allocation. The proposed 8192² export consumes **5 GiB** for 2× RGBA32F plus depth alone. Use tile-local storage or fail cleanly. Check decoded PNG dimensions and corner marks through every entry point.

**P0 · A rename is atomic, a session is not** (N480–487, C592–597, 816). A same-length in-place rewrite can retain mtime and inode. Hashing only on stat change misses it. A worker reading A can finish after B, or after a local edit. A copied nonce can hide an external change. Treat metadata as a hint, periodically rehash bounded file contents, retry transient missing/invalid files and validate geometry before swapping. Recheck path content, latest load ticket, local base and dirty state at publication. Keep last-good data on failure. Suppress only a known saved digest. Cancel stale previews, tokens and voice choices. Preserve camera and valid selection within the same document.

Two writers can both read revision 12 and rename different revision 13 files. Serialize cooperating saves under a stable sibling lock and compare the expected disk digest **inside** it. Report conflicts for divergent content. Arbitrary external writers cannot be made transactional by polling. Test same-stat writes, A finishing after B, and a local change during parse. Only the latest validated clean load may publish.

## 3. 择优 · Decisions that beat Astra’s proposal

- **Carbon wins input and feedback.** Replace A419’s generic frontend description with its clock-free arming, typed VCB, frozen voice context, pure dispatcher and one before/after report per commit. Keep the inference timer in the host. Carbon’s sibling-temp, sync, rename and directory sync complete an omission in A97.
- **Neon wins presentation and contributor access.** Replace A421’s upload endpoint with a shared immutable render scene, backend-local resources, screen-space triangle strokes, checked PNG dimensions and a CPU-only golden test path. Keep Neon’s explicit reload conflict UI. A headless contributor must be able to reproduce the first drawing.
- **Astra retains geometric authority.** One kernel owns picking, clipping, topology and visibility intervals. Neon styles the results. Carbon owns input resolution. Both consume the same IDs, evaluated quantities and diagnostics.

## 4. Defer to v0.2+

Ship one vertical slice first. Replay A45’s wall, door and window through UX and headless commands. Assert net host face **13.95 m²**, volume **2.79 m³**, three structural cut regions totaling **660000 mm²** at 1200 mm, one matching plan DXF and one aligned Technical Pen PNG. Run one GL smoke scene separately. Publish only implemented MCP tools.

- **Carbon** — defer speech binaries, legacy protocol negotiation, plugins, prompts, auto-rooms, stairs, curved arches and generic solid subtraction. Keep transcript parsing, clarification and undo.
- **Neon** — defer wgpu, post effects, extra styles, SVG simplification, live sockets, WASM and universal installers. Keep headless rendering, GL fallback, reload conflict tests and license checks. Do not advertise DXF editing for an export-only build.
- **Astra** — defer general multi-height join overlay, full graph bake reconciliation, perspective HLR and DWG conversion. Reject unsupported cases explicitly. Keep stable references, transaction validation and the shared orthographic cut.

## 5. Exact `mrarch-core` interface adjustments before parallel Rust work

**One dependency root.** Move C57’s model and operations into `mrarch-core`. Drop parallel `mrarch-doc`, `mrarch-geom` and `mrarch-domain` schemas. The kernel implements evaluation. The host serializes commits. Render and UX consume immutable values. The CLI and app compose adapters. No GL, egui, file watcher, speech, MCP or graph runtime types in core.

**Freeze these Rust signatures and semantics** (contract sketch, existing A types retained).

```rust
struct Stamp { doc: DocumentId, epoch: u64, rev: Revision }
struct PartKey { owner: EntityId, part: PartId }
struct HitRef { at: Stamp, face: FaceRef, generation: Generation, witness: Point3 }
struct Edit { base: Stamp, request: RequestId, ops: Vec<Op> }
struct RetroToken { at: Stamp, session: SessionId, tip: TxId }
enum Action {
    Apply(Edit),
    Amend { request: RequestId, token: RetroToken, values: Dimensions },
    Undo { base: Stamp, request: RequestId },
    Redo { base: Stamp, request: RequestId },
}
struct SceneDelta {
    from: Stamp, to: Stamp, removed: Vec<PartKey>,
    changed: Vec<Arc<BodyMesh>>, affected: Option<Aabb>,
}
struct Commit {
    at: Stamp, report: DeltaReport, delta: SceneDelta, retro: Option<RetroToken>,
}
trait Executor {
    fn submit(&mut self, session: SessionId, action: Action)
        -> Result<Commit, Diagnostics>;
}
trait Geometry: Send + Sync {
    fn evaluate(&self, doc: &Document, dirty: &ChangeSet, prev: Option<&Snapshot>)
        -> Result<Snapshot, Diagnostics>;
    fn intersect(&self, snap: &Snapshot, plane: Plane, policy: SectionPolicy)
        -> Result<Section, Diagnostics>;
}
```

1. **Identity and units.** Opaque 128-bit IDs as 32 lowercase hex digits. Carbon prefixes are labels. Replace N103’s `u64` selection and C639/649’s face indices with `EntityId` and `HitRef`. Persist graph ownership by stable row key, never item index. Use validated f64 mm, mm², mm³ and radians. Define `Opening.s` as center from authored start, sill above resolved base. Derive the reverse host index. Add `exterior_side: Option<Side>` and `InsertSpec::Void`.
2. **Publication.** Keep original replay recipes and ID allocations at the host tip. Deduplicate by document, epoch and request plus normalized payload before checking revision. Identical retry returns its receipt without re-emitting events. Changed payload conflicts. Advance epoch on reload, revision on content change. Failed edits publish nothing. Invalidate hosts, joins and dependents, including deletions. Report sorted IDs, old ∪ new bounds, typed metric changes and warnings. A missed `from` requires a full snapshot. Treat an unchanged edit as a no-op with equal stamps, an empty delta and no history entry.
3. **Geometry.** Share A102–115’s indexed loops, triangle→face map, generation and optional incident faces. Keep f64 normals and material IDs until upload. A boundary has no fabricated second normal. Return `Section { at, plane, policy, regions, strokes, diagnostics }` with oriented outer/hole loops, source parts, material and validated cap indices. Key asynchronous results by stamp, plane and tolerance policy. A late section for an old slider position must be discarded even at the same revision.
4. **Adapter contracts.** Render alone owns `plan_png(w: u32, h: u32, mode: StrictOrPad) -> Result<ExportPlan, DimError>`. All callers share it. Carbon alone reduces normalized input. Neon submits actions and renders transient overlays. The host owns disk digests and load tickets. Test the shared fixture, stale amendment and missed-delta recovery against these contracts before parallel feature work.
