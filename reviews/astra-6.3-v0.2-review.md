# Mr.Arch v0.2.0 · Round 2 Rust review

**PR #11 · Carbon — Request Changes**  
A normal two-client rebase can overwrite a wall with its own opening. Persistence can report an error after exposing a new revision, and recovery can return contradictory histories.

**PR #12 · Neon — Request Changes**  
The GPU callbacks can clear earlier panes. The event loop can commit the wrong dimension, and the eraser can delete a wall when the user clicks empty space.

## Evidence and limits

I reviewed the local source by ownership area. No Git commands or source edits were used. All file references below are relative to the repository root. The reproductions describe regression cases traced through the code. Only the existing test suite was executed. I did not run live Archicad 27/29, Revit, a GPU window, native speech engines, or Windows/Linux builds. I checked protocol and argument construction defensively, without offensive testing.

```sh
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
export CARGO_TARGET_DIR=/tmp/mrarch-rev-astra
cargo test -p mrarch-ifc -p mrarch-server -p mrarch-ai -p mrarch-render -p mrarch-app --locked
```

Darwin arm64, Cargo 1.101.0. Exit 0. **130 passed, 0 failed, 0 ignored** across AI 57, app 29, IFC 10, render 23 and server 11. Binary and doc-test targets had zero tests. Cargo warned about unused workspace dependencies for IFC and server.

## PR #11 · Carbon

### P0 · C01 — Concurrent creation can leave a self-hosted opening

`crates/mrarch-server/src/store.rs:136-142,488-540,641-650` · `crates/mrarch-core/src/document.rs:379-387,462-474`

**Reproduce.** Use the base in `crates/mrarch-server/src/tests.rs:286-312`. Alice adds column 6. From the same base Bob sends a nested batch adding wall 6 and opening 7 hosted by 6. Bob's wall becomes 7. The opening's host becomes 7, but its own 7 is neither an intervening addition nor rejected because 7 is in `batch_created_ids`. Core validates the host while 7 is still a wall, then replaces that wall. The committed opening points at itself. Even two unrelated additions can collapse to one.

**Fix.** Flatten first, reserve all incoming creation IDs, then allocate a one-to-one remap outside both ID sets. Apply it consistently to definitions, references, mesh IDs, updates, removals and selections. Reject duplicate creations and validate the final host graph before committing. Assert three distinct surviving elements and replay the log after restart.

### P0 · C02 — A failed send and a restart can disagree on the committed revision

`crates/mrarch-server/src/store.rs:184-208,219-247,313-318,332-369,685-714`

**Reproduce.** At revision R, inject an I/O failure during snapshot replacement after the R+1 log append. A failed send has already changed memory and may have replaced reservations. Reopen with snapshot R and the complete R+1 log line. Join returns R while receive can yield R+1, and the next send can reuse R+1. A partial last line also aborts loading the store. Reserve/release change live locks before persistence succeeds.

**Fix.** Stage the state and use one durable commit point for the document, locks and log position. An atomically replaced generation pointer or a replayable journal with lock deltas works. Publish memory only after commit. Validate revision continuity on load, recover an incomplete tail explicitly, and reject inconsistent interior history. Test failures between each write and sync.

### P0 · C03 — File replacement can remove the last good copy

`crates/mrarch-server/src/store.rs:37-53` · `crates/mrarch-ifc/src/export.rs:1522-1535`

**Reproduce.** Inject a failed first rename with the old target present, then a second failure. Both paths unlink the destination between attempts. A crash in the gap has the same effect. Two simultaneous IFC exports to the same path also share a PID-only temporary filename. After one renames it, the other's failed rename can delete the first result.

**Fix.** Use a unique, exclusively created sibling temporary file per call. Sync and replace with one platform-supported atomic operation. If replacement fails, preserve the destination and clean up only the caller's temporary file. Test two writers and retained sentinel bytes on failure.

### P0 · C04 — Distinct in-memory projects can overwrite one directory

`crates/mrarch-server/src/store.rs:58-74,790-833`

**Reproduce.** On a case-insensitive macOS or Windows volume, publish `Atrium`, make a change, then publish `atrium`. The map accepts the second spelling, while the filesystem resolves both to one directory. Publishing replaces the snapshot and empties the first log. Two project mutexes then protect the same files.

**Fix.** Use a canonical project key consistently on publish, lookup and reload. Claim a new directory with exclusive creation before writing anything. Reject collisions with existing directories and nonportable device names. Cover explicit and generated IDs.

### P0 · C05 — Rehosting can split an indivisible reservation group

`crates/mrarch-server/src/store.rs:89-129,343-358,488-508,543-573,653-673` · `crates/mrarch-server/src/server.rs:186-209`

**Reproduce.** In a two-user store test, reserve wall A and its opening for Alice and wall B for Bob. Have Alice update the opening's host to B with release disabled. Update checks only the opening ID. The result can leave B owned by Bob and its opening owned by Alice. Explicit release of B then encounters a foreign owner. The add path already checks the new host.

**Fix.** Compute affected groups from both the old and proposed documents. Require ownership of each existing host and affected opening before mutation, then rebuild affected reservations together. Assert 403 with the conflicting owner, unchanged revision and unchanged locks. Keep reserve contention at 409.

### P0 · C06 — Concurrent storeys can overwrite elevations or move elements between floors

`crates/mrarch-server/src/store.rs:413-417,449-485,543-551` · `crates/mrarch-core/src/document.rs:420-423`

**Reproduce.** Two clients add story 2 named “Level 2” at 3300 and 4200 mm. Name equality skips remapping, so the later insert overwrites the first elevation. With different names the second story gets a new ID, but a subsequent update to a newly added column retains its original story 2 and moves back onto the first client's floor.

**Fix.** Compare complete definitions for intentional deduplication. Otherwise remap or conflict. Reserve incoming story IDs before allocation and apply one story rewrite function to both add and update payloads.

### P1 · C07 — Bake ownership does not travel through send or replay

`crates/mrarch-server/src/protocol.rs:134-141,159-178` · `crates/mrarch-server/src/store.rs:641-657,675-700` · `crates/mrarch-app/src/graph_drawer.rs:240-250,319-346` · `crates/mrarch-core/src/document.rs:398-418,804-809`

**Reproduce.** Bake on a joined copy and send the new elements, including a colliding ID. Join from another client and bake the same slots. The graph writes manifest entries outside its element batch, and the protocol carries neither these changes nor the ID map. The second bake sees unclaimed elements and can duplicate them. Deleting an already published baked element also leaves a stale claim. Sorted delta IDs cannot reconstruct the mapping.

**Fix.** Add transactional manifest upserts/removals to the request and log. Remap slot targets, prune deleted claims including cascades, and return the mapping. Test rebake after rejoin and restart.

### P1 · C08 — Waiting and shutting down from different threads can hang

`crates/mrarch-server/src/server.rs:47-76,105-130`

**Reproduce.** Share the server, let one thread enter `wait()` and take the handle, then call `shutdown()` on an idle listener. The wake connection is inside the branch that takes the handle. Shutdown returns without waking the blocking accept, and the waiter remains blocked. A failed wake connection is also ignored before joining.

**Fix.** Signal and wake independently of join ownership. Give accept a bounded fallback, and let all callers observe completion. Test both call orders with no extra client traffic and IPv4/IPv6 wildcard binds.

### P1 · C09 — HTTP metadata limits are checked too late

`crates/mrarch-server/src/http.rs:9-10,89-123,137-174,201-224` · `crates/mrarch-server/src/server.rs:54-65`

**Reproduce.** In a local reader unit test, track bytes consumed against the remaining header budget at the boundary. The complete line is collected before the budget is checked. Chunk metadata and trailers have no corresponding cumulative check. The 64 MiB payload checks precede body allocation, but do not bound these strings. Worker read/write timeouts are per operation and setup failures are ignored.

**Fix.** Enforce the remaining byte budget during line reads, including chunk extensions and trailers. Reject incomplete framing, check timeout setup, cap concurrent work and use an overall request deadline. Verify bounded allocation with an instrumented reader.

### P1 · C10 — Duplicate STEP IDs silently redirect references

`crates/mrarch-ifc/src/step.rs:716-725,770-799,833-852`

**Reproduce.** In an otherwise valid fixture, define the same point ID twice at different coordinates. Both simple and complex instance paths replace the earlier entry. The final dangling-reference walk passes because the key exists. Removing the file terminator after the final `ENDSEC` also succeeds.

**Fix.** Reject occupied IDs in both branches, require the complete final marker with its semicolon, and check for trailing non-comment content. Retain the existing recursive dangling-reference check.

### P1 · C11 — Slab openings represented by relationships disappear

`crates/mrarch-ifc/src/import.rs:231-237,676-691,1409-1438,2023-2027`

**Reproduce.** Import a 6 × 4 m rectangular slab with a 1 × 1 m through-opening linked by `IfcRelVoidsElement`. Only inner profile loops become slab holes. The relationship pass looks up hosts solely in the wall map. GFA becomes 24 instead of 23 m². The equivalent inner-loop fixture passes.

**Fix.** Index slab hosts, transform through-void footprints into the slab plane and merge with existing holes without duplication. Report unsupported partial recesses explicitly. See [buildingSMART’s void relationship](https://standards.buildingsmart.org/IFC/RELEASE/IFC4/ADD2_TC1/HTML/schema/ifcproductextension/lexical/ifcrelvoidselement.htm).

### P1 · C12 — Mapped geometry loses scaling and reflection

`crates/mrarch-ifc/src/import.rs:39-52,494-516,751-761,795-801,1490-1495,1524-1528` · `crates/mrarch-ifc/src/tests.rs:856-880`

**Reproduce.** Change only the mapped column's operator scale in fixture entity 30 from 1 to 2. Expected diameter and height are 609.6 and 6096 mm. Composition normalizes every axis and the column uses the original radius and depth, yielding 304.8 and 3048 mm. With explicit +X, −Y and +Z axes, recomputing Y as Z cross X also loses the reflection.

**Fix.** Compose affine bases without normalization. Normalize only directions that require it. Derive dimensions from transformed geometry, preserve handedness and correct winding for a negative determinant.

### P1 · C13 — The filling can shrink the wall cut and reverse handedness

`crates/mrarch-ifc/src/import.rs:2036-2064,2074-2086,2103-2125` · `crates/mrarch-ifc/src/export.rs:1304-1318,1358-1367,1396-1409`

**Reproduce.** Supply a 1000 × 2150 mm void filled by a 900 × 2100 mm door. Import prefers the fill dimensions but uses the void center and sill. Re-export shrinks the void to the leaf size. Rotate the fill placement 180° relative to the host. The importer reads the operation enum alone, so the host-relative swing cannot distinguish the two placements.

**Fix.** Use measured void bounds for the rough opening. Preserve fill dimensions separately where possible. Resolve the fill frame relative to the host when translating swing, or warn if the single boolean cannot represent it. Test a rotated wall above a nonzero storey with left/right justification.

### P1 · C14 — Mesh export and import can silently change topology

`crates/mrarch-ifc/src/export.rs:231-263,265-301,313-323` · `crates/mrarch-ifc/src/import.rs:835-843,866-882,893-928,1998-2007` · `crates/mrarch-ifc/src/step.rs:89-94`

**Reproduce.** Export an outer triangle at (0,0), (0.0004,0), (0,1) mm. Welding yields indices (1,1,2). The polygon path checks only the original length. The triangle path allows three collinear points. Reverse one box face and the exporter still claims closure. On import, a four-point list with face (1,2,99,4) silently becomes triangle (1,2,4), and invalid `PnIndex` entries are filtered, shifting subsequent indices.

**Fix.** Require integer, in-range one-based references without compacting tables. Validate complete loops after welding, planarity, area, opposite hole winding and consistent shell edge orientation. Reject damaged faces with diagnostics, and only assert closure after checking the emitted topology. See [IFC4 polygonal face set rules](https://standards.buildingsmart.org/IFC/RELEASE/IFC4/ADD2_TC1/HTML/schema/ifcgeometricmodelresource/lexical/ifcpolygonalfaceset.htm).

### P1 · C15 — Supplying a NURBS mesh changes the exported elevation

`crates/mrarch-ifc/src/export.rs:1222-1234` · `crates/mrarch-ifc/src/nurbs_tess.rs:147-157,175-201` · `crates/mrarch-kernel/src/nurbs.rs:600-602,632-648,654-675`

**Reproduce.** Export a planar +Z patch at 3300 mm with thickness 120 mm, first with a kernel mesh and then with an empty mesh slice. The kernel spans 3300–3420 mm. The fallback spans 3240–3360 mm. It also stitches all four borders even when two describe the same periodic seam.

**Fix.** Match the kernel's soffit and positive-normal convention and skip joined seams. Compare bounds and edge incidence across both paths after re-import as DirectSolid.

### P1 · C16 — A default circle can disappear from Studio

`crates/mrarch-ai/src/rhino_cmd.rs:2782-2792` · `crates/mrarch-ai/src/nurbs_geom.rs:142-165` · `crates/mrarch-kernel/src/nurbs.rs:565-569,632-639` · `crates/mrarch-kernel/src/lib.rs:417-424,441-450`

**Reproduce.** Execute `CIRCLE 0,0 1000` and tessellate through Studio's actual backend. Every control row ends at the center. At v=1 the U derivative is zero, so the normal fails normalization. The kernel fallback drops the failed element while the command reports success.

**Fix.** Handle a collapsed disk pole with a shared center, limiting normal and triangle fan, or emit a regular disk representation. Keep the exact boundary for loft. Test the actual tessellator and a nonempty visible mesh.

### P1 · C17 — Loft uses stale profile geometry

`crates/mrarch-ai/src/rhino_cmd.rs:477-495,1176-1182,1483,2305-2315,2807-2809,3040-3044,3070-3076`

**Reproduce.** In one executor run `CIRCLE 0,0,0 1000`, `CIRCLE 0,0,3000 1000`, `M 2 500,0,0`, then `LOFT 1 2`. The top rim still centers on X=0. Move changes the document while loft reads its saved curve first. Implicit loft can also retain a deleted profile in creation order.

**Fix.** Resolve each live element first. Invalidate or version any extra profile cache on edits, deletes, undo and document replacement. Compare the end sections with the current elements.

### P1 · C18 — Rational loft misses intermediate sections

`crates/mrarch-ai/src/nurbs_geom.rs:539-569` · `crates/mrarch-ai/src/rhino_cmd.rs:3092-3108`

**Reproduce.** Loft three coaxial circles of radii 1000, 2000, 1000 mm at Z=0, 1000, 2000 mm. Non-unit weights bypass interpolation. At u=0 and v=0.5 the quadratic blend is 0.25, 0.5, 0.25, giving a radius of 1500 mm. The surface never reaches the requested 2000 mm.

**Fix.** Interpolate homogeneous profile coordinates along V, validate resulting weights, and test every input station including unequal radii. Report failed solves instead of using raw samples as control points.

### P1 · C19 — Unpunctuated voice dimensions attach to the wrong number

`crates/mrarch-ai/src/voice.rs:943-972,1013-1025,1077-1091,2930-2965,2997-3002` · `crates/mrarch-ai/src/nurbs_geom.rs:627-637`

**Reproduce.** Compare “生成跨度12米深8米矢高2米的双曲拱顶” with the same request separated by enumeration commas, or try “create a vault span 12m depth 8m rise 2m”. The next prefix is consumed as a suffix. The 12 m becomes depth, 8 m becomes rise, and span is missing or borrowed from the scene. Separately, a “barrel vault” with 2 m rise raises the mid-side by 306 mm because ratio 1 still produces a 0.153 side factor.

**Fix.** Resolve prefix and suffix patterns across the utterance before falling back to the scene. Clarify conflicting roles. Generate a barrel as a constant profile along depth, and test end and middle sections.

### P1 · C20 — Explicit zero extrusion and sweep options change meaning

`crates/mrarch-ai/src/rhino_cmd.rs:2858-2885,2913-2922,2964-2968` · `crates/mrarch-ai/src/nurbs_geom.rs:234-242`

**Reproduce.** `ARC 0,0 1000 start=30 sweep=90` treats 90° as an end angle and constructs 60°. `INTERPCRV 0,0 1000,0 2000,500 extrude=0` builds a 300 mm ribbon. ARC has the same explicit-zero substitution.

**Fix.** Parse sweep as a signed delta separate from end. Distinguish absent extrusion from explicit zero, supporting a curve-only result or rejecting it clearly.

### Additional coverage for Carbon

- STEP export assigns sequential references and the parser walks nested lists and typed values for missing targets. The GUID compressor emits 2 + 21 × 6 bits using the IFC alphabet, limiting the first character to 0–3. Determinism applies to identical input and traversal order. See `crates/mrarch-ifc/src/export.rs:47-61`, `crates/mrarch-ifc/src/step.rs:174-194` and `crates/mrarch-core/src/bim.rs:11-39`.
- Host → opening → fill placement inheritance, local +X span, lateral justification and sill offsets are consistent for the exporter's own geometry. See `crates/mrarch-ifc/src/export.rs:579-601,1296-1305,1344-1360,1414-1419`. Vendor-style fixtures are synthetic. A vendor round trip remains unverified.
- CJK, doubled apostrophes and backslashes are covered. The encoder emits UTF-16 units and the decoder checks paired surrogates. Add a supplementary-plane example such as `𠀀` → `D840DC00` and a rejected lone high surrogate. See `crates/mrarch-ifc/src/step.rs:202-237,322-362` and `crates/mrarch-ifc/src/tests.rs:285-303`.
- Project length units take precedence. Direct SI millimetres/metres and standard foot/inch conversions give 1, 1000, 304.8 and 25.4 mm. The test fixture covers feet. Add a direct inch conversion fixture. See `crates/mrarch-ifc/src/import.rs:1029-1109` and `crates/mrarch-ifc/src/tests.rs:847-904`.
- The normal lock order is project-map read lock followed by one project mutex. No inverse order appeared in the inspected paths. Slugs exclude path separators and dots. Logs use LF and trim CRLF. Client connect/read/write default to 10 seconds and server worker I/O to 15 seconds. See `crates/mrarch-server/src/store.rs:58-75,198-208,238-246,845-909`, `crates/mrarch-server/src/client.rs:55-87` and `crates/mrarch-server/src/server.rs:47-62`.
- Speech argument tests passed. Control characters and line separators are removed or normalized. Windows doubles ASCII and four typographic single-quote characters. Both POSIX vectors place `--` before the text operand. See `crates/mrarch-ai/src/voice.rs:236-270,280-321,3765-3812`. This establishes argument construction only.

## PR #12 · Neon

### P0 · N01 — Each live GL pane can clear all earlier panes

`crates/mrarch-app/src/studio.rs:3754-3779,3908-3928,3942-3952` · `crates/mrarch-app/src/viewport_gl.rs:589-606,895-942`

**Reproduce.** Toggle Cmd/Ctrl+4 on a populated scene. Inspect the four callback rectangles and scissor boxes. All callbacks use the central panel painter. egui 0.31.1 supplies the callback viewport and inherited painter clip separately. The scissor uses the latter unchanged. For a 1000 × 800 panel, a 499 × 399 pane can clear the entire panel, including prior geometry, borders and titles. Restoring GL state cannot restore cleared pixels. The last Right pane can be the only surviving view. The CPU composite test never exercises this path.

**Fix.** Register each callback with `ui.painter().with_clip_rect(rect)` and intersect viewport and clip in framebuffer pixels before clearing. Skip empty intersections. Keep the full viewport for projection. Check four differently colored panes, active borders, partial clipping and a fractional display scale with a framebuffer readback. See [Khronos on scissored clears](https://wikis.khronos.org/opengl/Scissor_Test_And_Framebuffer_Clearing).

### P1 · N02 — Same-frame input can change a wall from metres to millimetres

`crates/mrarch-app/src/studio.rs:1982-1988,2015-2031,3188-3196,3320-3327,3389-3427` · `crates/mrarch-core/src/units.rs:88-110`

**Reproduce.** With Wall active and “2” buffered, supply Key M, Text “m”, then Enter in one frame. The key pass submits “2” as 2 mm, and the consumed flag drops the suffix. With an empty buffer, Text “2” and Key M together can activate Move instead. Text “/” followed by E in one frame can still execute Eraser against the selection before the command bar gets focus.

**Fix.** Route events in chronological order, suppress only text paired with a handled shortcut, and update the focus destination immediately. Test complete event streams for `2m`, `20cm`, `10ft`, quotes, digits 1–4, Enter, Backspace and command activation with a selection.

### P1 · N03 — Native CJK commits bypass the VCB

`crates/mrarch-app/src/studio.rs:2641-2676,3393-3427,4007-4008` · `crates/mrarch-app/src/tests.rs:532-544`

**Reproduce.** Buffer “3” and commit “米” through an IME, then press Enter. The event loop accepts only `Event::Text`. egui-winit delivers committed composition as `Event::Ime(ImeEvent::Commit(...))`. The painted HUD has no text editor to receive it. Calling the character helper in isolation misses this path.

**Fix.** Provide an IME-enabled VCB input target during entry, process committed text once, and suppress modeling keys during composition. Test 米, 毫米, 厘米 and 公尺 end to end.

### P1 · N04 — Eraser can remove a wall and its openings from an empty click

`crates/mrarch-app/src/studio.rs:2461-2491,3033-3056,3844-3852` · `crates/mrarch-core/src/document.rs:398-418`

**Reproduce.** Prepare a diagonal 200 mm wall from (0,0) to (6000,6000) with a window. In Top view with no selection, activate E and click (500,5500) in its otherwise empty bounding box. The expanded XY box qualifies, even though the wall is over 3 m away. The nearest box center wins, and removal cascades through the window. Section-hidden and vertically stacked meshes remain candidates.

**Fix.** Pick the nearest visible ray/triangle or ID-buffer hit in the active pane, respecting section and depth. Empty space must be a no-op. Preserve the existing selected-host cascade filter and undo transaction.

### P1 · N05 — Perspective starts orthographic and file loading leaves three stale cameras

`crates/mrarch-app/src/studio.rs:249-255,1661-1668,1690-1693,2383-2395,2790-2806` · `crates/mrarch-app/src/main.rs:95-108` · `crates/mrarch-render/src/camera.rs:84-100`

**Reproduce.** Toggle four views on a fresh app. Single starts with orthographic IsometricNE but identifies itself as Perspective. The toggle overwrites the real perspective preset. Start with a file whose model is far from the origin. Only the single camera was fitted after loading, so Top, Front and Right still frame the initial empty document.

**Fix.** Initialize the single camera from the active preset or track it separately. Fit all four cameras on initial document replacement using actual pane aspect ratios. Preserve user camera changes on subsequent maximize/restore.

### P1 · N06 — Front and Right clicks never reach the tools

`crates/mrarch-app/src/studio.rs:2824-2879,3835-3853` · `crates/mrarch-app/src/viewport_gl.rs:338-390` · `crates/mrarch-render/src/camera.rs:93-96`

**Reproduce.** In either default elevation pane, click a visible element. Orthographic rays are horizontal, so the Z-plane test always returns None. The cursor stays stale and primary-click dispatch is skipped. The GL grid is also built in XY for every pane. Compare the CPU composite's XZ and YZ grids in `crates/mrarch-render/src/sheet.rs:151-167`.

**Fix.** Use XZ and YZ construction planes for elevation readout and grids. Pick visible geometry directly, independent of ground intersection. Gate planar-only drawing tools with an explicit explanation where needed.

### P1 · N07 — Close hidden isocurves can appear in PNG and SVG

`crates/mrarch-render/src/raster.rs:1322-1333,1430-1437` · `crates/mrarch-render/src/svg.rs:310-321,557-571` · `crates/mrarch-render/src/camera.rs:310-320,442-445` · `crates/mrarch-render/src/tests.rs:1150-1184`

**Reproduce.** In the existing fixed-camera occlusion test, place a parallel isocurve 0.25 mm behind the opaque front face instead of 2000 mm. Orthographic depth separation is 0.25 / 39900 ≈ 0.00000627, below the fixed 0.000012 tolerance even at zero slope. Both paths count it as visible. With greater depth ranges the tolerated physical gap grows.

**Fix.** Base tolerance on projected precision and the actual sample offset. Restrict coplanar accommodation to the owning surface when possible. Test near-coincident and clearly hidden edges against flat and sloping surfaces.

### P1 · N08 — Small aligned sheets lose the title block

`crates/mrarch-render/src/sheet.rs:269-289,309-324,944-1001,1052-1085,1126-1152` · `crates/mrarch-core/src/units.rs:161-187`

**Reproduce.** Request 64 × 64. The aligned canvas is valid but inner X=13 and minimum drawing width=64 place the title block at X=87. At 512 × 256 the footer is positioned from the bottom while the upper sections advance fixed offsets past it. Pixel clipping hides layout loss.

**Fix.** Define a tested minimum usable sheet size or a compact layout. Reserve the footer before laying out each block and constrain badges and annotations to their own viewport. Assert non-overlapping rectangles in addition to decoding PNG dimensions.

### P1 · N09 — The title block can state the wrong scale and project

`crates/mrarch-render/src/sheet.rs:67-76,337-345,543-552,964-998,1052-1058,1171-1183`

**Reproduce.** Render two geometrically similar plans with spans 10 m and 100 m on identical A3 canvases. Both auto-fit and both claim 1:100, although the measured world distance per pixel differs tenfold. A project named “茶室” or a Chinese sheet title is replaced by the same generic project name.

**Fix.** Derive the printed scale from paper size and the actual plan transform, or label fitted views as diagrammatic and retain the measured bar. Render the supplied Unicode labels or surface an explicit fallback warning. Do not substitute another project identity.

### Additional coverage for Neon

- The dispatcher reserves bare digits for the VCB, guards unit letters when the buffer is populated, and treats Alt+1–4, Cmd/Ctrl+K and Cmd/Ctrl+4 as global. Slash and colon respect text focus at the key level. The focused-field, single-key, selection cascade, undo and maximize helper tests passed. See `crates/mrarch-app/src/studio.rs:3110-3144,3179-3196,3280-3283,3337-3342` and `crates/mrarch-app/src/tests.rs:893-1135`.
- GL uses GLSL 150, binds attributes and fragment output before linking, and saves/restores viewport, scissor, depth, blending, masks, clipping, clear color and polygon offset. Isocurves use zero line bias with offset fills. Density is supplied by the kernel at approximately eight subdivisions per direction. See `crates/mrarch-app/src/viewport_gl.rs:20-51,133-152,402-411,641-664,791-796,857-942` and `crates/mrarch-kernel/src/nurbs.rs:673-689`.
- Both composite entry points call `snap_to_64`. Tests decoded **1024 × 768** and **1536 × 1088**, checked quadrant content and exercised custom padding. See `crates/mrarch-render/src/sheet.rs:94-103,244-262` and `crates/mrarch-render/src/tests.rs:1219-1280,1312-1419`. These are CPU raster tests. A native four-pane framebuffer check remains necessary.
