# Mr.Arch · RFC 01 — From a wall constraint to a plotted section

**Projects · 2026.10 | Round 1 · Astra 6.3 | Proposed | MIT OR Apache-2.0**

**Author** Mr.Arch Contributors

```text
 Carbon                 Graph
 gesture / MCP          pure recipes
       └───────┬───────────┘
         checked edit
               ↓
       Document @ revision
      datums · hosts · joins
               ↓
       planar face loops ──────→ CAD cut
          ↓          ↓              ↓
     triangles   adjacency ───→ visibility
          └─────┬────┘              ↓
           pick / Neon          DXF → DWG
```

**Decision.** Persist design intent and stable references. Derive one immutable, validated geometric snapshot per edit. Its oriented polygons define the solid boundary. Picking, display and drafting can disagree about detail level, never about which wall owns a face. A graph evaluation produces a proposed edit. Only a successful transaction changes the model.

**First release.** Straight vertical walls, rectangular through-openings, planar slabs and roofs, prismatic columns, spaces, free planar extrusions, orthographic plans and sections. No promise of arbitrary mesh CSG, associative AutoCAD dimensions, native DWG writing or lossless round-trip editing. “Exact” below means analytic intersections of the specified primitives with robust sign tests and an explicit tolerance policy. Coordinates and constructed intersections remain finite-precision.

## 1. One acceptance specimen

```text
Elevation · mm                 z
┌──────────────────────────┐ 3000
│   ┌────┐    ┌────────┐   │ 2100
│   │ D1 │    │   W1   │   │
│···│····│····│········│···│ 1200 cut
│   │    │    └────────┘   │  900
└───┘    └─────────────────┘    0
0  600  1500 2400    4200  6000  s

Plan · only structural material
━━━━      ━━━━━          ━━━━━━━━━━
   D1            W1
━━━━      ━━━━━          ━━━━━━━━━━
```

Wall axis (0,0) → (6000,0), thickness 200, base level 0, top level 3000. D1 has a zero sill. W1 has a 900 sill. Both heads are at 2100. Each broad face has one notch and one hole. Net area per face is **13,950,000 mm²**, host volume **2,790,000,000 mm³**. The cut at 1200 has three structural rectangles, total **660,000 mm²**. At 600 it has two, total **1,020,000 mm²**. Glass and leaf never contribute to these totals. An edit to W1 width must preserve D1's reference through graph evaluation, face picking and plan annotation.

## 2. Contracts and numerical discipline

| Crate | Owns | Depends on |
|---|---|---|
| `mrarch-core` | document schema, IDs, units, commands, diffs, constraints | no studio crate |
| `mrarch-kernel` | evaluation, surfaces, topology, spatial indices, queries | core |
| `mrarch-graph` | typed DAG, recipes, provenance, bake diff | core, kernel for pure queries |
| `mrarch-dwg` | view → drawing primitives → DXF, optional converter | core, kernel |
| Studio host | transactions, jobs, undo, Carbon adapters, Neon uploads | all above |

No GPU, UI, process or graph object in a document. Store ordered ID maps and explicit relations. A wall has a type/material, axis, thickness, base and top bindings, joins and opening references. A space has a level, outer ring, voids, number and name. Quantities carry their unit and distinguish gross, net and insert. IDs are 128-bit opaque values serialized as lowercase hex. Never derive identity from array position in a mesh.

```rust
// mrarch-core · selected signatures, constructors validate invariants
struct Mm(f64);
struct Point3([f64; 3]);
enum Datum { Absolute(Mm), Level { id: LevelId, offset: Mm } }
enum Top { FixedHeight(Mm), Bound(Datum) }
struct Wall {
    axis: [Point2; 2], thickness: Mm, base: Datum, top: Top,
    kind: TypeId, openings: Vec<OpeningId>,
}
struct Opening {
    host: WallId, s: Mm, width: Mm, sill: Mm, height: Mm,
    insert: InsertSpec,
}
struct FaceRef { entity: EntityId, part: PartId, role: FaceRole }
struct Edit { base: Revision, request: RequestId, ops: Vec<Op> }

trait Geometry: Send + Sync {
    fn evaluate(&self, doc: &Document, changed: &ChangeSet,
                prev: Option<&Snapshot>) -> Result<Snapshot, Diagnostics>;
    fn intersect(&self, snap: &Snapshot, plane: Plane,
                 policy: SectionPolicy) -> Result<Section, Diagnostics>;
}
```

Right-handed **X × Y = +Z**. All model, graph length, ray, section, property and CAD coordinates use **f64 mm**. Angles are radians internally. Reject NaN, infinities, invalid unit combinations and world components outside ±10⁹ mm. Keep a separate survey transform for distant origins. Subtract a nearby origin before dot, cross, shoelace or volume sums. Use compensated sums. Never round design coordinates to a snap grid on save.

| Quantity | v1 policy |
|---|---|
| Linear equality, plane band ε | max(10⁻⁵ mm, 64 × f64::EPSILON × max(1 mm, max absolute input component)) per job |
| Stitch distance w | 4ε, Euclidean, within a compatible geometric context |
| Minimum authored feature g | 0.1 mm including remaining webs. Generated sub-w features require a diagnostic |
| Parallel directions | unit cross magnitude ≤ 10⁻¹⁰, then check positional drift over the participating span |
| Planarity | max absolute residual ≤ ε. Reject a ring if absolute area ≤ ε × perimeter |
| Display crease | 30° default. Independent of geometric coplanarity and snap radius |

Fix ε for a transaction or entire drawing, include policy/version and actual ε in derived keys. For incremental model rebuilds use a fixed project bound (default 10⁹ mm) in the formula so unrelated moves do not change ε. Use adaptive expansion signs for uncertain orient2d/orient3d and determinant comparisons. Compare squared distances with squared bounds. A tolerance test decides geometric equivalence, never the ordering in a sort. Canonicalize negative zero, sort finite coordinates with total order and break ties by stable ID.

**Commit protocol.** Against immutable revision R, normalize units, expand operations into a candidate document, validate references and constraints, evaluate the affected connected joins and dependents, then compare-and-swap (document, snapshot, undo diff) at R. A stale base returns `Conflict`. A failed join, triangulation or graph bake publishes nothing. For moves and deletions query both old and new spatial neighborhoods and dependency indices. Preview uses the same evaluator with a disposable revision. Readers pin one snapshot until done.

## 3. Boundary first, triangles second

```rust
struct BodyMesh {
    owner: EntityId, part: PartId, generation: Generation,
    vertices: Arc<[Point3]>, faces: Arc<[FacePolygon]>,
    tris: Arc<[[u32; 3]]>, tri_face: Arc<[FaceId]>,
    edges: Arc<[FeatureEdge]>, bounds: Aabb,
}
struct FacePolygon {
    id: FaceId, reference: FaceRef, category: Category,
    normal: Unit3, outer: Vec<VertexId>, holes: Vec<Vec<VertexId>>,
}
struct FeatureEdge {
    ends: [VertexId; 2], incident: [Option<FaceId>; 2], class: EdgeClass,
}
enum EdgeClass { Boundary, SharpCrease, GridLine, Smooth, Internal }
```

1. Intern vertices by construction key (joint, side, event, height) within a part. Split coincident partially shared edges at every common breakpoint **before** adjacency. A loop implicitly closes, contains ≥3 distinct vertices and has no self-crossings. Holes lie strictly inside, mutually disjoint. Compute a translated Newell normal, align to expected exterior. Let u be the normalized projection of the least parallel world axis onto the plane, v = n × u. Viewed from +n, outer is CCW, holes CW. Reverse as needed. Reject nonplanar faces.
2. Pack (u,v) relative to a face vertex, outer then holes. Pass cumulative **vertex** offsets (e.g. [4,8], not [8,16]) to [earcutr](https://docs.rs/crate/earcutr/0.5.0), dimension 2. Remap indices to the shared f64 pool, reverse negative triangles, assign one `tri_face` entry per triangle. If collinear boundary vertices were omitted, split the incident triangle edge into a fan to its opposite vertex. Reject invalid indices, collapsed triangles, crossings, missing constraints or inconsistent winding. Require area error ≤ max(ε × perimeter, 10⁻¹² × face area). Check internal triangle edges pair oppositely and unpaired edges exactly cover loops. An area match alone cannot certify coverage.
3. Build half-edges from **loops** keyed by unordered vertex pair. One use → Boundary (sheet only), two opposite uses → neighbors, otherwise reject. Mark coincident joined interfaces Internal, then flag creases using n₁·n₂ ≤ cos(30°), authored coplanar subdivisions GridLine, rest Smooth. Triangulation diagonals have no feature record. Keep all adjacency for silhouettes. For a closed shell require each vertex link a single cycle, no nonincident intersections and positive signed outer volume Σ a·(b×c)/6. Orient void shells inward. Validate each part separately.
4. Replace all arrays, BVH and mapping together. A triangle index is valid only in its generation. `FaceRole` names semantic surfaces such as `Side(Left)`, `Jamb(opening,Start)`, `Sill(opening)` and `Top`. Multiple fragments can share a role. Resolve a stored role plus local witness point to a unique fragment or return `StaleFace`. Never bind to the closest unrelated triangle.

A side drag by δ along the outward normal holds the opposite plane fixed, changes thickness by δ and shifts the axis by δn/2. Re-intersect constrained neighbor axes, then re-solve both ends. An unsatisfied locked junction blocks the drag. A top drag edits height or the top offset as authorized. A jamb drag edits one opening bound. On a free planar sheet extrude outer and reversed hole walls with opposite caps, flip winding for negative travel. Reject self-intersecting sweeps and unsupported solid-face offsets. Never stretch uploaded vertices to commit a BIM edit.

## 4. Walls as intersections of strips

Parameterize a wall by P(s,q,z) = A + s d + q l + z Z, A at world z=0, d = unit(B−A), l = Z × d, |q| ≤ h = thickness/2. Openings are measured from the authored start, independent of end trims. Joins are explicit endpoint or endpoint-to-host constraints. A proximity candidate is only a suggestion until accepted. Use one shared node J. At an end use the direction **away from J** and translate local side signs back to authored coordinates.

### 4.1 Two rays

Order outgoing unit rays a,b so c = cross₂(a,b) > 0 for the smaller included angle θ. Let R rotate +90°. Intersect the two inside offsets using

```text
p = hA R(a)                 q = −hB R(b)
t = cross₂(q−p,b) / c       u = cross₂(q−p,a) / c
I = p + t a = q + u b       O = −I     (relative to J)

          b ↑
            │  I ●──────── inside A
            │   ╱
            J ╱──────────→ a
          ╱
       O ●──────────────── outside A
```

Compute I once, check both residuals ≤ ε. Cut each infinite strip by the line O–I, keeping the half-plane containing its outgoing ray. This partitions the joint without double volume. Equal h gives |I| = h/sin(θ/2). For a=X, b=Y and hA=100, hB=150, I=(150,100), O=(−150,−100). The seam is shared even for unequal thickness.

**Miter limit.** M = 4 max(hA,hB). For an acute corner with |O| > M, clip **both** cells by dot(x, O/|O|) ≤ M, x relative to J. Intersect actual offset edges with that plane to create a bevel. Keep the true inner intersection. Independently shortening both offsets opens a crack. At 10° with h=100 the unbounded tip is 1147.371 mm away, the bevel plane is 400 mm away. Verify each outgoing centerline survives, inside returns fit before the opposite join and each strip retains a full-width interval ≥ g. If inner returns collide, reject `JoinTooShort` with the required setback. For a near-straight unequal-width joint whose miter exceeds M, terminate both at a shared transverse plane normal to unit(a−b), retaining the two exposed shoulders. Use the same fallback for an over-limit nonacute joint. Never divide by a near-zero c.

**Collinear.** For antiparallel rays within the angular and positional limits use the common transverse cut at J. Pair the overlapping cap interval, preserve the excess as a step. Parallel rays going the same way with overlapping spans are `DuplicateRun`. Ambiguous nearly parallel runs outside positional tolerance require an explicit junction.

### 4.2 T and vertical extent

Project the branch node onto the interior of the host axis. For host left normal n and outgoing branch b, σ = sign(n·b). Keep the host continuous. Clip the branch by σ n·(x−J) ≥ hHost. At either branch side r = ±hBranch the starting station is

```text
t(r) = (σ hHost − r n·R(b)) / (n·b).
```

Both contacts must fall on usable host face, away from other junctions and openings by g. Reject grazing incidence with no finite in-span contact. For a perpendicular 200-wide host, branch starts 100 mm from the axis. Split the host side at both contacts. Share a paired interface only over the common z interval.

Partition height at incident bases and tops. Solve active walls per open band, use square ends for lone runs. At band boundaries cap only differences in footprint, using planar overlay. Each wall remains a closed quantity solid, with coincident contact patches paired by joint ID. Exclude paired patches from exterior rendering, picking and projection. Union cut material across them before drafting. Reject intersecting unjoined solids in a requested structural union, ambiguous four-way joins and conflicting host claims with entity IDs. Do not depend on insertion order.

### 4.3 Many openings, one subtraction

1. Resolve base B and top T. Convert each opening to [s₀,s₁] × [z₀,z₁] in (station, world elevation), with z₀=B+sill. Width and height ≥ g. Require full thickness through the entire rectangle, g from trimmed ends and joint patches, head ≤ T−g. Snap |sill| ≤ ε to zero, otherwise require sill ≥ g. Floor-touching openings make notches. Full-height gaps require splitting the host in v1.
2. Sort by (s₀,s₁,z₀,id). Sweep starts, expiring previous intervals with end + g ≤ s₀. Query a balanced interval tree for active z intervals with gap < g. Report the first offending pair and overlap rectangle. Vertically stacked openings with a legal web are valid. Complexity O(k log k + conflicts). Validate the whole batch before cutting.
3. Add all sill and head events to the join bands. In each open z band subtract the **union** of active through-strips [s₀,s₁] × [−h,h] from the joined footprint. Emit the oriented vertical boundary of the remaining cells. At each event, with solid below D and above U, emit D∖U facing +Z and U∖D facing −Z. Outside the wall use the empty set. This also removes the bottom cap across a door. Sweep sorted station intervals, processing ends before starts. Work is proportional to the band output after sorting, worst case quadratic for staggered openings.
4. On each common plane and semantic surface, split edges at shared events, cancel oppositely oriented internal edges and walk the remaining cycles with material on the left. Nest by containment and orient as §3. Keep interface seams and semantic changes. A window becomes an inner ring on each side. A door joins the outer ring. The low-station jamb normal is +d, high-station −d, sill +Z, head −Z. These reveals already exist in the band boundary. Do not emit a second set.
5. Add optional frame, pane and leaf as separate closed parts keyed by opening and role. Example defaults for the fixture are 8 mm glass centered at q=0 or a 40 mm closed leaf, each inset 3 mm from the aperture perimeter. Validate thickness and clearances. A swing arc is a drafting symbol. Report host net quantities separately from insert schedules.

For §1 the three band widths are 5100, 3300 and 6000 mm over heights 900, 1200 and 900 mm. Their width × height sum times thickness independently checks the signed mesh volume.

Use one 2D overlay implementation for band differences, coplanar merging and sections. Split crossings and collinear overlaps into atomic edges with source lists. Sort outgoing half-edges by quadrant and robust orientation. Traverse the predecessor of the reverse edge in CCW order to keep the bounded face on the left. Group nested cycles into cells, seed the unbounded cell with zero winding, propagate signed coverage across twins and evaluate union/difference predicates per cell. Keep edges separating selected from unselected cells. Inconsistent winding or unresolved sub-w slivers fail with the source IDs.

### 4.4 Levels and change propagation

Level elevations are explicit world Z values. Resolve a bound datum to level.elevation + offset. Fixed top = resolved base + height. A bound top resolves independently. A level lock forbids changing its elevation. An element lock forbids changing its binding or offset. Moving an unlocked referenced level still moves bound elements. A drag on a bound element changes its unlocked offset only. Detach requires a separate operation preserving current world Z.

Index level → bound elements → openings, joints, spaces, dependent views and graph read ports. If level 0 moves +100 in §1 while the top stays bound to 3000, height becomes 2900, sill becomes 1000, both heads become 2200. A level-relative cut moves to 1300. Check level ordering, positive clear height and all hosts in one edit. A failed head clearance rolls back the level change. Deleting a referenced level requires a simultaneous rebind.

## 5. Picking, inference and curved geometry

**Ray.** Traverse a world AABB tree then per-part triangle BVH front to back with ε-expanded slabs. Refit changed leaves, rebuild when the sum of internal box areas exceeds twice its post-build baseline. For normalized ray (o,d) and triangle (a,b,c), use two-sided Möller–Trumbore.

```text
e=b−a   f=c−a     p=d×f     det=e·p
s=o−a   q=s×e     u=s·p/det
v=d·q/det         t=f·q/det
```

Skip zero area and parallel |det| ≤ 10⁻¹² |e×f|, with a separate workplane query for grazing gestures. Require t ≥ near and ≤ far. For each barycentric weight (1−u−v,u,v) allow a negative slack ε divided by its opposite-edge altitude. Choose the nearest hit, then within ε of that minimum prefer front-facing, then (entity,part,face,triangle). Return revision, `tri_face[i]` → FaceRef, point and barycentrics. Test an exact edge from both triangles. A stale revision triggers a fresh pick.

**Inference.** Intersect the ray with the active plane or selected surface. Query visible geometry within a cursor frustum of 8 logical pixels. Work in the plane's orthonormal basis. For segment A→B, e=B−A, anchor H and raw target P, use the following candidates.

| Mode | Construction |
|---|---|
| Endpoint / Midpoint | A, B / A+e/2 |
| Center | analytic arc, circle or rectangle center. Never a tessellation box center |
| Perpendicular | A + e dot(H−A,e)/dot(e,e) if foot lies on segment |
| Parallel | H + e dot(P−H,e)/dot(e,e) |
| AxisLock | closest point on H+tX, H+tY or H+tZ to the ray. Freeze last valid parameter if nearly parallel |
| Grid | local origin plus spacing × round-to-even of local coordinates divided by spacing |
| GoldenSection | A+e/φ and B−e/φ, φ=(1+√5)/2 |

Discard degenerate sources, behind-camera and occluded candidates unless X-ray is enabled. Apply explicit locks as hard constraints first. Intersect lock and reference geometry where possible, discard incompatible points. Rank within 8 px by (rounded quarter-pixel distance, table priority, source ID, parameter), retain the current valid snap until 12 px or a challenger wins by 2 px. No reference anchor means no relational candidate. Return a witness for highlighting and optional constraint creation. Interactive thresholds never weld model vertices.

**Upgrade seam.** Core stores a versioned geometry recipe ID plus a stable subshape role, never an earcut or external kernel handle. Add analytic line, arc and rational spline recipes with knot vector, degree, homogeneous control points and domain. Evaluate splines by de Boor in homogeneous coordinates with validated nonzero weights. Introduce a kernel provider for trimmed surfaces, twin coedges, parameter-space loops, tessellation and plane intersections. Keep planar bodies on the fast path. A future `truck` adapter maps its own topology to those roles, returns an explicit old→new correspondence or ambiguous reference, and cannot silently replace a missing provider with editable triangles. Tessellate each shared curve once per tolerance, reuse samples on both trims and refine interiors by chord and normal error. Start with circular extrusions, chord ≤ 0.05 mm for display and analytic arcs for drafting. For unsupported exact cuts require opt-in approximation with reported error. Cache by provider, version and tolerance.

## 6. Parametric graph

```rust
enum PortValue {
    Bool(bool), Int(i64), Real(f64), Length(Mm), Angle(Radians),
    Text(String), Point(Point3), Vector(Vec3), Plane(Plane),
    Curve(CurveRef), Region(RegionRef), Body(BodyRef),
    Element(EntityId), Recipe(Recipe), List(Vec<PortValue>),
}
enum LacingMode { Shortest, Longest, CrossReference }
enum Access { Item, List }
struct Port { name: PortId, ty: AtomType, access: Access, optional: bool }
trait Node: Send + Sync {
    fn spec(&self) -> NodeSpec;
    fn eval(&self, ctx: &ReadContext, args: &[PortValue])
        -> Result<Vec<PortValue>, NodeError>;
}
```

Lists are homogeneous and flat in v1. The port schema carries the type even for `[]`. One incoming edge or one literal per input. Optional inputs have typed defaults, applied only when absent. Exact types pass. Int → Real requires exact representability (conservative |x| ≤ 2⁵³). All other changes use explicit nodes, including number → mm, degrees → radians and point → vector. A list port receives a whole list, promoting a scalar to a singleton. Item ports map over lists. Reject nested lists and implicit flattening. For nodes returning lists under mapping require an explicit flat-map adapter carrying source keys.

### 6.1 Replication and scheduling

With no mapped lists evaluate once. Otherwise broadcast scalar arguments. If **any mapped list is empty**, all three modes return a typed empty list for each output, with zero calls. A whole-list consumer such as Count still runs on `[]`. For A=[a,b], B=[1,2,3] in declared port order:

| Mode | Rows |
|---|---|
| Shortest | a1 b2 |
| Longest | a1 b2 b3, repeat the last available item |
| CrossReference | a1 a2 a3 b1 b2 b3, last port fastest |

Use checked products and sums. Default limit 100,000 rows per node, 1,000,000 per evaluation, before allocation. Zip modes carry driver item keys (first shortest or first longest mapped port, respectively), cross mode carries ordered key tuples. If a stable key is unavailable use explicit ordinal provenance and warn that reorder changes identity. Preserve output order independent of worker completion. A row failure identifies node, port and row and blocks dependent nodes. Other branches may preview. A bake requires all selected dependencies to succeed.

Validate IDs, ports and types on load and on every rewire. Kahn with a ready set ordered by node UUID gives reproducible order. Count every connected edge, including multiple edges between a pair. If vertices remain, Tarjan on the residual graph identifies exactly SCCs of size >1 and self-loops. Report a concrete edge path with ports and distinguish blocked descendants. No implicit feedback or previous-frame reads. Topology work O(E + V log V) plus linear SCC diagnosis.

### 6.2 Cache contract

```text
input key = BLAKE3(domain, op + ABI, settings, lacing, typed defaults,
                   ordered effective input values + item keys,
                   declared external reads, applicable kernel policy)
port hash = BLAKE3(type, ordered canonical output + provenance)
```

Use a versioned length-prefixed binary encoding, fixed tags, little-endian normalized f64 bits, UTF-8 byte strings, sorted map keys and ordered lists. Frame each variable-length component separately. Hash a body by content and stable role mapping. Entity ID alone is insufficient. Context reads include requested field, ID, value or explicit absence. A spatial query also depends on membership of its indexed region. Recheck recorded dynamic reads before reuse. Disallow undeclared I/O, clock and random state. Seed stochastic nodes explicitly. Include instance ID only where observable. Keep provenance relative on reusable entries, attach producing node ID on publication.

- An input edit dirties its consumer. Disconnect invalidates the old destination and reconnect invalidates the new one. Mark reachable consumers pending in the union of old and new graphs. Never invalidate producers for a downstream setting change. A node position or selection edit has no semantic effect.
- Visit in topological order. Build the effective key after predecessors settle. A hit reuses immutable outputs. A miss runs once per key, recomputes port hashes and wakes only changed-port subscribers plus independently dirty nodes. An unchanged result stops propagation. A deleted input, changed default or changed item order participates in the key.
- Cache successes only. Version the node ABI, tolerance policy, math backend and external reference contents where used. Eviction may affect cost only. A cancelled job may not publish outputs to another revision. Keep errors separate from the last good preview. Never bake stale previews. Initial cache is memory-only with byte-budgeted LRU. Use reproducible reductions and a pinned math implementation for cross-platform replay.

### 6.3 Wire format and library

`.archgraph.json` v1 uses UTF-8, no duplicate keys, finite shortest-round-trip numbers, lowercase hex IDs, stable string port names and an explicit operation version. Integers outside interoperable JSON precision use tagged decimal strings. Example of a valid small graph:

```json
{
  "schema": "mrarch.graph/1",
  "id": "00000000000000000000000000000001",
  "units": "mm",
  "nodes": [
    {"id":"0000000000000000000000000000000a","op":"Length","version":1,
     "lacing":"Shortest","inputs":{"value":{"Length":200.0}}},
    {"id":"0000000000000000000000000000000b","op":"ScaleLength","version":1,
     "lacing":"Longest","inputs":{"factor":{"Real":2.0}}}
  ],
  "edges": [
    {"from":["0000000000000000000000000000000a","out"],
     "to":["0000000000000000000000000000000b","length"]}
  ],
  "outputs":[["0000000000000000000000000000000b","out"]]
}
```

Root requires the six fields shown. Optional `layout` maps node IDs to editor XY, `extensions` holds namespaced metadata. Node fields as shown plus optional typed `settings`. `inputs` maps literal ports to single-tag values. Lists use `{"List":{"of":"Length","items":[10,20]}}`. Edges carry two endpoint tuples. Reject dangling IDs, duplicate producers, missing required inputs, incompatible tags and unsupported major versions. Preserve unknown operations as inert nodes with original JSON, block affected outputs. Migrations are pure version steps, save explicitly. Sort nodes by ID and edges by destination then source. Keep published output order. Cache, baked state and evaluated geometry live outside this file.

| Nodes | Principal inputs → result |
|---|---|
| Length, ScaleLength, Degrees | mm → length, length × real → length, real → angle |
| PointXYZ, VectorXYZ, PlaneByNormal | three lengths → point or vector, point + direction → plane |
| Line, Arc3Pt, DivideCurve | endpoints → curve, three points → arc, curve + positive count → points |
| Rectangle, Region, Offset | plane + dimensions → region, closed curves → region, region + length → region |
| Move, Rotate, ArrayLinear | geometry + vector / axis and angle / step and count → geometry or list |
| Extrude, Area, Centroid | region + vector → body, region → real in mm² or point |
| Level, WallByAxis, Slab, Column | elevation → level recipe, line + level + height + thickness → wall, region + level + thickness or height → slab or column |
| Door, Window, AttachOpenings | station + width + sill + height + handing → insert recipe, wall + insert list → hosted assembly |
| Space, ReadElement, Section | region + level + name → space recipe, ID → body, body + plane → curves |
| Count, KeyBy, Publish | list → int, list + unique text keys → keyed list, keyed recipes → bake selection |

Geometry overloads resolve statically. Area in v1 is a documented scalar in mm² and cannot implicitly feed a Length. Reject zero normals, collinear arc points and invalid offsets.

### 6.4 Idempotent bake

```rust
fn bake_to_document(doc: &Document, evaluated: &EvaluatedGraph,
                    selection: &[OutputRef]) -> Result<EditPlan, BakeError>;
```

Use (document namespace, graph instance, node, output port, stable row key, child role) as the ownership key. Derive the proposed 128-bit ID from a domain-separated BLAKE3 digest, retain the full key and detect collisions. Persist a document-side manifest mapping key → (entity, last generated field hash). Duplicating a graph creates a new instance. Reject duplicate keys, references to the graph's own bake set and cross-graph read/write cycles.

Resolve all IDs before host references. Diff a complete selected output against its prior manifest. Insert new keys, update changed generated fields in place, retain user-owned metadata and delete vanished keys only within that selection. A successful empty list removes owned rows. A failed evaluation never means empty. A missing or manually edited owned entity, foreign dependent on deletion or mismatched owner gives a conflict with detach or explicit overwrite options. Validate all operations through §2 and commit manifest and document together. Undo restores both. Equal content yields zero commands, no revision increment and no undo entry. Two concurrent bakes on R cannot both mutate R.

## 7. A section is a geometric query

```rust
struct View {
    origin: Point3, u: Unit3, v: Unit3, toward_eye: Unit3,
    depth: Mm, scale_denominator: f64, hidden: HiddenPolicy,
}
enum Stroke { Cut, Projection, Hidden, Symbol, Annotation }
fn draft(snap: &Snapshot, view: &View, profile: &Profile)
    -> Result<Drawing, Diagnostics>;
fn write_ac1015(out: impl std::io::Write, drawing: &Drawing)
    -> Result<ExportReport, ExportError>;
```

Set n = u × v toward the viewer. Map p to (x,y,d) = (u·r,v·r,n·r), r=p−origin. Retain −depth ≤ d ≤ 0. A plan uses X,Y,+Z. Store the inverse view transform in the export report. The drawing contains f64 view coordinates, source refs, semantic stroke, line/arc/polyline/fill/text primitives and annotation scale. No screen pixels enter drafting.

### 7.1 Deterministic half-open section

The default cut for a solid is the limit approached **from retained material** (d = 0⁻), evaluated at the exact plane. A cube's top counts, its bottom does not. A horizontal sill at the cut belongs to material below. This convention makes a coincident face deterministic without numerically perturbing the plane. For surface-only drawings offer a separate coplanar-outline option.

Classify each shared vertex once as −, 0, + by d < −ε, |d| ≤ ε, d > ε. Project zeros onto the plane. For opposite signs compute t=dₐ/(dₐ−dᵦ), p=a+t(b−a), reproject residual and reuse by (part, unordered edge, plane). Compute in canonical endpoint order. The following is the complete triangle table up to permutation.

| Signs | Contribution |
|---|---|
| −−−, +++ | None |
| −−+, −++ | Segment between the two strict crossings |
| 0−+ | Zero vertex to opposite crossing |
| 0−−, 0++ | Isolated tangency, no length |
| 00− | On-plane edge once from this triangle |
| 00+ | None |
| 000 | No transverse segment. Store as coplanar coverage for projection or optional sheet outline |

Direct each nonzero segment along n × outward_face_normal so material is on the left. Two 00− triangles touching tangentially on the same ridge contribute opposite directions and cancel. A straddling pair contributes one. The perimeter of a coplanar top cap comes from the adjacent negative-side faces. For a requested coplanar sheet outline, union projected polygons and emit only the perimeter, never all triangle edges.

**Planar alternative.** For a transverse face with normal m intersect its plane and the cut plane in a line parallel to n × m. Collect edge intersections from every ring, sort by line parameter and classify each interval midpoint by outer-minus-holes winding. Emit every interior interval, including disjoint intervals. If any vertex is in the plane band, normals are nearly parallel or the plane solve is ill-conditioned, use the shared triangulation and the table above for that entire face. Verify both routes on generic cuts.

**Stitching.** Preserve signed incidence until after splitting overlapping segments. Bucket endpoints by floor(x/w), floor(y/w), search all nine cells and test actual Euclidean distance. Process lexicographically. Use the first compatible representative, never a moving average or transitive near-neighbor chain. Keep different part contours separate until overlay. A solid has priority over a coincident sheet stroke. Reject ambiguous closures across distinct features. Split collinear overlaps and T contacts, weld new intersections consistently, drop point contacts and report any collapsed structural interval.

For each atomic unordered edge sum directed incidences **per solid**. Zero cancels. A repeated identical source is counted once. Magnitude >1 in a validated shell is an error. Overlay solids by positive material coverage, not XOR. Suppress same-material seams, preserve requested material boundaries once. Degree-two runs stitch directly. At a branch use the occupied angular sectors from §4's planar overlay, splitting point-touching contours. Never close a gap longer than w. A dangling solid chain fails strict export. An open sheet may produce an open stroke without fill.

Nest rings by strict interior witnesses. Even depth is material, odd depth is void. Emit one **poché** region per even-depth outer with its immediate holes. Canonicalize the start vertex and winding. Simplify collinear vertices only after topology and label transitions are known. A BVH prunes nonintersecting parts, followed by a planar sweep costing O((s+i) log s) for s segments and i crossings in ordinary nonoverlapping events. Bound pathological overlays by a configurable event budget and return the offending view.

### 7.2 Hidden lines without a depth bitmap

1. Clip occluding triangles and candidate segments to the retained slab. Project exterior boundaries, sharp creases, explicit grid lines if enabled and silhouette edges whose incident normal dot n changes sign (deterministic tie for grazing faces). Exclude contact patches and triangulation diagonals. Add cut regions at d=0 as occluders. Treat glass as non-occluding by default.
2. Index projected opaque triangles by 2D bounds. For each candidate segment p(t), clip its [0,1] range against the three projected half-planes of each overlapping triangle. Skip triangles with degenerate projected area for coverage. On that interval both segment and barycentric triangle depth are affine. Intersect with d_triangle(t) − d_edge(t) > ε, splitting at the equality root. Ignore coincident incident faces. Merge occluded intervals and emit their complement. This catches a depth crossing **inside** a projected triangle.
3. Cut wins over coincident projection, visible wins over hidden, then layer priority and source ID decide duplicates. Suppress hidden spans or emit explicitly dashed strokes. Separate symbolic inserts from physical geometry by opening ID. Dimension and tag placement sees only final visible strokes. Cache by snapshot dependencies, view frame, depth, policy and profile.

### 7.3 Plan symbols and annotation

Use the same half-open convention, sill < cut ≤ head after plane-band classification. Only horizontal plans replace intersected insert parts with symbols. Keep actual jamb edges. A cut outside the aperture leaves physical geometry eligible for projection.

- **Door.** Set hinge H at the chosen low or high jamb on the configured pivot line. Let e point toward the opposite jamb, r be clear swing width and σ = ±1 the requested rotation sign in the plan basis. Draw the leaf H → H+r R(σ α)e with α=90° by default. The arc connects the closed and open tips about H. For negative sweep swap endpoints for DXF CCW angles. Normalize degrees modulo 360. With H=(600,0), e=X, r=900 and positive swing the tip is (600,900). Never use a reflex 270° arc.
- **Window.** Draw three clipped parallel spans between jambs at q=−0.6h,0,+0.6h, with end closures. Suppress duplicate pane strokes. Preserve an uninterrupted host cut at heights below the sill.
- **Exterior chains.** Walk exterior boundary runs, coalesce collinear walls, project corners and opening jambs onto each run, sort, deduplicate within w. Place chained dimensions then overall dimensions along the outward normal at 8S and 15S mm, with 2.5S text and 1S extension gaps for scale 1:S. Measure unrounded model distances, round only labels. Carry rounding residual to the largest segment if needed for a consistent total. Use extension lines, 45° ticks, baseline and TEXT. Shift colliding labels outward with leaders. These are editable primitives.
- **Spaces.** Compute net shoelace area minus holes in mm², divide by 10⁶ for m². Use the area centroid if inside with label clearance, otherwise maximize signed distance to boundaries by best-first quadtree, stopping when the remaining upper bound improves by <1 mm. Place number, localized name and area on separate lines. If no fit, use an external leader and issue a placement warning.

## 8. AC1015 is a file contract

Write deterministic ASCII DXF as alternating code and value lines with CRLF, decimal point, no locale grouping, finite round-trip doubles and no BOM. Use an audited R2000 skeleton with symbolic handle references, generated once from a clean empty drawing and checked into the future test fixtures with provenance. Allocate unique uppercase hexadecimal handles in stable record order before writing. Remap owners and dictionary pointers, preserve reserved root 0, set `$HANDSEED` (5) to the next free handle. Never splice entities into an arbitrary user file.

1. Emit SECTION/ENDSEC pairs in order HEADER, CLASSES, TABLES, BLOCKS, ENTITIES, OBJECTS, then 0/EOF. In [HEADER](https://help.autodesk.com/cloudhelp/2026/ENU/AutoCAD-DXF/files/GUID-A85E8E67-27CD-4C59-BE61-4DC9FADBE74A.htm) write 9/`$ACADVER` 1/AC1015, 9/`$INSUNITS` 70/4, 9/`$MEASUREMENT` 70/1, 9/`$DWGCODEPAGE` 3/ANSI_1252 and actual drawing extents. Preserve the template's R2000 classes and dictionaries.
2. Include VPORT (`*Active`), LTYPE, LAYER (including 0), STYLE, VIEW, UCS, APPID, DIMSTYLE and BLOCK_RECORD. Each table has a handle, owner, AcDbSymbolTable marker, correct 70 count and ENDTAB. Preserve special DIMSTYLE handles (105). Define matching `*Model_Space` and `*Paper_Space` records, BLOCK/ENDBLK pairs, layout objects and dictionary links. Model entities use 330 = model-space **block record** handle.
3. Symbol records have 5, 330, 100/AcDbSymbolTableRecord then the specific subclass. [LTYPE](https://help.autodesk.com/cloudhelp/2017/ENU/AutoCAD-DXF/files/GUID-F57A316C-94A2-416C-8280-191E34B182AC.htm) uses AcDbLinetypeTableRecord, 2 name, 70/0, 3 description, 72/65, 73 element count, 40 total absolute length. Register BYBLOCK, BYLAYER and CONTINUOUS with zero elements. DASHED has 73/2, 40/(3S), repeated 49/(2S),74/0 and 49/(−S),74/0 at `$LTSCALE`=1.
4. [LAYER](https://help.autodesk.com/cloudhelp/2018/ENU/AutoCAD-DXF/files/GUID-D94802B0-8BE8-4AC9-8054-17197688AFDB.htm) uses AcDbLayerTableRecord, 2 name, 70/0, 62 positive ACI, 6 registered linetype, 290/1, 370 legal lineweight in **0.01 mm** and 390 referencing the skeleton's Normal plot style. Use configurable office aliases. The presets below are conventions, not certification against a national standard.

| Role | AIA-style / GB-style alias | ACI / 370 |
|---|---|---|
| Structural cut | A-WALL-CUT / J-QIANG | 7 / 50 |
| Projection | A-WALL-PROJ / J-TOUYING | 8 / 18 |
| Hidden, DASHED | A-GENM-HIDN / J-XUXIAN | 9 / 13 |
| Poché | A-WALL-PATT / J-TIANCHONG | 8 / 13 |
| Door | A-DOOR / J-MEN | 1 / 25 |
| Window | A-GLAZ / J-CHUANG | 4 / 25 |
| Dimensions | A-ANNO-DIMS / J-BIAOZHU | 3 / 18 |
| Room tags | A-ANNO-TEXT / J-FANGJIAN | 2 / 18 |

**Entity serialization.** Use [common codes](https://help.autodesk.com/cloudhelp/2024/ENU/AutoCAD-DXF/files/GUID-3610039E-27D1-4E23-B6D3-7E60B22BB5BD.htm), 62/256 and 370/−1 for BYLAYER. Use XY OCS at elevation zero with +Z extrusion. The following [LWPOLYLINE](https://help.autodesk.com/cloudhelp/2020/ENU/AutoCAD-DXF/files/GUID-748FC305-F3F2-4F74-825A-61F04D757A50.htm) is the first cut rectangle of §1, assuming model record 1F. Each tuple expands to two lines.

```text
(0,LWPOLYLINE) (5,A1) (330,1F)
(100,AcDbEntity) (8,A-WALL-CUT) (62,256) (370,-1)
(100,AcDbPolyline) (90,4) (70,1) (38,0.0)
(10,0.0)   (20,-100.0)
(10,600.0) (20,-100.0)
(10,600.0) (20,100.0)
(10,0.0)   (20,100.0)
```

Compute 90 from the **final** vertex vector, checked i32. No repeated closing point. Set the low bit (mask 1) of 70 only for closed paths. Require ≥2 vertices open or ≥3 closed. Emit LINE with AcDbLine and 10/20/30, 11/21/31. [ARC](https://help.autodesk.com/view/ACD/2025/ENU/?guid=GUID-0B14D8F1-0EBA-44BF-9108-57D8CE614BC8) uses AcDbCircle with 10/20/30 center and 40 radius, then AcDbArc with 50/51 degrees.

For [solid HATCH](https://help.autodesk.com/cloudhelp/2024/ENU/AutoCAD-DXF/files/GUID-C6C71CED-CE0F-4184-82A5-07AD6241F15B.htm) use AcDbHatch, zero elevation point, +Z normal, 2/SOLID, 70/1, 71/0 and 91 loop count. Each [polyline path](https://help.autodesk.com/cloudhelp/2024/ENU/AutoCAD-DXF/files/GUID-DC5215D6-E73F-4DFF-8BE9-01CA9610FAEE.htm) uses 92/3 outer or 92/2 hole, 72/0, 73/1, 93 vertex count, repeated 10/20 and 97/0. Finish 75/0, 76/1, 98/0. Draw fills before strokes.

[TEXT](https://help.autodesk.com/cloudhelp/2023/ENU/AutoCAD-DXF/files/GUID-62E5383D-8A14-47B4-BFC4-35824CAE8363.htm) uses AcDbText, insertion point, 40 height, 1 content, 50 rotation, 7 defined style, then a second AcDbText marker and 73/0 for baseline. For centered alignment set 72/1 and supply 11/21/31 before the second marker. Reject embedded newlines in tag values. Encode non-ASCII BMP characters with [DXF escapes](https://ezdxf.readthedocs.io/en/stable/low_level_tools/dxf_unicode_decoder.html) such as `\U+95E8` for 门. Escape literal control sequences. Flag unsupported non-BMP text or missing CJK glyph coverage before export. Never inject raw UTF-8 into this profile.

### 8.1 Optional DWG transport

Always finalize and validate DXF first. An explicitly configured executable runs as a separate process with argument arrays, no shell, an isolated per-job input and output directory and a 60 s default timeout. Probe installed capabilities before choosing a profile.

```text
dxf2dwg --as r2000 -o out/plan.dwg in/plan.dxf
ODAFileConverter ABS_IN ABS_OUT ACAD2000 DWG 0 1 plan.dxf
```

Use the [LibreDWG CLI contract](https://github.com/LibreDWG/libredwg/blob/master/programs/dxf2dwg.1) or [ODA folder arguments](https://github.com/mozman/ezdxf/blob/master/src/ezdxf/addons/odafc.py). Do not link or redistribute either converter by default. Require process success, exactly one fresh regular output of plausible size and leading bytes AC1015. A signature is only a transport check. Report independent reopen status separately. Atomically publish verified files without clobbering existing paths. Missing utility, timeout, unsupported version, audit error or invalid output returns DXF plus a typed DWG failure and bounded diagnostics. A DWG-required CLI job exits nonzero. Never rename DXF as DWG.

## 9. Two integration surfaces

**Carbon · tools, voice and direct manipulation.** Generate CLI options, MCP schemas and editor commands from one versioned operation registry. Expose query, preview, apply, undo, evaluate, bake and export. A query returns revisioned IDs, roles, typed quantities and witnesses. “把 W1 窗台抬高 100 毫米” and “raise W1 sill by 100 mm” resolve the same scoped ID and relative delta. Read the current sill at R, preview an absolute sill of 1000 with unchanged height, show the new head at 2200, then submit the checked edit. Never infer units from locale alone. Multiple matches or missing units without an explicit session default return clarification choices. Deduplicate (document, request ID) with the normalized payload hash and stored result before revision checks. Reject a reused ID with a different payload. Return structured diagnostics with code, source refs, measured value, allowed range and repair hints. CLI replay bypasses speech parsing.

**Neon · real-time NPR.** Publish immutable deltas (revision, removed part IDs, changed bodies, materials, bounds). Upload indexed triangles, per-draw triangle→face lookup and feature segments with both normals and flags. Split GPU vertices at shading discontinuities while retaining the CPU mapping. Subtract a nearby tile origin in f64 before conversion to GPU f32. Compute tile minus camera in f64 each frame. Split large tiles to keep local components ≤ 8192 mm. Use a depth prepass, category fills, silhouette test and depth-biased visible edges. GridLine is a style toggle. An ID-buffer hit is a hint, confirmed by §5 against the matching generation. Discard late uploads. Camera and stroke-style changes cannot invalidate the document, graph or CAD geometry. Both the studio and headless exporter can query the same section contours.

## 10. Release gates and failure tests

These are proposed acceptance tests. Each failing edit must preserve the previous document hash, snapshot generation and undo depth. Compare metric quantities before display rounding. Use exact comparisons for IDs, topology, tags and call counts.

| Fixture / mutation | Required oracle |
|---|---|
| §1 at origin and translated by (10⁸,−10⁸,0) | Same topology, stations within ε, volume within surface area × ε, identical local cut areas within perimeter × ε |
| NaN, +∞, 10⁹+1 mm, zero-length axis, web 0.099 mm | Typed rejection before publishing geometry |
| Bow tie, touching hole, 2ε nonplanarity, 3 faces on an edge | Invalid loop, hole, plane or incidence with face IDs |
| 100 × 100 square minus centered 40 × 40 hole | Area 8400, no triangle covers center, 8 boundary edges for a sheet, zero diagonal features |
| Right angle 100/150 half-widths, reverse authored axes | Same seam ±(150,100), no duplicate cut or internal pick |
| 10° corner with 2000 mm arms, then 500 mm arms | Tip limited to 400 along bevel normal, short run rejected |
| Straight 200→300, T at host midpoint, partial-height branch | Two 50 mm shoulders, 100 mm setback for 200 host, exposed host above branch |
| D1 and W1 in both insertion orders, stacked transom, overlapping pair | Same canonical host, valid separated transom, offending pair rejected atomically |
| §1 elevation move +100, then attempted base +2500 from original | Correct 2900 height and level-relative cut, invalid head rollback |
| Shared diagonal ray, window center ray, stale GPU ID | Stable semantic side, insert or empty when filtered, stale hit re-queried |
| Segment (0,0)→(1000,0), H=(250,400) | Midpoint 500, perpendicular 250, golden stations 381.966 and 618.034 ±0.001 mm |
| Grid ties, locked Z along view, parallel snap, circle center | Even grid index, no jump, direction parallel within angular tolerance, true center |
| §6 JSON, empty list, unequal lists, 1001×1001 product | 400 mm, zero mapped calls, 2/3/6 rows, early budget error |
| A↔B→C plus D→D | SCCs {A,B} and {D}, C blocked only |
| Diamond A→B,C→D plus independent E | Changing B’s setting reruns B. If its output stays equal, D is skipped. Otherwise D runs once. A,C,E remain cached |
| Rewire, move node on canvas, change read level, evict all | Correct old/new consumer set, zero work for layout, only read dependents dirty, cold and warm results equal |
| Bake twice, reorder keyed windows, remove one, hand-edit another | Second edit empty, stable IDs, scoped delete, conflict without overwrite |
| Cube z∈[0,100], cut at 0, 50, 100, 100+2ε | 0, 1, 1, 0 closed loops. No cap diagonals or doubled corners |
| Plane through vertex, shared ridge, coplanar sheet, seam gaps 0.9w and 1.1w | Triangle table respected, tangent cancels, sheet outline once, weld only first gap |
| Hollow prism and island, point-touching squares | Hole unfilled, nested island filled, squares remain separate contours |
| Projected edge d=−5, triangle d=−8+6t covering [0,1] | Visible through t=(3+ε)/6, remainder hidden |
| §1 cut at 1200, at sill and at head | Structural areas 660000, 1020000 and 660000 mm². At 1200 one 90° arc, one leaf, three window spans |
| L-shaped room with void, bilingual tags | Interior label or leader, hole excluded from area, decoded text matches input |
| DXF raw pairs, corrupt 90, missing owner, bad lineweight | Independent scanner rejects each mutation. Valid fixture has 90=4 per rectangle, no repeated endpoint |
| R2000 interoperability | Load without recovery in ezdxf, audit with no errors or repairs, independently open in AutoCAD or ODA and compare extents, layers, loops, arcs, scale and CJK text |
| Converter absent, timeout, stale file, wrong magic, success | Preserve DXF on every path. Reopen converted DWG independently and compare §1 geometry within 0.01 mm |

**Property tests.** Generate seeded nondegenerate prisms and opening layouts. Permute faces, rotate the whole view and model together, reverse segment input and vary worker count. Compare normalized cut contours from polygon and triangle paths. For horizontal cuts integrate piecewise constant section area between consecutive z events and compare against signed mesh volume. Shrink failures to a minimal document, graph, plane, seed and policy. Add the specimen as a regression before changing tolerances.

**Build order.** First land core transactions, planar extrusion and §1 with topology and quantity tests. Next land joins, level edits, inference and shared section overlays. Then add graph replay/bake and the deterministic DXF writer against the same specimen. Gate DWG advertising on an independently reopened file for each supported converter profile. Release CI runs formatting, warning-free workspace Clippy and locked workspace tests. Track full rebuild, one-window edit, pick and section timings separately on a fixed 1000-wall scene. Record hardware, p50/p95, peak memory, bodies rebuilt and node call counts. A local edit that rebuilds unrelated walls fails the dependency test regardless of timing.
