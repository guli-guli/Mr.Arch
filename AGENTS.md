# Mr.Arch Repository Guidelines

Welcome to **Mr.Arch** (`Projects · 2026.10`) — an open-source, AI-native architectural modeling studio written in Rust.

## Core Engineering Rules

1. **Brand Naming Rule**:
   - Only use **「岚」**, **「岚·建筑设计」**, **`Mist Architect`**, or **`Mr.Arch Contributors`**.
   - Never use the abbreviated three-character Chinese form consisting of `岚` followed by the two characters for "architecture" (`建` + `筑`).
2. **Coordinate System & Units**:
   - Right-handed **Z-up**, double-precision **`f64`**, internal canonical unit **millimeters (`mm`)**.
   - Never introduce single-precision truncation in geometric storage or DXF/BIM calculations.
3. **Rendered Image Dimensions**:
   - Every generated or processed PNG image must have both **width and height as exact integer multiples of 64 pixels** (e.g., `1024×768`, `768×768`).
4. **Toolchain & Quality Gates**:
   - Prepend `export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"` in shell environments where `cargo` is not on the default PATH.
   - Before merging any code change:
     - `cargo fmt --all -- --check`
     - `cargo clippy --workspace --all-targets -- -D warnings`
     - `cargo test --workspace --locked`
5. **Parallel Development Hygiene**:
   - Respect crate ownership boundaries during parallel feature branches.
   - Use isolated `CARGO_TARGET_DIR` paths when compiling concurrently.
   - Never commit `target/`, `.DS_Store`, secrets, or build zips.
6. **License**:
   - Dual-licensed under **MIT OR Apache-2.0**.
