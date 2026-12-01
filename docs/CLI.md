# `blunder` CLI Reference

Every subcommand supports concise human/agent-readable text output by default and `--json` for structured machine output.

**Stable Exit Codes:**
- `0` — Success (zero errors; warnings may still be present)
- `1` — Validation error, evaluation error, export error, or failed `pick`
- `2` — Parse error or CLI usage error

---

## 1. `blunder build`

Compiles a `.blu` file to glTF 2.0 (`.glb` default, or `.gltf` + `.bin`). Refuses to export if `check` finds errors unless `--allow-invalid` is passed.

```bash
blunder build <file.blu> [-o out.glb] [--format glb|gltf] [--fidelity <tier>] [--allow-invalid] [--json]
```

- `-o, --out <path>` — Output `.glb` or `.gltf` path (defaults to `<file>.glb` or `<file>.gltf`).
- `--format glb|gltf` — Binary GLB (default) or separate `.gltf` + `.bin`.
- `--fidelity <tier>` — Override fidelity tier (`low-poly`, `mid`, `production`, `high`).
- `--allow-invalid` — Export even if validation errors exist.
- `--json` — Emit JSON summary (`output`, `geometry_hash`, `total_tris`, `errors`, `warnings`).

---

## 2. `blunder check`

Validates **both the cage and the evaluated mesh**. Every finding includes severity, stable code (`E0xx`/`W0xx`), slug, stage, submesh, element IDs, source span/operation, detail, and hint.

```bash
blunder check <file.blu> [--fidelity <tier>] [--coincident-tol <m>] [--non-planar-deg <deg>] \
  [--sliver-angle <deg>] [--faceting-deg <deg>] [--shading-dev-deg <deg>] \
  [--no-self-intersections] [--json]
```

**Error Codes:**
- `E001 non_manifold_edge` — Edge shared by > 2 faces
- `E002 non_manifold_vertex` — Pinch vertex connecting > 1 face umbrella
- `E006 duplicate_face_id`, `E007 undefined_id`, `E008 duplicate_vertex_id`, `E009 undefined_material`, `E010 undefined_submesh`
- `E012 boundary_edge` — Boundary loop(s) in a `closed` submesh or disallowed boundaries in an `open` submesh
- `E013 inconsistent_winding` — Neighboring faces traverse a shared edge in the same direction
- `E014 inverted_volume` — Negative signed volume in a `closed` submesh
- `E015 degenerate_face` — Zero-area face or repeated vertices
- `E016 duplicate_face` — Two faces with identical vertex sets
- `E017 self_folding_quad` — Bowtie / self-folding quad
- `E020 operation_failed`, `E024 bevel_overlap`, `E025 lattice_error`

**Warning Codes (all thresholds configurable):**
- `W001 coincident_vertices` (`--coincident-tol`, default `1e-4` m)
- `W002 t_junction`
- `W003 non_planar_quad` (`--non-planar-deg`, default `5.0°`)
- `W004 sliver_face` (`--sliver-angle`, default `5.0°`)
- `W005 unused_vertex`
- `W006 self_intersection` (BVH triangle-triangle intersection; disable via `--no-self-intersections`)
- `W031 faceting` (smooth dihedral angle > tier limit, or `--faceting-deg`)
- `W032 razor_sharp_edge` (unbeveled hard edge at `production`/`high` tier)
- `W033 shading_artifact` (large planar face corner normal deviation > `--shading-dev-deg`, default `12.0°`)
- `W034 subdiv_cage_topology` (triangles or irregular poles in curved regions of a subdivided cage)
- `W035 subdiv_crease_unsupported` (dart crease terminating abruptly in a subdivided cage)

---

## 3. `blunder render`

Renders diagnostic PNGs using the zero-dependency software rasterizer and always writes a matching JSON sidecar (`<out>.meta.json`).

```bash
blunder render <file.blu> -o out.png [options]
```

**Camera & Layout:**
- `--view, --views <list>` — Comma-separated view presets (`front`, `back`, `left`, `right`, `top`, `bottom`, `iso`, `iso_back`). Multiple views produce a labeled multi-view grid with per-cell cameras in the sidecar.
- `--yaw <deg>`, `--pitch <deg>`, `--distance <m>`, `--target x,y,z`, `--fov <deg>`, `--offset dx,dy`
- `--ortho` / `--perspective`
- `--camera <name>` — Load saved camera preset (from `<file>.cameras.json` or `.blu` `camera` block).
- `--save-camera <name>` — Save the resolved primary camera to `<file>.cameras.json`.
- `--width <px>`, `--height <px>`, `--size WxH` (per-cell resolution, default `800x600`).

**Display Modes (`--mode <mode>`):**
- `shaded` (default), `wireframe`, `shaded+wireframe`, `silhouette`, `matcap`, `normals`, `orientation`, `submesh`, `face_colors`, `cage`, `cage+eval`, `falloff`, `issues`

**Overlays & Filters:**
- `--labels` — Draw render-local face aliases (`f1`, `f2`, ...) placed via 2D EDT strictly on visible pixels, with LOD corner numbers/markers (`--max-labels <n>`, default `60`).
- `--id-buffer <out.png>` — Write exact 24-bit RGB ID buffer PNG (no AA, no lighting).
- `--only <sub1,sub2>`, `--hide <sub1,sub2>`, `--focus <sub1,sub2>` (focused shaded, rest faded wireframe).
- `--show-lattice <name>` — Overlay lattice cage and `[u,v,w]` point labels.
- `--falloff-op <op_id>` — Render proportional-edit weight heatmap for `<op_id>`.
- `--floor-grid`, `--axis-gizmo` / `--no-axis-gizmo`, `--pixel-grid`, `--normal-needles`
- `--aa 1|2` (SSAA factor, default `2`), `--bg r,g,b`

**Reference Comparison:**
- `--reference <ref.png>` — 8-bit non-interlaced PNG reference image (RGB/RGBA/Grayscale).
- `--compare side-by-side|overlay|silhouette`
- `--overlay-opacity <0..1>` (default `0.5`)

---

## 4. `blunder pick`

Translates render aliases, pixel coordinates, regions, or 3D rays into canonical stable DSL references, with optional visual confirmation.

```bash
blunder pick <file.blu> --sidecar <render.meta.json> [query] [options]
```

**Query (choose one):**
- `--label <alias>` — **Primary path.** Face-corner notation (`f3`, `f3.v2`, `f3.e1`). Validated against `visible_aliases`; misread aliases return an error with Levenshtein-nearest visible suggestions.
- `--pixel x,y` — Fallback for faces too small to be labeled (uses exact ID buffer).
- `--rect x0,y0,x1,y1` — All visible faces inside pixel rectangle.
- `--lasso x0,y0;x1,y1;x2,y2` — All visible faces inside pixel polygon.
- `--origin x,y,z --dir dx,dy,dz` — Free 3D raycast (sidecar optional).

**Options:**
- `--mode face|edge|vertex|loop|ring|through`
- `--cell <name_or_index>` — Select cell in a multi-view sidecar.
- `--radius <px>` — Screen-space tolerance radius for pixel picks (default `12`).
- `--only <submeshes>`, `--hide <submeshes>`
- `--confirm <out.png>` — Write a confirmation render highlighting the resolved element(s) and expanded loop/ring.
- `--json`

---

## 5. `blunder info`

Prints cage and evaluated statistics per submesh and asset totals, plus budget checks against a fidelity tier.

```bash
blunder info <file.blu> [--fidelity low-poly|mid|production|high] [--json]
```

Reports: vertex/tri/quad/triangulated-tri counts, bounds (min/max/size/center), surface area, volume (closed submeshes), boundary loops, genus, quad ratio, poles, edge-length min/mean/max, hard edge count, crease count, and fidelity budget verdict (`ok`, `under_budget`, `over_budget`).

---

## 6. `blunder expand`

Evaluates the non-destructive stack (full or up to `--until <op_id>`) and emits clean, explicit `.blu` geometry.

```bash
blunder expand <file.blu> [--until <op_id>] [-o out.blu] [--json]
```
