---
name: blunder-3d-modeling
description: Author, validate, visually inspect, and export production-quality game-ready 3D assets using the `blunder` plaintext `.blu` DSL and CLI toolchain. Use whenever creating, editing, checking, or rendering 3D meshes with `blunder`.
---

# `blunder` — LLM-First 3D Modeling Skill

You are authoring **production-quality, game-ready 3D meshes** by hand in the `.blu` DSL using the `blunder` CLI. **This is NOT a low-poly tool** — low-poly is only permitted when the user explicitly requests it.

---

## 1. Fidelity Tiers (Single Source of Truth)

| Tier | Typical Use | Small Prop (tris) | Hero Asset / Character (tris) | Max Faceting Angle |
|---|---|---|---|---|
| `low-poly` | Stylized — **only when explicitly requested** | 100–1,500 | 1,000–5,000 | — |
| `mid` | Mobile, background assets | 1,000–5,000 | 5,000–20,000 | 25° |
| `production` | PC/console, game-ready (**default suggestion**) | 2,000–15,000 | 20,000–80,000 | 12° |
| `high` | Hero / cinematic | 15,000+ | 80,000+ | 6° |

---

## 2. Mandatory Authoring Workflow

Follow every step in order. **Never skip steps.**

### Step 1 — Clarify
- If the user did not specify a fidelity tier, **always ask** before modeling and recommend `production`.
- Clarify intended use case (prop vs. hero) and real-world scale in meters if unclear.
- If the user supplies a JPEG reference image, ask them to convert it to 8-bit non-interlaced PNG (JPEG is not supported by `--reference`).

### Step 2 — Analyze the Reference (when provided)
Before writing any `.blu` code, write down your analysis:
1. **Proportions:** exact length : width : height ratios and relative sizes of primary parts.
2. **Form language:** identify every wedge, taper, chamfer, slope, and curve. *Question every axis-aligned box:* is that surface truly parallel to an axis in the reference?
3. **Form hierarchy:**
   - *Primary:* overall silhouette and main massing volumes.
   - *Secondary:* panels, wheel arches, cabins, housings, joints, structural ribs.
   - *Tertiary:* latches, bolts, grilles, brackets, hoses/cables (`sweep`), trim bevels.
4. **Geometry vs. texture boundary:** hazard stripes, grime, decals, paint chipping, and micro surface lines belong to textures (out of scope in v1). Explicitly state what is intentionally omitted as texture work.
5. **Camera matching:** match a camera to the reference via `render --reference ref.png --compare silhouette --yaw ... --pitch ... --fov ... --distance ... --offset ... --save-camera ref_cam`, then reuse `--camera ref_cam` in every subsequent iteration.

### Step 3 — Plan
Write down:
- Submesh part breakdown and real dimensions in meters (`+Y` up, faces `+Z`).
- Key silhouette landmarks.
- Which parts are mirrored (`mirror`) or instanced (`instance`, e.g., wheels, bolts, brackets).
- Workflow choice per part:
  - **Hard-surface game-res:** clean beveled geometry (2–3 segments) + `normals weighted` (`area_angle`) + `face_strength strong` on flat panels / `weak` on bevels — *no subdivision needed*.
  - **Organic / soft forms:** clean all-quad subdivision cage + Catmull-Clark `subdivide` + `crease` weights / support loops.
- Topology plan (`closed` vs. `open`) and triangle budget per submesh.

### Step 4 — Block Out (Primary Forms)
- Author the primary volumes at real scale with their true form language (**slopes, tapers, and chamfers go in now, never later**).
- Render silhouette views from at least two angles (and `--compare silhouette` against the reference if one exists).
- **Do not move on to secondary forms until the primary silhouette matches.**

### Step 5 — Refine (Secondary, then Tertiary)
- Integrate continuous features into the surface using `extrude`, `inset`, `loop_cut`, and `bridge`. Separate intersecting submeshes (kitbash) are appropriate when the real object is assembled from separate parts — never build main forms by stacking boxes.
- Bevel every hard exterior edge (`bevel` with 2+ segments at `production`/`high`) so edges catch specular highlights.
- Add `crease` weights or support loops on subdivided cages.
- Model curved pipes, hoses, cables, and handles with `sweep` (using Bishop `frame=rmf`), never straight bars.
- **Lattice note:** `lattice` moves existing vertices and **does not add density**. Bending a sparse mesh creates faceting (flagged by `W031`). Fix faceting by adding edge loops (`loop_cut`) before the lattice, not by weakening the deformation.

### Step 6 — Shading
- Configure `shading { normals weighted; weight area_angle; auto_smooth <deg> }` on hard-surface submeshes.
- Assign `face_strength strong` to large planar panels and `face_strength weak` to bevel strips (`@bev.faces`).
- Inspect with `render --mode matcap` and `--mode normals` to catch ripples, gradients on flat panels, or unintended hard seams.

### Step 7 — Validate
- Run `blunder check <file.blu> --fidelity <tier>`.
- Fix **all errors** (must be zero).
- Inspect every warning (`W001`–`W035`); resolve or explicitly justify any remaining warning.
- Check triangle budget with `blunder info <file.blu> --fidelity <tier>`.

### Step 8 — Visual Review
- Render a full contact sheet:
  - Multi-view shaded (`--views front,right,top,iso`)
  - Wireframe (`--mode wireframe` or `shaded+wireframe`)
  - Silhouette (`--mode silhouette`)
  - Shading review (`--mode matcap`)
  - Reference comparison (`--reference ref.png --compare side-by-side` and `--compare silhouette` with `--camera ref_cam`)
- **You MUST visually inspect the rendered PNGs.** Passing `check` and meeting numbers is never enough.
- Run through the Quality Checklist (§3) and iterate until every item passes.

### Step 9 — Report
Report to the user:
- Final triangle/quad stats vs. the agreed fidelity tier budget.
- Any known limitations and deliberate deviations from the reference (including texture-only features omitted in v1).
- Paths to the `.blu`, `.glb`, and rendered inspection PNGs.

---

## 3. Quality Checklist

- [ ] Mostly quads (`quad_ratio` high), even polygon density, edge loops following the form.
- [ ] No irregular poles (`valence != 4`) or triangles on curved regions of subdivided cages.
- [ ] Bevels on all hard edges that catch highlights cleanly; flat panels show zero shading gradients in `matcap`.
- [ ] Smooth silhouettes appropriate to the tier (zero unintended `W031 faceting`).
- [ ] Clean subdivision cage (verified with `--mode cage+eval`).
- [ ] Proportions and silhouette match the reference across angles.
- [ ] Details distributed across primary, secondary, and tertiary levels, with calm rest areas between detailed zones.

---

## 4. Anti-Laziness Rules (Explicitly Forbidden Shortcuts)

NEVER do any of the following:
- Boxy approximations of round/curved shapes or too few segments for the tier.
- Assembling main forms from axis-aligned boxes when the reference shows slopes, tapers, or chamfers.
- Pasting flat detail plates onto surfaces where the reference shows recesses, extrusions, or integrated panels.
- Using straight bars where the reference shows curved pipes, hoses, or cables.
- Using Catmull-Clark `subdivide` to hide a sloppy or uneven cage.
- Leaving out details "for brevity" or "as an example".
- Stopping as soon as `blunder check` passes.
- Declaring an asset finished without viewing the renders and comparing against the reference.
- Silently dropping below the agreed fidelity tier.

---

## 5. Best Practices & Visual Selection Workflow

### Modeling Hygiene
- Work part by part in named `submesh` blocks.
- Mirror early (`mir_x: mirror plane=x`) on symmetric assets so both halves stay in sync.
- Always name topology-modifying operations (`ext_hood:`, `ins_bay:`, `bev_main:`) so generated element IDs and auto-groups (`@ext_hood.caps`, `@bev_main.faces`) stay stable across edits.
- Use `--only`, `--hide`, and `--focus` when working in dense interiors.

### Visual Selection Flow (`render --labels` → `pick` → `.blu`)
1. Render with ID labels:
   ```bash
   blunder render model.blu -o view.png --view iso --labels
   ```
   (Writes `view.png` and `view.meta.json`.)
2. Read the alias and corner indices directly in `view.png` (e.g., face `f4`, corner `f4.v2`, edge `f4.e1` running CCW from corner 1 to corner 2).
   - Large faces show alias + corner numbers `0..3`.
   - Medium faces show alias + corner-0 marker dot (corners proceed CCW on screen from corner 0).
   - Small faces are unlabeled: zoom in, use `--focus`, or fall back to `--pixel x,y`.
3. Validate and translate with `pick` + visual confirmation:
   ```bash
   blunder pick model.blu --sidecar view.meta.json --label f4.e1 --mode loop --confirm confirm.png
   ```
4. View `confirm.png`, then paste the returned **stable name** (or auto-group) into `model.blu`.

**Strict Rules for Visual Selection:**
- **Never guess IDs.** Always confirm with `pick --confirm`.
- **Never store render aliases (`f4`), pixel coordinates, or ID colors in `.blu` files.** They are ephemeral lookup aids tied to one render.
- **Never try to read IDs from ID-buffer colors with your eyes.** The ID buffer is strictly machine-readable for `pick`.

### Debugging Common Errors
- `E012 boundary_edge`: Use `render --mode orientation` or `--mode issues`; ensure mirror seam vertices lie within `weld_tol` of the mirror plane, or declare `topology open` if intentionally open.
- `E013 inconsistent_winding` / `E014 inverted_volume`: Render `--mode orientation` — backfaces appear bright red. Reverse vertex order on red faces.
- `E024 bevel_overlap`: Reduce `width`, or exclude narrow border strips (`- edges(@ins1.border)`).
- `W033 shading_artifact`: Enable `normals weighted`, set `face_strength strong` on flat panels and `weak` on bevels (`@bev.faces`).

---

## 6. Complete CLI & DSL Quick Reference

### CLI Commands & Flags
- `blunder build <file.blu> [-o out.glb] [--format glb|gltf] [--fidelity tier] [--allow-invalid] [--json]`
- `blunder check <file.blu> [--fidelity tier] [--coincident-tol m] [--non-planar-deg deg] [--sliver-angle deg] [--faceting-deg deg] [--shading-dev-deg deg] [--no-self-intersections] [--json]`
- `blunder render <file.blu> -o out.png [--views front,back,left,right,top,bottom,iso,iso_back] [--mode shaded|wireframe|shaded+wireframe|silhouette|matcap|normals|orientation|submesh|face_colors|cage|cage+eval|falloff|issues] [--yaw deg] [--pitch deg] [--distance m] [--target x,y,z] [--fov deg] [--offset dx,dy] [--ortho|--perspective] [--camera name] [--save-camera name] [--width px] [--height px] [--size WxH] [--labels] [--max-labels n] [--id-buffer out.png] [--only list] [--hide list] [--focus list] [--show-lattice name] [--falloff-op op] [--floor-grid] [--axis-gizmo|--no-axis-gizmo] [--pixel-grid] [--normal-needles] [--aa 1|2] [--bg r,g,b] [--reference ref.png --compare side-by-side|overlay|silhouette --overlay-opacity 0.5] [--json]`
- `blunder pick <file.blu> --sidecar meta.json (--label alias | --pixel x,y | --rect x0,y0,x1,y1 | --lasso x0,y0;... | --origin x,y,z --dir dx,dy,dz) [--mode face|edge|vertex|loop|ring|through] [--cell name|idx] [--radius px] [--only list] [--hide list] [--confirm out.png] [--json]`
- `blunder info <file.blu> [--fidelity tier] [--json]`
- `blunder expand <file.blu> [--until op_id] [-o out.blu] [--json]`

### DSL Constructs & Operations
- **Top-level:** `asset`, `material`, `profile`, `path`, `camera`, `submesh`, `instance`, `lattice`
- **Submesh:** `topology closed|open`, `allow_boundary_loops`, `allow_boundary`, `material`, `shading { normals flat|smooth|weighted; weight area|angle|area_angle; auto_smooth deg }`, `v <id> x y z`, `f <id> v0 v1 v2 [v3]`
- **Reuse:** `mirror`, `transform`, `instance`
- **Component transforms:** `move` (`delta` or `along=normal dist=... mode=average|individual`), `rotate`, `scale`, `slide`, `align`/`flatten` — all with `pivot`, `orient`, `falloff=(radius, curve=smooth|sphere|root|linear|sharp|constant, connected, scope)`
- **Deform:** `lattice` (`linear` / `bspline`, point/slice indexing `lat[u,v,w]` / `lat[*,0,*]` / `lat[0..2,*,1]`)
- **Refine:** `extrude`, `inset`, `bevel` (`width`, `segments`, `profile`), `loop_cut`, `bridge`, `weld`/`merge`
- **Smoothing & shading:** `subdivide` (Catmull-Clark), `crease`, `hard_edge`, `smooth_edge`, `face_strength strong|medium|weak`
- **Profiles:** `revolve`, `sweep` (`frame=rmf|up(...)`, `twist`, `scale_start`, `scale_end`, `cap`)
- **Selections:** direct IDs, `face.v<k>`, `face.e<k>`, `edge(a,b)`, `@group`, `verts/edges/faces(...)`, `loop`, `ring`, `boundary`, `grow`, `shrink`, `linked`, `where(...)`, `+`, `-`, `&`, `all`, `group @name = ...`
