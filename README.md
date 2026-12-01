# blunder

An **LLM-first, zero-dependency 3D modeling toolchain** in pure Rust.

Agents hand-author game-ready 3D assets in the plaintext `.blu` DSL, then validate topology and shading, render diagnostic contact sheets with exact ID-buffer visual picking, and export deterministic glTF 2.0 (`.glb` / `.gltf` + `.bin`).

## Showcase: ORION-IX Heavy Asteroid Mining Ship

Hand-authored entirely in [`examples/mining_ship/mining_ship.blu`](examples/mining_ship/mining_ship.blu) with **zero shape primitives**, **zero external Rust crates**, and **zero validation errors** — `46,220` evaluated triangles (`342 KB` deterministic `.glb`, `10.3m × 7.7m × 17.1m`, `production` hero tier):

![ORION-IX Reference vs Blunder Model](examples/mining_ship/compare_side_by_side.png)

| Front 3/4 Hero (`ref_hero`) | Rear 3/4 Hero (`rear_hero`) |
|---|---|
| ![Front 3/4 Hero](examples/mining_ship/mining_ship_hero.png) | ![Rear 3/4 Hero](examples/mining_ship/mining_ship_rear_iso.png) |

| Studio Matcap Shading Review | Silhouette Match Overlay |
|---|---|
| ![Matcap Shading](examples/mining_ship/mining_ship_matcap.png) | ![Silhouette Match](examples/mining_ship/compare_silhouette.png) |

<details>
<summary>4-View Orthographic & Isometric Contact Sheet + Wireframe</summary>

![4-View Contact Sheet](examples/mining_ship/mining_ship_sheet.png)
![Shaded Wireframe](examples/mining_ship/mining_ship_wire.png)

</details>

## Key Features

- **Zero external crates:** Rust stable (`std` only) — custom `.blu` parser, polygon mesh kernel, Catmull-Clark subdivision with creases, FFD lattice (`linear` & clamped `bspline`), weighted normals, CPU software rasterizer, exact 2D EDT label placement + bitmap font, pure-Rust PNG encoder & RFC 1951 decoder, JSON codec, SHA-256, and glTF 2.0 / GLB serializer.
- **No shape primitives:** Geometry is always authored explicitly (vertices/faces or authored profiles/paths); operations refine and reuse authored geometry.
- **Visual selection (`render --labels` → `pick` → `.blu`):** Exact 24-bit ID buffer, 2D Euclidean distance transform label placement strictly on visible pixels, face-corner notation (`f4.e1`), Levenshtein typo suggestions, and `--confirm` highlight renders.
- **First-class shading:** Hard/smooth edge overrides, auto-smooth, and Blender-style weighted normals (`area`, `angle`, `area_angle`) with `strong`/`medium`/`weak` face strength.
- **Deterministic:** Identical `.blu` input produces byte-identical `.glb`, `.png`, and `.json` output.

## Quick Start

```bash
cargo build --release

# Validate cage & evaluated mesh
./target/release/blunder check examples/crate/crate.blu

# Inspect topology, bounds, genus, and fidelity tier budget
./target/release/blunder info examples/mug/mug.blu

# Render multi-view contact sheets, matcap shading reviews, or labeled views
./target/release/blunder render examples/vehicle/vehicle.blu -o sheet.png --views front,right,top,iso --floor-grid
./target/release/blunder render examples/crate/crate.blu -o labeled.png --view iso --labels

# Translate a render label into a stable DSL reference with confirmation image
./target/release/blunder pick examples/crate/crate.blu --sidecar labeled.meta.json --label f1.e0 --mode loop --confirm confirm.png

# Export deterministic glTF 2.0 binary
./target/release/blunder build examples/vehicle/vehicle.blu -o vehicle.glb
```

## Documentation

- [docs/DSL.md](docs/DSL.md) — Complete `.blu` language & operation reference
- [docs/CLI.md](docs/CLI.md) — Complete CLI subcommand, flag, diagnostic, and sidecar reference
- [SKILL.md](SKILL.md) — Companion LLM authoring skill (mandatory workflow, quality checklist, and anti-laziness rules)

## Example Assets

| Asset | Workflow | Renders |
|---|---|---|
| [ORION-IX Mining Spaceship](examples/mining_ship/mining_ship.blu) | Reference-driven `production` hero spaceship: faceted cockpit + guard grille, RMF-swept S-bend hydraulic pipe bundles & chin cables, twin hydraulic drill arms, 20-blade louvered radiator & 3-bay cargo pods, quad stacked thrusters, twin-barrel dorsal turret, armored landing gear (`46,220` tris) | [Hero](examples/mining_ship/mining_ship_hero.png) · [Rear 3/4](examples/mining_ship/mining_ship_rear_iso.png) · [Side-by-Side](examples/mining_ship/compare_side_by_side.png) · [Sheet](examples/mining_ship/mining_ship_sheet.png) · [Matcap](examples/mining_ship/mining_ship_matcap.png) · [Wireframe](examples/mining_ship/mining_ship_wire.png) |
| [Sci-Fi Crate](examples/crate/crate.blu) | Hard-surface bevels + weighted normals (`3,484` tris) | [Sheet](examples/crate/crate_sheet.png) · [Weighted vs. Smooth](examples/crate/weighted_vs_smooth.png) |
| [Ceramic Mug](examples/mug/mug.blu) | 100% quad **genus-1** cage + Catmull-Clark + creases (`3,776` tris) | [Sheet](examples/mug/mug_sheet.png) · [Cage + Eval](examples/mug/mug_cage_eval.png) |
| [Utility Cart](examples/cart/cart.blu) | Multi-submesh, mirror, 4 instanced wheels, `open` cargo tray (`4,740` tris) | [Sheet](examples/cart/cart_sheet.png) · [Wireframe](examples/cart/cart_wire.png) |
| [Armored Scout Rover](examples/vehicle/vehicle.blu) | Reference-driven hard-surface hero vehicle (`21,134` tris) | [Sheet](examples/vehicle/vehicle_sheet.png) · [Side-by-Side](examples/vehicle/compare_side_by_side.png) · [Silhouette](examples/vehicle/compare_silhouette.png) |
