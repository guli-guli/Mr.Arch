# RFC-003 (Neon): Real-Time 3D-to-2D ("三渲二") NPR Engine, Native GPU Studio UI & Open-Source Ecosystem

| Field | Value |
| :--- | :--- |
| **Project** | **Mr.Arch** (`Projects · 2026.10`) — Open-Source AI-Native Architectural Modeling Studio |
| **Author** | **Neon** (Round 1 Architecture RFC Competition) |
| **Scope** | `mrarch-render` · `mrarch-app` · macOS/Cross-Platform Packaging · CI & Contributor Ecosystem |
| **Coordinate / Unit Invariant** | Right-handed **Z-up**, canonical **`f64` millimeters (`mm`)** |
| **License & Attribution** | `MIT OR Apache-2.0` · **岚·建筑设计 (Mist Architect)** & **Mr.Arch Contributors** |

---

## Executive Summary

Architects judge modeling software in the first 30 seconds by two things: **how the viewport reads like a drawing** and **how effortlessly commands flow from brain to geometry**. Generic PBR viewports look like plastic game engines, while legacy CAD viewports feel sluggish and visually opaque.

This RFC specifies a cohesive visual, interactive, and distribution architecture for Mr.Arch built on five load-bearing decisions:

1. **Single Render IR, Dual Backends (`mrarch-render`)**: Both the 60fps desktop GPU viewport (`eframe` + `glow`, OpenGL 3.2 Core / GLSL 150, with a trait-clean `wgpu` v0.2 migration path) and the deterministic headless publication renderer (2× SSAA software rasterizer -> PNG + depth-tested layered vector SVG) consume the exact same `RenderScene`, `SectionPlane`, and `NprStyle` definitions.
2. **Camera-Relative Floating-Origin Precision (`f64 -> f32`)**: World coordinates remain canonical `f64` millimeters (`mm`) throughout the kernel and document. World-to-camera translation executes in `f64` on CPU before GPU upload, eliminating float jitter on kilometer-scale architectural sites.
3. **macOS Apple Silicon OpenGL 3.2 Core Safety First**: Because macOS Core Profile clamps `glLineWidth` to `1.0` and strictly enforces VAO binding and GLSL 150 syntax, all architectural lineweights (`0.13 mm–0.70 mm`) are rendered as **screen-space extruded quads** with HiDPI Retina scaling and zero deprecated GL calls.
4. **Type-Enforced 64-Pixel PNG Alignment (`AlignedDims`)**: Every raster export passes through `snap_dims_to_64(w, h)`, guaranteeing `width % 64 == 0 && height % 64 == 0` at the API boundary without cropping architectural framing.
5. **Viewport-First Studio UI + Atomic AI Live Sync (`mrarch-app`)**: >= 82% canvas area by default, fusing Rhino's Command Bar, SketchUp's direct tool strip + VCB + axis lock, instant 4-style "三渲二" switching, collapsible GH Node Graph drawer, Push-to-Talk Voice (`V`) HUD, and atomic-rename-safe `--watch` hot-reload that preserves camera and selection state.

---

## 1. Dual-Backend Real-Time 3D-to-2D ("三渲二") NPR Engine (`mrarch-render`)

### 1.1 Crate Module Layout & Floating-Origin Precision Bridge

```text
crates/mrarch-render/src/
├── lib.rs              # Public API re-exports
├── dims.rs             # AlignedDims newtype & snap_dims_to_64() guard
├── camera.rs           # f64 Z-up Perspective/Ortho camera & gimbal-safe basis
├── style.rs            # 4 signature NPR styles + TOML custom style loader
├── section.rs          # Watertight f64 plane clipping, loop stitching, Earcut Poché
├── scene.rs            # RenderScene IR, camera-relative f64->f32 packer, BVH picking
├── backend/
│   ├── mod.rs          # RenderBackend trait + SceneUploadDelta + Std140Uniforms
│   ├── gl32.rs         # v0.1 eframe/glow OpenGL 3.2 Core (GLSL 150) backend
│   └── wgpu_plan.rs    # v0.2 wgpu/WebGPU backend contract & feature gate
├── headless/
│   ├── raster.rs       # 2x SSAA tiled software Z-buffer + analytic shadow/ink -> PNG
│   └── svg.rs          # Exact interval HLR + polyline chaining -> 7-layer vector SVG
└── shaders/
    ├── shadow.vert/.frag
    ├── surface.vert/.frag
    ├── ink_line.vert/.frag
    └── paper_post.vert/.frag
```

**Floating-Origin Bridge (`f64 -> f32`)**:
Site models in millimeters frequently sit far from `(0, 0, 0)` (e.g., `x = 4.5e7 mm`). Uploading raw `f32` positions destroys sub-millimeter precision (`ULP ≈ 4 mm`). Instead, `RenderScene` computes a camera-relative origin `origin_mm: [f64; 3] = camera.eye_mm` (updated whenever `|eye - origin| > 50_000.0 mm`):

```rust
/// Converts canonical f64 world mm into jitter-free f32 relative to camera origin.
#[inline]
pub fn world_to_gpu_f32(p_mm: [f64; 3], origin_mm: [f64; 3]) -> [f32; 3] {
    [
        (p_mm[0] - origin_mm[0]) as f32,
        (p_mm[1] - origin_mm[1]) as f32,
        (p_mm[2] - origin_mm[2]) as f32,
    ]
}
```

The GPU view matrix is built with `(eye_mm - origin_mm)` as its translation (typically `[0.0, 0.0, 0.0]`), preserving `f64` geometric truth while keeping GPU shaders strictly `f32`.

---

### 1.2 Unified `RenderBackend` Trait & `wgpu` v0.2 Migration Contract

```rust
/// Backend-agnostic interface shared by GL32 (v0.1), wgpu (v0.2), and Headless Raster.
pub trait RenderBackend {
    type SurfaceCtx<'a>;

    /// Sync dirty bodies, Poché caps, and classified feature edges to backend storage.
    fn sync_scene(&mut self, delta: &SceneUploadDelta) -> Result<(), RenderError>;

    /// Execute the full multi-pass NPR pipeline for the current frame.
    fn render_frame(
        &mut self,
        ctx: &mut Self::SurfaceCtx<'_>,
        params: &FrameParams,
    ) -> Result<FrameStats, RenderError>;

    /// Optional offscreen readback into a 64px-aligned RGBA8 buffer (GPU export / tests).
    fn readback_rgba(&mut self, dims: AlignedDims) -> Result<PixelBuffer, RenderError>;

    /// Deterministic cleanup of GPU handles (VAOs, VBOs, FBOs, programs).
    fn destroy(&mut self);
}

#[derive(Clone, Debug)]
pub struct FrameParams {
    pub viewport_px: [u32; 4],       // Physical pixels (x, y, w, h)
    pub pixels_per_point: f32,       // Retina scale factor (1.0, 2.0, etc.)
    pub camera: CameraState,         // Z-up f64 Perspective or Orthographic
    pub style: NprStyleConfig,       // Active style parameters & hex palette
    pub section: Option<SectionPlane>,
    pub selected_ids: Vec<u64>,      // Highlighted Carbon EntityIds
    pub ai_flash_ids: Vec<(u64, f32)>, // (EntityId, remaining_alpha) for live sync
}
```

**Clean v0.1 (`glow` OpenGL 3.2) -> v0.2 (`wgpu` / WebGPU) Parity Mapping**:

| Concern | v0.1 `Gl32Backend` (`eframe` + `glow`) | v0.2 `WgpuBackend` (`eframe/wgpu`) | Shared Upstream (Zero Rewrite) |
| :--- | :--- | :--- | :--- |
| Vertex Buffers | Explicit VAO + interleaved VBOs | `wgpu::Buffer` + `VertexBufferLayout` | `GpuVertex`, `GpuEdgeInstance` layouts |
| Frame Uniforms | `Std140Uniforms` UBO / `uniform*` | `wgpu::BindGroup` (binding 0) | `#[repr(C)]` bytemuck uniform struct |
| Clipping Plane | `glEnable(GL_CLIP_DISTANCE0)` | Fragment `if (dot(p, n) > d) { discard; }` | CPU `SectionPlane` + `PocheCapMesh` |
| Ink Lineweights | Instanced screen-space quads | Identical instanced quads | `EdgeClassifier` + `FeatureEdge` buffer |
| Shaders | `#version 150 core` GLSL | WGSL (validated via `naga`) | Shared lighting/palette math & golden PNG tests |

---

### 1.3 Mandatory 64-Pixel Alignment Guard (`snap_dims_to_64`)

Every raster PNG emitted by `mrarch-render` (headless or GPU readback) must satisfy `width % 64 == 0 && height % 64 == 0`. To preserve full architectural composition without clipping roof eaves or title margins, the default mode pads outward with the active paper/background color (`SnapMode::CeilPad`).

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapMode {
    /// Round up to next multiple of 64; pad margin with style background (default).
    CeilPad,
    /// Round down to previous multiple of 64 (min 64); center-crop safely.
    FloorCrop,
    /// Nearest multiple of 64 (ties round up).
    Nearest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlignedDims {
    width: u32,
    height: u32,
}

impl AlignedDims {
    pub const MIN: u32 = 64;
    pub const MAX: u32 = 8192;

    pub fn width(self) -> u32 { self.width }
    pub fn height(self) -> u32 { self.height }
}

/// Enforces `width % 64 == 0 && height % 64 == 0` for all PNG exports.
pub fn snap_dims_to_64(w: u32, h: u32, mode: SnapMode) -> AlignedDims {
    let snap = |v: u32| -> u32 {
        let clamped = v.clamp(1, AlignedDims::MAX);
        let snapped = match mode {
            SnapMode::CeilPad => ((clamped + 63) / 64) * 64,
            SnapMode::FloorCrop => (clamped / 64) * 64,
            SnapMode::Nearest => ((clamped + 32) / 64) * 64,
        };
        snapped.clamp(AlignedDims::MIN, AlignedDims::MAX)
    };
    let dims = AlignedDims { width: snap(w), height: snap(h) };
    debug_assert!(dims.width % 64 == 0 && dims.height % 64 == 0);
    dims
}
```

Common presets (`1024×768`, `768×768`, `1280×768`, `1536×1024`, `2048×1536`) pass through unmodified; arbitrary user requests (e.g., `1200×800`) snap cleanly to `1216×832` (`CeilPad`) with exact aspect-preserving letterbox padding in the active paper color.

---

### 1.4 Real-Time Desktop GPU Pipeline (`eframe` + `glow`, OpenGL 3.2 Core / GLSL 150)

#### Strict macOS Apple Silicon OpenGL 3.2 Core Rules
Apple's OpenGL 3.2 Core Profile (`NSOpenGLProfileVersion3_2Core`) is notoriously unforgiving. `Gl32Backend` enforces six non-negotiable invariants:

1. **Mandatory Explicit VAO**: Every draw call (including the full-screen paper post-process triangle) binds a live VAO (`gl.bind_vertex_array(Some(vao))`). Never draw with VAO `0`.
2. **Zero `glLineWidth > 1.0` Calls**: Apple Core Profile sets `GL_ALIASED_LINE_WIDTH_RANGE = [1.0, 1.0]` and raises `GL_INVALID_VALUE` for widths `> 1.0`. All architectural lines are rendered via **instanced screen-space extruded quads** (2 triangles per segment, 6 vertices) with analytic anti-aliased SDF edge falloff.
3. **Strict `#version 150 core` Syntax**: Use `in`/`out` qualifiers only (never `attribute`/`varying`/`texture2D`/`gl_FragColor`). Because `layout(location = N)` on fragment outputs requires GLSL 330, bind fragment outputs explicitly in Rust **before** `gl.link_program`:
   ```rust
   gl.bind_frag_data_location(program, 0, "o_color");
   gl.bind_frag_data_location(program, 1, "o_normal_depth");
   ```
4. **No Deprecated Fixed-Function State**: Never call `glEnable(GL_LINE_SMOOTH)`, `glAlphaFunc`, or immediate-mode routines.
5. **HiDPI Retina Scaling**: Compute viewport from `egui::Rect * pixels_per_point`; scale all lineweight thicknesses and grain frequencies by `u_ppp` so `0.35 mm` ink strokes remain razor-sharp on Apple Retina displays (`2.0×`).
6. **Clean `egui_glow` State Isolation**: Inside `egui::PaintCallback`, explicitly save and restore `GL_CURRENT_PROGRAM`, `GL_VERTEX_ARRAY_BINDING`, `GL_DEPTH_TEST`, `GL_DEPTH_WRITEMASK`, `GL_CULL_FACE`, `GL_BLEND`, `GL_SCISSOR_TEST`, `GL_POLYGON_OFFSET_FILL`, and `GL_CLIP_DISTANCE0`.

#### 5-Pass Real-Time NPR Frame Graph

```text
Pass 1: Shadow Depth Map (2048x2048 DEPTH_COMPONENT24, tight ortho sun frustum)
   │
Pass 2: Main Surface + G-Buffer (offscreen FBO: Color RGBA8 + NormalDepth RGBA16F + Depth24)
   │     • gl_ClipDistance[0] active when SectionPlane is set
   │     • GL_POLYGON_OFFSET_FILL (1.0, 2.0) to yield cleanly to Poché & ink lines
   │
Pass 3: Watertight Section-Cut Poché Caps (depth test ON, no polygon offset, 45° hatch option)
   │
Pass 4: Screen-Space Extruded Architectural Ink Lines (instanced quads per FeatureEdge)
   │     • Dynamic silhouette filter: dot(n0, V) * dot(n1, V) <= 0.0
   │     • Per-tier thickness (0.13mm..0.50mm), organic overshoot (Vellum), dashed hidden lines
   │
Pass 5: Full-Screen Paper Grain + Sobel Crease Reinforce + Vignette -> Blit to egui Viewport
```

#### Core GLSL 150 Shaders

**Surface NPR Shader (`surface.frag`, `#version 150 core`)**:
```glsl
#version 150 core

in vec3 v_world_rel;      // Camera-relative position (mm)
in float v_world_z;       // True canonical Z (mm) for contact shadow near z=0
in vec3 v_normal;
in vec4 v_shadow_coord;   // Light-space NDC [0,1]

uniform sampler2D u_shadow_map;
uniform int   u_style_id;       // 0=Pen, 1=Vellum, 2=Blueprint, 3=Clay
uniform vec3  u_sun_dir;        // Normalized world-space sun vector
uniform vec3  u_eye_dir;        // Normalized view direction
uniform vec3  u_paper_color;
uniform vec3  u_lit_color;
uniform vec3  u_shade_color;
uniform vec3  u_shadow_tint;
uniform float u_shadow_alpha;
uniform float u_ppp;

out vec4 o_color;
out vec4 o_normal_depth;

float hash21(vec2 p) {
    p = fract(p * vec2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}

float pcf_shadow(vec4 sc, float ndotl) {
    if (sc.z > 1.0 || sc.x < 0.0 || sc.x > 1.0 || sc.y < 0.0 || sc.y > 1.0) return 1.0;
    float bias = max(0.0018 * (1.0 - ndotl), 0.0004);
    vec2 texel = 1.0 / vec2(textureSize(u_shadow_map, 0));
    float vis = 0.0;
    for (int x = -1; x <= 1; ++x) {
        for (int y = -1; y <= 1; ++y) {
            float d = texture(u_shadow_map, sc.xy + vec2(x, y) * texel).r;
            vis += (sc.z - bias <= d) ? 1.0 : 0.0;
        }
    }
    return vis / 9.0;
}

void main() {
    vec3 N = normalize(v_normal);
    float ndotl = dot(N, normalize(u_sun_dir));
    float hemi = 0.5 + 0.5 * N.z;
    float shadow = pcf_shadow(v_shadow_coord, max(ndotl, 0.0));
    vec3 col = u_lit_color;

    if (u_style_id == 0) {
        // 1. Technical Pen Make2D: clean architectural 2-tone + 12% cast shadow
        float band = smoothstep(0.12, 0.24, ndotl);
        col = mix(u_shade_color, u_lit_color, band);
        col = mix(col, col * u_shadow_tint, (1.0 - shadow) * u_shadow_alpha);
    } else if (u_style_id == 1) {
        // 2. Architectural Ink & Wash Vellum: quantized watercolor wash + hemisphere AO + grain
        float wash = smoothstep(0.05, 0.55, ndotl * 0.75 + hemi * 0.25);
        float quant = mix(wash, floor(wash * 3.0 + 0.5) / 3.0, 0.55);
        col = mix(u_shade_color, u_lit_color, quant);
        col = mix(col, col * u_shadow_tint, (1.0 - shadow) * 0.22);
        float grain = (hash21(floor(gl_FragCoord.xy / max(u_ppp, 1.0))) - 0.5) * 0.064;
        col += vec3(grain);
    } else if (u_style_id == 2) {
        // 3. Cyanotype Blueprint: translucent Prussian wash + Fresnel rim
        float band = smoothstep(0.0, 0.45, ndotl);
        col = mix(u_shade_color, u_lit_color, band);
        float fresnel = pow(1.0 - abs(dot(N, normalize(u_eye_dir))), 2.5);
        col += vec3(0.306, 0.659, 0.871) * fresnel * 0.18;
    } else {
        // 4. Clay Studio Massing: warm key sun + cool sky hemisphere + z=0 contact shadow
        float diffuse = max(ndotl, 0.0) * shadow;
        vec3 key_light = vec3(1.0, 0.965, 0.910) * diffuse * 0.92;
        vec3 sky_fill  = mix(vec3(0.851, 0.812, 0.757), vec3(0.839, 0.902, 0.961), hemi) * 0.42;
        float contact_ao = 1.0 - 0.38 * exp(-max(v_world_z, 0.0) / 450.0) * (1.0 - 0.5 * max(N.z, 0.0));
        col = u_lit_color * (key_light + sky_fill) * contact_ao;
        col = mix(col, col * vec3(0.76, 0.79, 0.84), (1.0 - shadow) * 0.20);
    }

    o_color = vec4(clamp(col, 0.0, 1.0), 1.0);
    o_normal_depth = vec4(N * 0.5 + 0.5, gl_FragCoord.z);
}
```

**Screen-Space Extruded Architectural Ink Shader (`ink_line.vert`, `#version 150 core`)**:
```glsl
#version 150 core

// Per-vertex quad corner: x in {0.0, 1.0} along segment, y in {-1.0, +1.0} across width
in vec2  a_corner;
// Per-instance FeatureEdge attributes
in vec3  i_p0;
in vec3  i_p1;
in float i_width_px;      // Logical thickness scaled by u_ppp
in float i_overshoot_px;  // >0 for Ink & Wash Vellum organic tail overshoot
in float i_depth_bias;    // NDC depth offset to prevent surface stitching
in vec4  i_color;

uniform mat4 u_view_proj;
uniform vec2 u_viewport_px;
uniform float u_ppp;

out vec4  v_color;
out float v_edge_dist;    // [-1, +1] across stroke width for analytic AA
out float v_arc_px;       // Screen-space arc length for dashed hidden lines
out float v_t_overshoot;  // <0 or >1 inside overshoot tail for alpha fade

void main() {
    vec4 c0 = u_view_proj * vec4(i_p0, 1.0);
    vec4 c1 = u_view_proj * vec4(i_p1, 1.0);
    vec2 s0 = (c0.xy / c0.w) * 0.5 * u_viewport_px;
    vec2 s1 = (c1.xy / c1.w) * 0.5 * u_viewport_px;

    vec2 delta = s1 - s0;
    float seg_len_px = max(length(delta), 1e-4);
    vec2 dir = delta / seg_len_px;
    vec2 perp = vec2(-dir.y, dir.x);

    float ext = i_overshoot_px * u_ppp;
    float half_w = max(0.5 * i_width_px * u_ppp, 0.5) + 0.75; // +0.75px AA skirt
    float along = mix(-ext, seg_len_px + ext, a_corner.x);

    vec4 clip = mix(c0, c1, a_corner.x);
    vec2 offset_px = dir * (along - a_corner.x * seg_len_px) + perp * (a_corner.y * half_w);
    clip.xy += (offset_px / (0.5 * u_viewport_px)) * clip.w;
    clip.z  -= i_depth_bias * clip.w;

    gl_Position = clip;
    v_color = i_color;
    v_edge_dist = a_corner.y * (half_w / max(0.5 * i_width_px * u_ppp, 0.5));
    v_arc_px = along / max(u_ppp, 1.0);
    v_t_overshoot = along / seg_len_px;
}
```

---

### 1.5 Exact Mathematical & Color Recipes for 4 Signature Architectural NPR Styles

| Attribute | 1. Technical Pen Make2D | 2. Ink & Wash Vellum | 3. Cyanotype Blueprint | 4. Clay Studio Massing |
| :--- | :--- | :--- | :--- | :--- |
| **Paper / Ground** | `#FAF9F5` (Archival Cotton) | `#F3EFE6` + ±3.2% dual-noise tooth | `#0D2B45` -> `#091F33` vignette | `#EFECE6` -> `#DFDDD7` backdrop |
| **Surface Lit / Shade** | `#FFFFFF` / `#F1EFE9` | `#F6F1E7` / `#CFC5B4` (3-stop wash) | `#133B5C` / `#0B243B` + `#4EA8DE` rim | `#F2EFE9` plaster (key `#FFF6E8`, sky `#D6E6F5`) |
| **Section Cut Outline** | `#141414` · `0.50 mm` (`2.2 px`) | `#1E1A16` · `0.55 mm` (`2.4 px`) | `#FFD166` · `0.50 mm` (`2.2 px`) | `#2B2A28` · `0.45 mm` (`2.0 px`) |
| **Poché Cut Fill** | `#262626` (alt `#B83A2D` Vermilion) | `#3A332C` (85% sumi wash) | `#1A3E5C` + `#FFD166` 45° hatch | `#D6D2C9` (cut plaster) |
| **Primary Silhouette** | `#1A1A1A` · `0.35 mm` (`1.6 px`) | `#231F1B` · `0.35 mm` (`1.6 px`) | `#EBF6FF` · `0.35 mm` (`1.6 px`) | `#4A4945` · `0.22 mm` (`1.0 px`) |
| **Hard Crease (> 28°)** | `#2E2E2E` · `0.22 mm` (`1.0 px`) | `#3D352E` · `0.22 mm` (`1.0 px`) | `#66C7F4` · `0.20 mm` (`0.95 px`) | `#5A5853` · `0.18 mm` (`0.85 px`, α=0.55) |
| **Secondary / Seam** | `#6B6B6B` · `0.13 mm` (`0.65 px`) | `#7A6F62` · `0.13 mm` (`0.65 px`) | `#3A7CA5` · `0.13 mm` (`0.65 px`) | `#8A8780` · `0.12 mm` (`0.55 px`, α=0.35) |
| **Hidden Dashed Line** | `#9A9892` · `[4, 3]` (toggle) | Off by default | `#3A7CA5` · `[5, 4]` (α=0.65) | Off by default |
| **Shadows & AO** | Crisp `#1A1A1A` @ `12%` ground shadow | 5-tap soft `#3D362E` @ `22%` + hemi AO | None (grid `#18446B` / `#235D8F` on `z=0`) | `z=0` contact AO `exp(-z/450)` + `20%` cool shadow |
| **Stroke Signature** | Crisp ISO-128 uniform | `+3.5 px` deterministic endpoint overshoot & taper | Crisp technical + mm grid border | Subtle graphite pencil crease |

**Organic Overshoot Formula (Style 2 — Ink & Wash Vellum)**:
For each convex endpoint of a `FeatureEdge` with stable edge hash `h = hash(body_id, edge_idx) ∈ [0, 1]`, extend the screen-space segment by `overshoot_px = 2.0 + 2.5 * h`. In `ink_line.frag`, attenuate alpha smoothly across the overshoot tail (`v_t_overshoot < 0.0 || v_t_overshoot > 1.0`) via `smoothstep(0.0, 1.0, 1.0 - tail_frac)` and modulate stroke width by `0.85 + 0.30 * sin(π * clamp(v_t_overshoot, 0.0, 1.0))` to evoke fountain pen pressure without flickering during orbit.

---

### 1.6 Watertight Section-Plane Clipping & Anti-Z-Fighting Poché Algorithm

A section plane is defined in canonical `f64` mm as:
$$\Pi(\mathbf{p}) = \mathbf{n}_{\pi} \cdot \mathbf{p} - d_{\pi} \le 0 \quad (\text{kept half-space})$$
where $\mathbf{n}_{\pi}$ is unit-length pointing toward the discarded side (`Z-Cut Plan`: $\mathbf{n}_{\pi} = (0,0,1), d_{\pi} = z_{\text{cut}}$; `Y-Cut Section`: $\mathbf{n}_{\pi} = (0,1,0), d_{\pi} = y_{\text{cut}}$).

#### Step-by-Step Watertight Poché Pipeline (`section.rs`)
1. **Half-Open Plane Classification (`f64`)**: For every triangle `(v0, v1, v2)` of a closed solid `BodyMesh`, evaluate signed distances $s_i = \mathbf{n}_{\pi} \cdot \mathbf{v}_i - d_{\pi}$. Treat $|s_i| < 10^{-5}\text{ mm}$ as strictly `0` (kept side) so grazing coplanar faces never double-emit cut segments.
2. **Exact Oriented Cut Segment Extraction**: Any straddling triangle (1 vertex on one side, 2 on the other) yields one directed intersection segment $(\mathbf{a}, \mathbf{b})$ on $\Pi$. Orient $(\mathbf{a}, \mathbf{b})$ such that $(\mathbf{b} - \mathbf{a}) \times \mathbf{n}_{\text{tri}} \cdot \mathbf{n}_{\pi} > 0$, guaranteeing consistent counter-clockwise outer contours and clockwise hole loops when viewed from $+\mathbf{n}_{\pi}$.
3. **Quantized Loop Stitching**: Project endpoints onto an orthonormal 2D plane basis $(\mathbf{u}, \mathbf{v})$ and weld vertices on an integer grid of resolution $10^{-3}\text{ mm}$ (`i64` keys). Walk directed half-edges to assemble closed loops. Discard zero-length degenerate loops and gracefully flag open shells (emitting cut outlines without broken fan fills).
4. **Hole Nesting & Earcut Triangulation**: Compute signed 2D area of each loop; associate negative-area holes with their smallest enclosing positive-area outer loop via ray-casting parity, then triangulate with `earcutr` in 2D and lift back to 3D `f64` on $\Pi$.
5. **Dual Emission**: Output (a) `PocheCapMesh` (triangles with normal $+\mathbf{n}_{\pi}$ tagged with `BodyId` and material Poché override) and (b) `SectionCut` boundary `FeatureEdge`s (strictly loop boundaries, never internal Earcut diagonals).

#### Exact Anti-Z-Fighting Math (Zero Coplanar Flicker)
Coplanar flicker occurs when clipped wall triangles, Poché caps, and bold cut outlines occupy the exact same depth $z_{\text{ndc}}$. We separate the three layers deterministically:

| Layer | World-Space Normal Offset (mm) | GPU Polygon Offset | Clip-Space Z Bias (`Δz_ndc`) |
| :--- | :--- | :--- | :--- |
| **Clipped Body Surfaces** | `0.0 mm` (clipped at $\Pi$) | `glPolygonOffset(1.0, 2.0)` | `0.0` |
| **Watertight Poché Caps** | `-ε_poche * n_π` (`ε_poche = clamp(1e-4 * d_cam, 0.05, 0.5)`) | `glPolygonOffset(0.0, 0.0)` | `-1.0e-4` |
| **Section-Cut Ink Outlines** | `+2.0 * ε_poche * n_π` | N/A (extruded quads) | `-3.0e-4` |

This guarantees strict monotonic depth ordering (`Outline < Poché Cap < Body Surface`) across both orthographic plans (`1:50` to `1:2000`) and perspective cutaways.

---

### 1.7 Deterministic Headless Publication Renderer (2× SSAA PNG & Layered Vector SVG)

#### 2× SSAA Software Rasterizer (`headless/raster.rs`)
Designed for CI regression tests, CLI batch rendering (`mrarch render`), and server/container environments with **zero GPU or display dependency**:
- **Input**: `RenderScene`, `CameraState`, `NprStyleConfig`, `AlignedDims = snap_dims_to_64(w, h, CeilPad)`.
- **Pipeline**:
  1. Allocate `2W × 2H` linear-RGB framebuffer (`Vec<[f32; 4]>`) + `f32` Z-buffer, subdivided into `64×64` tiles processed in parallel via `rayon` (triangles binned to tiles in canonical `(BodyId, TriIdx)` order for bit-for-bit determinism).
  2. Render `2048×2048` software shadow depth buffer from `sun_dir`.
  3. Shade clipped surfaces and watertight Poché caps using the exact same Rust port of the 4 NPR style math functions.
  4. Rasterize classified `FeatureEdge`s with analytic SDF capsule anti-aliasing (`width * 2.0` at 2× grid) tested against the `2W × 2H` Z-buffer with `-3.0e-4` depth bias.
  5. Downsample `2W × 2H -> W × H` via 2×2 box/Tent filter in linear space, apply sRGB transfer, and encode deterministic PNG (`png` crate, fixed filter `Paeth`, zero metadata timestamps).

#### Depth-Tested Layered Vector SVG Exporter (`headless/svg.rs`)
Produces CAD/Illustrator/Figma-ready vector drawings with exact architectural layer semantics:

```xml
<svg xmlns="http://www.w3.org/2000/svg"
     width="297mm" height="210mm" viewBox="0 0 1024.00 768.00"
     data-mrarch-style="technical-pen" data-scale="1:100">
  <defs>
    <pattern id="poche-hatch" width="6" height="6" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
      <line x1="0" y1="0" x2="0" y2="6" stroke="#444444" stroke-width="0.6"/>
    </pattern>
  </defs>
  <g id="background"><!-- Paper rect + optional Blueprint mm grid --></g>
  <g id="shadow"><!-- Projected ground shadows & soft face washes --></g>
  <g id="surfaces"><!-- Visibility-sorted planar face fills --></g>
  <g id="poche-cut" fill-rule="evenodd"><!-- Watertight section-cut Poché polygons --></g>
  <g id="creases" fill="none" stroke-linecap="round" stroke-linejoin="round"><!-- Visible dihedral creases & seams --></g>
  <g id="silhouettes" fill="none" stroke-linecap="round" stroke-linejoin="round"><!-- Bold profile contours & section outlines --></g>
  <g id="annotations"><!-- Scale bar, north arrow, cut elevation labels, title metadata --></g>
</svg>
```

**Exact Hidden-Line Removal (HLR) & Size Control**:
1. Project all front-facing triangles into 2D screen space (`f64`) with per-triangle plane equation $z(x, y)$ and index into a `64×64` screen-space acceleration grid.
2. For each candidate `FeatureEdge` segment $\mathbf{e}(t), t \in [0, 1]$, fetch overlapping triangles whose $z_{\min} < z_{\text{edge,max}} - \varepsilon_z$.
3. Clip the 2D segment against each occluding triangle to obtain exact parameter intervals $[t_0, t_1]$ where the triangle plane is strictly closer than the edge; subtract these intervals from the visible set $\{[0, 1]\}$. (If hidden-line display is enabled, subtracted intervals emit into `<g id="creases" data-sub="hidden">` with `stroke-dasharray="4 3"`.)
4. **Polyline Chaining & Simplification**: Merge visible sub-segments sharing `(layer, stroke, width)` within `0.05 pt` endpoint tolerance into continuous `<path d="M...L..."/>` runs; simplify curved polyline chains via Ramer–Douglas–Peucker (`ε = 0.15 pt`) and format coordinates to `{:.2}`. This shrinks dense architectural roofs by **60–85%** while keeping crisp vector corners.

---

## 2. Native GPU Studio UI Architecture (`mrarch-app`)

### 2.1 Viewport-First Studio Layout

By default, **>= 82% of the window** is uncluttered architectural canvas. Chrome uses calm, low-chroma studio tones (`#F7F6F3` light / `#1C1D20` dark) so it never competes with Blueprint or Paper viewports.

```text
┌────────────────────────────────────────────────────────────────────────────────────────┐
│ [Mr.Arch]  Command: > wall 6000 3000 _  [End|Mid|Grid]  X:4200 Y:1850 Z:0 mm  [Sync ●] │ ← Top Rhino Command Bar
│            ├─ wall / 墙 (Create architectural wall)   [Quick: Box][Extrude][Cut][Undo] │   (autocomplete + feedback)
├──────┬─────────────────────────────────────────────────────────────────────────────────┤
│ [↖]  │                                              [ Pen | Vellum | Blueprint | Clay ]│ ← 4-Style NPR Pill
│ [╱]  │                                              [ Cut: Off | Z-Plan | Y-Sec ]      │ ← Live Section Cut
│ [▭]  │                                              [ ━━━●━━━━━━━━━━━ 1200 mm  ⇅ ]     │   Slider + Flip
│ [⇪]  │                                              [ PNG ]  [ SVG ]  [ DXF ]          │ ← 1-Click Export Bar
│ [✥]  │                                                                                 │
│ [↻]  │                     REAL-TIME 3D-TO-2D ("三渲二") GPU VIEWPORT                   │
│ [◎]  │                      (OpenGL 3.2 Core · HiDPI Retina · 60fps)                   │
│ [📏] │                                                                                 │
│ [✂]  │                                                                                 │
│ [✦]  │                                                                                 │
│      │          ┌──────────────────────────────────────────┐                           │
│ Tool │          │ 🎙 [V] Listening (中/EN) ▂▅▇▅▂  "加一面3米高玻璃幕墙" │     [ Axis: X ] │ ← Voice HUD + Axis Badge
│ Strip│          └──────────────────────────────────────────┘        [ VCB: 3600 mm ]   │ ← SketchUp VCB Box
├──────┴─────────────────────────────────────────────────────────────────────────────────┤
│ ▾ Parametric Node Graph (GH)   [Auto-Eval: ON]   [ + Add Node ]         [ Bake to BIM ]│ ← Collapsible GH Drawer
│   ┌──────────────┐      ╭───────────────╮      ┌───────────────┐                       │   (Toggle: `G`)
│   │ Bay Count: 6 ●──────┤ CurtainWall   ●──────┤ Preview Mesh  │                       │
│   │ Height: 3600 ●──────┤ (Parametric)  │      └───────────────┘                       │
│   └──────────────┘      ╰───────────────╯                                              │
└────────────────────────────────────────────────────────────────────────────────────────┘
```

### 2.2 Interaction & Architectural Ergonomics Spec

| UI Component | Shortcut / Trigger | Behavior & Precision Rules |
| :--- | :--- | :--- |
| **Top Rhino Command Bar** | Type any letter or `/` | Captures keystrokes automatically when no modal is open. Live bilingual autocomplete (`wall`/`墙`, `slab`/`楼板`, `push`/`推拉`, `section`/`剖切`). `Space` or `Enter` confirms (Rhino muscle memory). Shows single-line feedback banner (`✓ Created Wall #42 (6000×240×3000 mm)` or error with `[Undo]`). |
| **SketchUp Left Tool Strip** | `Space` `L` `R` `P` `M` `Q` `O` `T` `S` `A` | 44px logical width floating rail. Direct manipulation uses ray-plane + inference snapping (`End`, `Mid`, `Perp`, `OnFace`, `Axis`). |
| **VCB + Axis-Lock Badge** | Direct typing during drag; Arrow keys (`→ X`, `← Y`, `↑ Z`) | Bottom-right numeric readout accepts live typing without focus click: `3600`, `6000,4500`, `@1200,0,3000`, `45deg`. Axis-lock pill highlights `#E04F4F` (X), `#3FA35C` (Y), or `#3A86E8` (Z). |
| **NPR Style & Section Pill** | `1`–`4` (styles), `X` (toggle cut) | Switching among the 4 styles updates shader uniforms in `< 1 ms` with zero mesh rebuild. Section slider spans `[aabb.min - 500, aabb.max + 500] mm` with live Poché regeneration. |
| **1-Click Export Bar** | `PNG` / `SVG` / `DXF` | Dispatches job to background worker thread (`std::thread` / `rayon`) using an immutable `Arc<RenderScene>` snapshot so the 60fps viewport never hitches. Enforces `snap_dims_to_64` on PNG. |
| **Collapsible GH Drawer** | `G` (collapse/expand) | Resizable 0%–45% bottom canvas drawn via `egui::Painter`: typed colored cubic Bezier wires (`mm` Blue, `Curve` Amber, `Body` Emerald, `Vec` Purple), scrubbable inline sliders, topological dirty-flag eval, and **`Bake to BIM`** (emits one undoable `Op::Batch` to Carbon). |
| **Push-to-Talk Voice HUD** | Hold `V` (or toggle mic) | Dedicated `cpal` audio capture thread (16 kHz mono PCM) -> streaming STT -> intent parser -> command preview pill. Shows parsed `Command` before/at commit so architects verify dimensions (`6000 mm`) at a glance. |

---

### 2.3 Real-Time AI ↔ Human Live Sync (`--watch` & v0.2 Embedded MCP/WS Bridge)

#### v0.1: Atomic-Rename-Safe `--watch` Poller (`250 ms`)
When launched as `mrarch-app --watch studio_villa.mrarch.json` (or enabled via `[Sync ●]`):
1. **Path-Based Stat Polling (`250 ms`)**: A lightweight background thread polls `fs::metadata(&path)` for `(modified_time, file_len, unix_inode)`. Polling by path (never caching an open `File` handle) guarantees seamless detection when an AI agent or `mrarch-cli` performs an atomic write-temp-and-rename (`write(tmp) -> fsync -> rename(tmp, target)`).
2. **Torn-Write Retry & BLAKE3 Deduplication**: If JSON deserialization fails (e.g., non-atomic writer mid-flush), retry up to `3×` at `50 ms` intervals before displaying a non-blocking warning toast while keeping the last valid `Document` rendered. Compare `blake3::hash(bytes)` against `last_synced_hash` to skip no-op touches.
3. **Zero UI State Loss on Hot-Reload**:
   - **Preserved**: `CameraState` (eye, target, ortho/persp, zoom), `NprStyleConfig`, `SectionPlane`, `GhDrawerState`, active tool, command bar text, and `selected_ids ∩ new_doc.entity_ids()`.
   - **Updated**: Incremental `SceneUploadDelta` diffs `EntityId -> BodyRevision`, uploading only added/changed meshes and highlighting AI-touched entities with a `300 ms` cyan wireframe pulse.
4. **Conflict Safety**: If the human has uncommitted local edits (`local_dirty == true`) when an external change arrives, pause auto-overwrite and present a top-bar action chip: `External AI update detected — [Reload] [Keep Local] [Save As]`.

#### v0.2 Roadmap: Embedded Localhost MCP / WebSocket Bridge (60fps Co-Modeling)
- `mrarch-app` optionally opens an authenticated loopback socket (`127.0.0.1:<port>`, session descriptor in `~/.mrarch/sessions/<pid>.json` with `0600` permissions and random 256-bit bearer token).
- Agents submit typed Carbon `Op`s over MCP/WS directly into a `crossbeam_channel::Receiver<ExternalOp>`.
- The UI frame loop drains up to `16` ops per frame before `sync_scene`, achieving sub-16ms zero-disk-I/O collaborative modeling between human mouse gestures and AI agents.

---

## 3. Open-Source Packaging, Distribution & Community Ecosystem

### 3.1 macOS `.app` Bundle Specification (`Mr.Arch.app`)

```text
Mr.Arch.app/
└── Contents/
    ├── Info.plist
    ├── MacOS/
    │   ├── mrarch-app        # Universal binary (arm64 + x86_64 via lipo)
    │   └── mrarch            # Companion CLI / MCP server binary
    └── Resources/
        ├── AppIcon.icns      # Vector-derived Retina iconset
        ├── fonts/            # Inter, JetBrains Mono, Noto Sans SC subset
        └── styles/           # Default 4 NPR TOML style presets
```

**Required `Info.plist` Keys**:
```xml
<key>CFBundleIdentifier</key>          <string>org.mistarchitect.mrarch</string>
<key>CFBundleName</key>                <string>Mr.Arch</string>
<key>CFBundleDisplayName</key>         <string>Mr.Arch</string>
<key>LSMinimumSystemVersion</key>      <string>13.0</string>
<key>NSHighResolutionCapable</key>     <true/>
<key>NSSupportsAutomaticGraphicsSwitching</key> <true/>
<key>NSMicrophoneUsageDescription</key>
<string>Mr.Arch uses the microphone for Push-to-Talk (V) bilingual voice architectural modeling.</string>
<key>CFBundleDocumentTypes</key>
<array>
  <dict>
    <key>CFBundleTypeExtensions</key>  <array><string>mrarch.json</string><string>dxf</string></array>
    <key>CFBundleTypeName</key>        <string>Mr.Arch Architectural Document</string>
    <key>CFBundleTypeRole</key>        <string>Editor</string>
  </dict>
</array>
```

**Signing & Notarization Roadmap**:
- **v0.1 (OSS / Local Builds)**: `scripts/bundle-macos.sh` builds Universal binary and applies ad-hoc signature `codesign --force --deep --sign - --entitlements entitlements.plist Mr.Arch.app` (entitlement: `com.apple.security.device.audio-input`).
- **v0.2 (Public Releases)**: Apple Developer ID Application certificate + Hardened Runtime (`--options runtime`) + `xcrun notarytool submit --wait` + `xcrun stapler staple` packaged into a signed `.dmg` with `Applications` symlink and optional Homebrew cask (`brew install --cask mrarch`).

### 3.2 Cross-Platform Distribution (Windows & Linux)
- **Windows (`x86_64-pc-windows-msvc`)**: Native WGL OpenGL 3.2 Core via `eframe`; embed `PerMonitorV2` DPI manifest; distribute portable `.zip` and `.msi` (`cargo-wix`).
- **Linux (`x86_64-unknown-linux-gnu`)**: Wayland + X11 via `eframe`; distribute `.AppImage`, `.deb`, and a root `flake.nix`. Headless CLI (`mrarch`) compiles with `--no-default-features` and zero `libGL`/`X11` runtime dependencies.

### 3.3 GitHub Actions CI/CD Matrix

```yaml
# .github/workflows/ci.yml (conceptual blueprint)
strategy:
  fail-fast: false
  matrix:
    os: [ubuntu-latest, macos-14, windows-latest]
steps:
  - run: cargo fmt --all -- --check
  - run: cargo clippy --workspace --all-targets -- -D warnings
  - run: cargo test --workspace --locked
  - run: ./scripts/check-hygiene.sh   # SPDX headers, forbidden naming check, cargo-deny
```

- **Automated Release Pipeline (`v*` tags)**: Builds macOS `.dmg`, Windows `.zip`/`.msi`, Linux `.AppImage`, generates `SHA256SUMS.txt`, and publishes crates in topological order (`mrarch-geom` -> `mrarch-doc` -> `mrarch-render` -> `mrarch-cli` -> `mrarch-app`).

### 3.4 Contributor Plugin Architecture & Dual-License Hygiene

1. **Custom NPR Style Packs (Zero-Code TOML)**: Users drop `~/.mrarch/styles/*.toml` defining hex palettes, lineweight tiers (`mm`), overshoot, grain, and hatch patterns; `mrarch-app` discovers and hot-loads them into the style switcher.
2. **Custom GH Nodes**: v0.1 exposes a clean Rust `ParametricNode` trait registered via `NodeRegistry`; v0.2 adds sandboxed **WebAssembly (`wasmtime` + WIT)** node plugins so community parametric packs run cross-platform without unsafe native dynamic libraries.
3. **Custom MCP Tools**: Declarative JSON-schema tool adapters routing external MCP calls through Carbon's `CommandExecutor` so every community tool automatically inherits undo/redo, BIM validation, and live viewport updates.
4. **License & Showcase Hygiene**:
   - Every source file carries `// SPDX-License-Identifier: MIT OR Apache-2.0`.
   - `cargo-deny` (`deny.toml`) forbids copyleft (`GPL`/`AGPL`) transitive dependencies and checks RustSec advisories.
   - **Deterministic `docs/showcase/` Workflow**: `scripts/generate-showcase.sh` runs `mrarch render` headlessly on canonical sample scenes (`courtyard_villa.mrarch.json`, `cantilever_pavilion.mrarch.json`) across all 4 NPR styles at `1024×768` and `768×768` (verified `% 64 == 0`), plus layered SVGs and DXFs, keeping README visuals permanently in sync with the engine.

---

## 4. Compact Integration Seams (Astra 6.3 & Carbon)

To keep parallel development across teams conflict-free, `mrarch-render` and `mrarch-app` consume **read-only geometry snapshots** from Astra 6.3 and submit **typed commands** to Carbon:

```text
  [mrarch-geom (Astra 6.3)] ──(BodyMesh, FacePolygon, FeatureEdge)──▶ [mrarch-render (Neon)]
             ▲                                                                  │
             │ tessellate / eval                                    pick_entity() / FrameStats
             │                                                                  ▼
  [mrarch-doc / cmd (Carbon)] ◀──(Command / Op::Batch / VoiceOp)───── [mrarch-app (Neon)]
             │                                                                  ▲
             └──────────────(DocumentRevision + dirty EntityIds)────────────────┘
```

1. **Seam with Astra 6.3 (`mrarch-geom`)**:
   - `BodyMesh`: `vertices_mm: Vec<[f64; 3]>`, `normals: Vec<[f32; 3]>`, `indices: Vec<u32>`, `aabb_mm: Aabb64`, `is_closed_solid: bool`.
   - `FacePolygon`: `face_id`, `outer_mm: Vec<[f64; 3]>`, `holes_mm: Vec<Vec<[f64; 3]>>`, `normal: [f64; 3]`, `material_id` (used directly by SVG `<g id="surfaces">` to emit clean architectural polygons instead of triangulated shards!).
   - `FeatureEdge`: `a_mm: [f64; 3]`, `b_mm: [f64; 3]`, `kind: EdgeKind`, `adj_normals: ([f32; 3], [f32; 3])`. Storing both adjacent face normals lets `mrarch-render` compute real-time camera-dependent silhouettes (`dot(n0, V) * dot(n1, V) <= 0`) at 60fps without re-invoking the B-Rep kernel.
2. **Seam with Carbon (`mrarch-doc` / `mrarch-cmd`)**:
   - `mrarch-app` **never mutates `Document` directly**; every mouse tool, VCB commit, GH `Bake to BIM`, and Voice transcript dispatches a typed `Command` / `Op` to `CommandExecutor`, guaranteeing uniform undo/redo, JSON serialization, and MCP parity.
   - Carbon exposes `doc.revision() -> u64` and `doc.dirty_entities_since(rev) -> Vec<EntityId>`, enabling `< 0.5 ms` incremental GPU updates during `--watch` reloads and GH slider scrubs.

---

## 5. Failure Modes, Edge Cases & Concrete Test Matrix

### 5.1 Critical Failure Modes & Mitigations

| Failure Mode | Root Cause | Concrete Mitigation |
| :--- | :--- | :--- |
| **macOS OpenGL 3.2 Black Screen / `GL_INVALID_VALUE`** | Missing VAO, `glLineWidth > 1.0`, or GLSL 330 `layout(location=0)` on fragment output. | Mandatory VAO wrapper type; all lines rendered as instanced quads; explicit `bind_frag_data_location` before link; debug build asserts `gl.get_error() == NO_ERROR` after every pass. |
| **NaN / Singular Camera Matrix** | `eye == target`, top-down Plan View parallel to Z-up (`|dot(dir, Z)| -> 1`), or `near <= 0`. | Clamp `|target - eye| >= 1.0 mm`; auto-switch camera `up` to `+Y` when `|dot(view_dir, Z)| > 0.999`; clamp `near = max(scene_radius * 1e-4, 10.0)` mm; validate `mat.is_finite()` before upload. |
| **Zero-Area / Degenerate Clipped Triangles & Open Shells** | Section plane grazing a wall face (`|s| < 1e-5 mm`) or non-manifold imported mesh failing loop closure. | Half-open plane classification + `1e-3 mm` quantized welding; drop degenerate triangles (`area < 1e-6 mm²`); if a body's cut loops do not close, emit `SectionCut` outline edges cleanly and flag `PocheSkipped(EntityId)` without panicking. |
| **Z-Fighting on Poché Caps** | Coplanar depth collision between clipped wall, Poché fill, and bold outline. | Deterministic 3-layer separation: `glPolygonOffset(1.0, 2.0)` on bodies, `-ε_poche` normal bias on caps, `-3.0e-4` NDC depth bias on outlines. |
| **SVG File Size Blowup on Curved Meshes** | Dense curved tessellations (50k+ edges) emitting individual `<line>` tags. | Emit only `HardCrease (> 28°)` + view-dependent `Silhouette` edges; chain visible segments into `<path>` polylines; RDP simplify (`0.15 pt`); format `{:.2}`; warn if path count > `25,000`. |
| **Headless CI Without GPU Context** | `ubuntu-latest` CI has no display or OpenGL 3.2 hardware context. | Split `mrarch-render` GPU tests behind `#[cfg(feature = "gpu-smoke")]`; run full 2× SSAA raster PNG, 64px alignment, Poché geometry, SVG HLR, and `mrarch-app` state-machine (`egui_kittest`) tests 100% headless on CPU. |

### 5.2 Concrete Verification & Test Matrix

| Test ID | Crate | Verification Target | Environment | Pass Criteria |
| :--- | :--- | :--- | :--- | :--- |
| `T-DIM-01` | `mrarch-render` | `snap_dims_to_64` across edge inputs (`1×1`, `1000×700`, `1024×768`, `9999×9999`) | Headless CI | `w % 64 == 0 && h % 64 == 0`, `64 <= w,h <= 8192`, `CeilPad` never crops scene bbox. |
| `T-CAM-02` | `mrarch-render` | Singular camera inputs (`eye == target`, straight-down Plan View, 10 km site offset) | Headless CI | Zero `NaN`/`Inf` in `view_proj`; floating-origin jitter `< 0.01 mm` at `50 km`. |
| `T-SEC-03` | `mrarch-render` | Watertight Poché clipping on hollow box (outer + hole), grazing plane, open shell | Headless CI | Exact analytic cut area within `0.01 mm²`; zero panics on open shell; no internal Earcut edges in `SectionCut`. |
| `T-PNG-04` | `mrarch-render` | Deterministic 2× SSAA PNG across all 4 NPR styles (`768×768`) | Headless CI | Bit-identical SHA-256 across repeated runs; PNG header dims `% 64 == 0`; visual golden RMSE `< 1.5/255`. |
| `T-SVG-05` | `mrarch-render` | Layered SVG HLR on overlapping walls + curved cylinder | Headless CI | Valid XML; exact 7 `<g id="...">` layers in back-to-front order; occluded back edges stripped; file size `< 250 KB` on 10k-tri curved pavilion. |
| `T-UI-06` | `mrarch-app` | Rhino command bar, VCB parsing (`3600`, `6000,4500`, `@100,0,0`), GH `Bake to BIM` | Headless CI (`egui_kittest`) | Correct `Command` / `Op::Batch` emitted; undo restores exact prior `DocumentRevision`. |
| `T-SYNC-07` | `mrarch-app` | `--watch` atomic rename reload + torn-write retry + local dirty conflict guard | Headless CI | Camera & NPR style unchanged after 20 atomic reloads; dirty local edits never silently overwritten. |
| `T-GL-08` | `mrarch-render` | macOS Apple Silicon OpenGL 3.2 Core shader compile + 5-pass render + zero `glGetError` | macOS-14 Runner / Local | All GLSL 150 shaders compile & link cleanly; zero `GL_INVALID_*` errors; HiDPI 2× frame < `16.6 ms`. |

---

*Submitted by **Neon** for Mr.Arch (`Projects · 2026.10`) Round 1 Architecture Competition — **岚·建筑设计 (Mist Architect)** & **Mr.Arch Contributors**.*
