# `blunder` DSL Specification (`.blu`)

`blunder` uses a plaintext, line-oriented, diff-friendly modeling language (`.blu`) designed for hand-authoring production-quality 3D meshes. Every piece of geometry is explicitly authored by the modeler — **shape primitives (`box`, `sphere`, `cylinder`, `torus`, `plane`, `capsule`, etc.) are forbidden**.

---

## 1. Conventions & Coordinate System

- **File extension:** `.blu`
- **Comments:** `#` to end of line.
- **Coordinate system:** glTF 2.0 right-handed convention:
  - `+Y` is up
  - `+Z` is forward (asset faces `+Z`)
  - `+X` is asset left (viewer right when looking from `+Z` toward origin)
  - `1.0` unit = `1` meter
- **Winding:** Front faces are **counter-clockwise (CCW)** when viewed from outside.
- **Polygons:** Triangles (3 vertices) and quads (4 vertices) only. N-gons are rejected at parse time.
- **Angles:** Write with `deg` (e.g., `15deg`, `-8.5deg`) or `rad` (e.g., `0.5rad`). Bare numbers in angle parameters default to degrees.
- **Determinism:** Evaluation is strictly deterministic; identical `.blu` input yields byte-identical `.glb`, `.png`, and `.json` output.

---

## 2. Top-Level Declarations

### 2.1 `asset`
Optional header declaring the asset name, fidelity tier, and budget category (`prop` or `hero`).
```blu
asset "sci_fi_crate" {
  tier production      # low-poly | mid | production | high
  category prop        # prop | hero
}
```

### 2.2 `material`
PBR metallic-roughness factors only (no textures in v1).
```blu
material armor_slate {
  base_color [0.22, 0.25, 0.29]   # linear RGB [0..1]
  metallic 0.40                   # [0..1]
  roughness 0.38                  # [0..1]
}
```

### 2.3 `profile` & `path`
Explicitly authored 2D profiles (for `revolve` / `sweep`) and 3D paths (for `sweep`). Profiles must have at least `MIN_PROFILE_POINTS` points (currently `2`).
```blu
profile pipe_oct {
  p0 [ 0.025,  0.000]
  p1 [ 0.018,  0.018]
  p2 [ 0.000,  0.025]
  p3 [-0.018,  0.018]
  p4 [-0.025,  0.000]
  p5 [-0.018, -0.018]
  p6 [ 0.000, -0.025]
  p7 [ 0.018, -0.018]
  closed true
}

path handle_arc {
  t0 [0.00, 0.12, 0.14]
  t1 [0.00, 0.17, 0.18]
  t2 [0.00, 0.22, 0.18]
  t3 [0.00, 0.25, 0.14]
  closed false
}
```

### 2.4 `camera` (optional)
Named camera preset embedded in `.blu` (in addition to `<asset>.cameras.json` saved via `--save-camera`).
```blu
camera hero_ref {
  yaw 38deg
  pitch 18deg
  distance 4.5
  target [0.0, 0.6, 0.0]
  fov 38deg
  ortho false
  offset [0.0, -0.05]
}
```

### 2.5 `submesh`
Each named submesh exports as its own glTF mesh and scene node.
```blu
submesh hull {
  topology closed               # closed | open
  # Optional for `open` submeshes:
  # allow_boundary_loops 1
  # allow_boundary edges(@rim)
  material armor_slate
  shading {
    normals weighted            # flat | smooth | weighted (default: weighted)
    weight area_angle           # area | angle | area_angle (default: area_angle)
    auto_smooth 40deg           # optional dihedral angle threshold
  }

  # Explicit base vertices: `v <id> x y z`
  v fl_b -0.30 0.00 0.25
  ...

  # Explicit base faces (3 or 4 vertex ids, CCW): `f <id> v0 v1 v2 [v3]`
  f bottom fl_b fr_b br_b bl_b
  ...

  # Non-destructive operation stack (evaluated top to bottom):
  mir_x: mirror plane=x
  ...
}
```

### 2.6 `instance`
Instantiates an existing submesh with a transform and optional material override. Exports as a separate glTF node sharing the submesh's mesh data.
```blu
instance wheel_fr of wheel {
  pos [ 0.85, 0.42,  1.15]
  rot [ 0deg, 0deg,  0deg]
  scale [1.0, 1.0, 1.0]
  # material tire_dark
}
```

### 2.7 Asset-Level `lattice`
Deforms one or more submeshes together after their stacks evaluate.
```blu
lattice body_ffd {
  target [hull, cabin]          # all | submesh_name | [sub1, sub2]
  res [3, 3, 4]
  interp bspline                # linear | bspline
  fit bounds pad=0.02           # or: min=[x,y,z] max=[x,y,z]
  scale body_ffd[*, 2, 3] factor=[0.88, 1.0, 1.0] pivot=center
}
```

---

## 3. Evaluation Model & Stable IDs

Operations inside a `submesh` form a **non-destructive stack** evaluated top-to-bottom:
- **Cage:** The mesh state immediately before the first `subdivide` op (or the final mesh if no `subdivide` is present).
- **Evaluated mesh:** The final mesh after all operations (used for export, `render`, `pick`, and tier budgets).
- Use `blunder expand <file.blu> [--until <op_id>]` to emit explicit `.blu` geometry for any stage.

Prefix topology-modifying operations with `op_name:` so all derived IDs are deterministic and survive unrelated edits:

| Operation | Derived Element IDs | Auto-Generated Groups |
|---|---|---|
| `mirror` | Original half & welded seam keep exact IDs; mirrored: `<op>.m.<F>`, `<op>.m.<V>` | `@<op>.mirrored`, `@<op>.seam`, `@<op>.seam_verts` |
| `extrude` (faces) | Cap: `<op>.cap.<F>`; side: `<op>.side.<F>.e<k>`; vert: `<op>.v.<V>` | `@<op>.caps`, `@<op>.sides`, `@<op>.rim`, `@<op>.base`, `@<op>.verts` |
| `extrude` (edges) | Side: `<op>.side.<vA>__<vB>`; vert: `<op>.v.<V>` | `@<op>.sides`, `@<op>.rim`, `@<op>.verts` |
| `inset` | Inner: `<op>.inner.<F>`; border: `<op>.border.<F>.e<k>` | `@<op>.inner`, `@<op>.border`, `@<op>.rim`, `@<op>.outer_rim` |
| `bevel` | **Original clipped face keeps its ID `<F>`**; strips: `<op>.strip.<vA>__<vB>.s<s>`; corners: `<op>.corner.<V>.p<k>` | `@<op>.strips`, `@<op>.corners`, `@<op>.faces`, `@<op>.edges`, `@<op>.boundary` |
| `loop_cut` | Split faces: `<op>.<F>.p0..p<N>` (propagated into existing face groups!) | `@<op>.loops`, `@<op>.loop0..loop<N-1>`, `@<op>.faces` |
| `bridge` | Quads: `<op>.q<pair>.s<seg>` | `@<op>.faces`, `@<op>.loops` |
| `weld` / `merge` | Surviving vert keeps lexicographically smallest (or `target`) ID | `@<op>.welded` |
| `revolve` | Vert: `<op>.r<i>.<pt>`; face: `<op>.r<i>.<pA>_<pB>` | `@<op>.wall`, `@<op>.ring<i>`, `@<op>.meridian.<pt>`, `@<op>.cap_start`, `@<op>.cap_end` |
| `sweep` | Vert: `<op>.<t>.<pt>`; face: `<op>.<t>.<pA>_<pB>` | `@<op>.wall`, `@<op>.ring.<t>`, `@<op>.cap_start`, `@<op>.cap_end` |
| `subdivide` | Sub-faces: `<op>.<F>.c<k>` | `@<op>.faces` |
| Transforms & `lattice` | **All IDs remain 100% unchanged** | — |

---

## 4. Selection Expressions

Every operation accepts composable selections:

- **Direct IDs:** `top`, `ext_cowl.cap.top`, `v_fl_b`, `top.v2` (corner 2 of `top`), `top.e1` (edge from corner 1 to 2 of `top`), `edge(v0, v1)`.
- **Groups:** `@group_name` (user-defined via `group @name = <sel>` or op auto-groups like `@bev1.faces`).
- **Domain casts:** `verts(<sel>)`, `edges(<sel>)`, `faces(<sel>)`.
- **Lists & `all`:** `[top, mir_x.m.top]`, `all`.
- **Topological expansions:**
  - `loop(<edge_sel>)` — edge loop across 4-valent vertices (or along a boundary).
  - `ring(<edge_sel>)` — parallel quad edge ring.
  - `boundary(<face_sel>)` — boundary edges of the face selection (`boundary()` for submesh boundary).
  - `grow(<sel>, steps=1)` / `shrink(<sel>, steps=1)` — topological dilation/erosion.
  - `linked(<sel>)` — connected island(s).
- **Semantic queries (`where`):**
  - `where(faces, normal ~= [0, 1, 0], tol=15deg)`
  - `where(faces, in_box=[[-1, 0, -1], [1, 2, 1]])`
  - `where(faces, coplanar(top, tol=2deg))`
  - `where(faces, area > 0.05)`
  - `where(edges, angle > 25deg)` (dihedral angle)
  - `where(edges, boundary)` / `where(edges, hard)` / `where(edges, crease > 0)`
  - `where(verts, in_box=[...])` / `where(verts, valence != 4)`
- **Set algebra:** union (`+`), difference (`-`), intersection (`&`), parentheses `(...)`.

---

## 5. Complete Operation Reference

### 5.1 Reuse & Submesh Transform
- `op: mirror plane=x|y|z [offset=0.0] [weld_tol=1e-4]`
- `transform [translate=[x,y,z]] [rotate=[rx,ry,rz]] [scale=s|[sx,sy,sz]] [pivot=origin|center|bbox|point(x,y,z)]`

### 5.2 Component Transforms (IDs Unchanged)
All component transforms share:
- `pivot=origin|center|bbox|individual|vertex(<id>)|point(x,y,z)`
- `orient=world|local|normal|axis(x,y,z)`
- `falloff=(radius=<m>, curve=smooth|sphere|root|linear|sharp|constant, connected=true|false [, scope=<sel>])`

Operations:
- `move <sel> delta=[x,y,z] [pivot=...] [orient=...] [falloff=...]`
- `move <sel> along=normal dist=<m> [mode=average|individual] [falloff=...]`
- `rotate <sel> axis=x|y|z|local_x|local_y|local_z|normal|[dx,dy,dz]|line([p1],[p2]) angle=<deg> [pivot=...] [falloff=...]`
- `scale <sel> factor=s|[sx,sy,sz] [pivot=...] [orient=...] [falloff=...]` (use `0.0` on an axis to flatten)
- `slide <sel> amount=<-1..1> [dir=[x,y,z]] [toward=<vert_id>] [clamp=true|false] [falloff=...]`
- `align <sel> plane=best_fit|x|y|z|face(<id>)|plane(normal=[...], point=[...]) [offset=0.0] [falloff=...]` (alias: `flatten`)

### 5.3 Lattice (FFD)
Inside a `submesh` or at top-level:
```blu
lat_name: lattice {
  target all | <sel>
  res [u, v, w]                 # each >= 2
  interp linear | bspline       # undeformed lattice is bit-for-bit identity for both
  fit bounds [pad=0.0]          # or: min=[x,y,z] max=[x,y,z]

  move   lat_name[2, 0, 1] delta=[0, 0.05, 0] [falloff=...]
  rotate lat_name[*, 2, *] axis=x angle=10deg [pivot=center] [falloff=...]
  scale  lat_name[*, 0..1, *] factor=[1.1, 1.0, 1.0] [pivot=center] [falloff=...]
  align  lat_name[*, 0, *] plane=y offset=0.0
}
```

### 5.4 Refine
- `op: extrude <face_or_edge_sel> dist=<m> [dir=normal|[x,y,z]] [mode=region|individual]`
- `op: inset <face_sel> amount=<m> [depth=0.0] [mode=region|individual] [boundary=inset|keep]`
- `op: bevel <edge_or_vert_sel> width=<m> [segments=1] [profile=0.5]` (`0.0` concave, `0.25` chamfer, `0.5` circular, `1.0` sharp)
- `op: loop_cut <seed_edge_sel> [cuts=1] [offset=0.0] [slide=0.0]`
- `op: bridge <edge_loop_a> <edge_loop_b> [segments=1] [twist=0] [interp=linear|smooth]`
- `op: weld <vert_sel> [distance=1e-4] [mode=by_distance|center|first|last|target(<id>)]` (alias: `merge`)

### 5.5 Smoothing & Shading
- `op: subdivide levels=<n> [boundary=smooth|keep_corners]` (Catmull-Clark with edge/vertex creases)
- `crease <edge_or_vert_sel> weight=<0.0..1.0>`
- `hard_edge <edge_sel>` / `smooth_edge <edge_sel>`
- `face_strength strong|medium|weak <face_sel>`

### 5.6 Profiles
- `op: revolve profile=<name> axis=x|y|z|[dx,dy,dz]|line([p1],[p2]) [origin=[0,0,0]] segments=<n> [angle=360deg] [cap=true|false]`
- `op: sweep profile=<name> path=<name> [frame=rmf|up([x,y,z])] [twist=0deg] [scale_start=1.0] [scale_end=1.0] [cap=true|false]`

### 5.7 Grouping
- `group @name = <selection_expr>`
