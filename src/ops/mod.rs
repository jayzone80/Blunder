//! Operation stack evaluator: runs all submesh operations, asset-level lattices, and instances
//! deterministically, capturing both cage and evaluated meshes, lattice snapshots, and falloff maps.

pub mod lattice;
pub mod mirror;
pub mod profile;
pub mod refine;
pub mod subdivide;
pub mod transform;

use std::collections::{BTreeMap, BTreeSet};

use crate::dsl::{
    AssetFile, LatticeTarget, OpKind, PathDecl, ProfileDecl, SelDomain, Span,
};
use crate::math::{Aabb, Mat4, Quat, Sha256, Vec3};
use crate::mesh::select::eval_selection;
use crate::mesh::{Origin, PolyMesh, SelectionGroup};
use crate::ops::lattice::LatticeState;

#[derive(Debug, Clone)]
pub struct EvalError {
    pub code: String,
    pub slug: String,
    pub submesh: String,
    pub op_id: Option<String>,
    pub span: Span,
    pub message: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EvaluatedSubmesh {
    pub name: String,
    pub cage: PolyMesh,
    pub evaluated: PolyMesh,
    pub allow_boundary_loops: Option<usize>,
    pub allow_boundary_edges: Option<BTreeSet<crate::mesh::EdgeKey>>,
    pub has_subdivide: bool,
    pub lattices: BTreeMap<String, LatticeState>,
    pub falloff_maps: BTreeMap<String, BTreeMap<usize, f64>>,
    pub unnamed_op_warnings: Vec<(String, Span)>,
}

#[derive(Debug, Clone)]
pub struct EvaluatedInstance {
    pub name: String,
    pub submesh: String,
    pub pos: Vec3,
    pub rot_rad: Vec3,
    pub scale: Vec3,
    pub material: Option<String>,
    pub matrix: Mat4,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct EvaluatedAsset {
    pub name: String,
    pub tier: Option<String>,
    pub category: crate::dsl::AssetCategory,
    pub materials: BTreeMap<String, crate::dsl::MaterialDecl>,
    pub cameras: BTreeMap<String, crate::dsl::CameraDecl>,
    pub submeshes: Vec<EvaluatedSubmesh>,
    pub instances: Vec<EvaluatedInstance>,
    pub asset_lattices: BTreeMap<String, LatticeState>,
    pub geometry_hash: String,
}

impl EvaluatedAsset {
    pub fn submesh(&self, name: &str) -> Option<&EvaluatedSubmesh> {
        self.submeshes.iter().find(|s| s.name == name)
    }

    pub fn compute_hash(&self) -> String {
        let mut h = Sha256::new();
        h.update_str(&self.name);
        for s in &self.submeshes {
            s.evaluated.update_hash(&mut h);
        }
        for inst in &self.instances {
            h.update_str(&inst.name);
            h.update_str(&inst.submesh);
            for v in inst.matrix.to_col_major() {
                h.update_f64(v);
            }
        }
        h.finalize_hex()
    }
}

/// Evaluate an entire `.blu` asset file, optionally stopping a target submesh after `--until <op_id>`.
pub fn evaluate_asset(
    file: &AssetFile,
    until_op: Option<&str>,
) -> Result<EvaluatedAsset, Vec<EvalError>> {
    let mut errors = Vec::new();
    let materials: BTreeMap<String, crate::dsl::MaterialDecl> = file
        .materials
        .iter()
        .map(|m| (m.name.clone(), m.clone()))
        .collect();
    let profiles: BTreeMap<String, &ProfileDecl> =
        file.profiles.iter().map(|p| (p.name.clone(), p)).collect();
    let paths: BTreeMap<String, &PathDecl> =
        file.paths.iter().map(|p| (p.name.clone(), p)).collect();
    let cameras: BTreeMap<String, crate::dsl::CameraDecl> = file
        .cameras
        .iter()
        .map(|c| (c.name.clone(), c.clone()))
        .collect();

    let mut submeshes = Vec::new();
    for sdecl in &file.submeshes {
        if let Some(ref mat) = sdecl.material
            && !materials.contains_key(mat)
        {
            errors.push(EvalError {
                code: "E009".to_string(),
                slug: "undefined_material".to_string(),
                submesh: sdecl.name.clone(),
                op_id: None,
                span: sdecl.span.clone(),
                message: format!("undefined material '{mat}'"),
                hint: Some("declare a `material` block with this name at the top of the file".to_string()),
            });
        }
        match eval_submesh(sdecl, &profiles, &paths, until_op) {
            Ok(es) => submeshes.push(es),
            Err(mut es_errs) => errors.append(&mut es_errs),
        }
    }

    // Evaluate asset-level lattices
    let mut asset_lattices = BTreeMap::new();
    if errors.is_empty() {
        for alat in &file.lattices {
            let target_indices: Vec<usize> = match &alat.target {
                LatticeTarget::All => (0..submeshes.len()).collect(),
                LatticeTarget::Submeshes(names) => {
                    let mut idxs = Vec::new();
                    for n in names {
                        if let Some(i) = submeshes.iter().position(|s| &s.name == n) {
                            idxs.push(i);
                        } else {
                            errors.push(EvalError {
                                code: "E010".to_string(),
                                slug: "undefined_submesh".to_string(),
                                submesh: n.clone(),
                                op_id: Some(alat.name.clone()),
                                span: alat.span.clone(),
                                message: format!("lattice '{}' references undefined submesh '{n}'", alat.name),
                                hint: None,
                            });
                        }
                    }
                    idxs
                }
                LatticeTarget::Selection(_) => (0..submeshes.len()).collect(),
            };
            let mut target_aabb = Aabb::EMPTY;
            for &si in &target_indices {
                target_aabb = target_aabb.union(&submeshes[si].evaluated.aabb());
            }
            match LatticeState::build(&alat.name, alat.res, alat.interp, &alat.bounds, target_aabb)
                .and_then(|mut lat| {
                    lat.apply_edits(&alat.edits)?;
                    Ok(lat)
                }) {
                Ok(lat) => {
                    for &si in &target_indices {
                        for v in &mut submeshes[si].evaluated.verts {
                            v.pos = lat.deform_point(v.pos);
                        }
                        if !submeshes[si].has_subdivide {
                            submeshes[si].cage = submeshes[si].evaluated.clone();
                        }
                    }
                    asset_lattices.insert(alat.name.clone(), lat);
                }
                Err(msg) => errors.push(EvalError {
                    code: "E025".to_string(),
                    slug: "lattice_error".to_string(),
                    submesh: "<asset>".to_string(),
                    op_id: Some(alat.name.clone()),
                    span: alat.span.clone(),
                    message: msg,
                    hint: None,
                }),
            }
        }
    }

    // Evaluate instances
    let mut instances = Vec::new();
    for inst in &file.instances {
        if !submeshes.iter().any(|s| s.name == inst.submesh) {
            errors.push(EvalError {
                code: "E010".to_string(),
                slug: "undefined_submesh".to_string(),
                submesh: inst.submesh.clone(),
                op_id: Some(inst.name.clone()),
                span: inst.span.clone(),
                message: format!(
                    "instance '{}' references undefined submesh '{}'",
                    inst.name, inst.submesh
                ),
                hint: None,
            });
            continue;
        }
        if let Some(ref mat) = inst.material
            && !materials.contains_key(mat)
        {
            errors.push(EvalError {
                code: "E009".to_string(),
                slug: "undefined_material".to_string(),
                submesh: inst.name.clone(),
                op_id: None,
                span: inst.span.clone(),
                message: format!("instance '{}' references undefined material '{mat}'", inst.name),
                hint: None,
            });
        }
        let q = Quat::from_euler_xyz(inst.rot_rad.x, inst.rot_rad.y, inst.rot_rad.z);
        let matrix = Mat4::from_trs(inst.pos, q, inst.scale);
        instances.push(EvaluatedInstance {
            name: inst.name.clone(),
            submesh: inst.submesh.clone(),
            pos: inst.pos,
            rot_rad: inst.rot_rad,
            scale: inst.scale,
            material: inst.material.clone(),
            matrix,
            span: inst.span.clone(),
        });
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let mut evaluated = EvaluatedAsset {
        name: file.name.clone(),
        tier: file.tier.clone(),
        category: file.category,
        materials,
        cameras,
        submeshes,
        instances,
        asset_lattices,
        geometry_hash: String::new(),
    };
    evaluated.geometry_hash = evaluated.compute_hash();
    Ok(evaluated)
}

fn eval_submesh(
    decl: &crate::dsl::SubmeshDecl,
    profiles: &BTreeMap<String, &ProfileDecl>,
    paths: &BTreeMap<String, &PathDecl>,
    until_op: Option<&str>,
) -> Result<EvaluatedSubmesh, Vec<EvalError>> {
    let mut errors = Vec::new();
    let mut mesh = PolyMesh::new(
        decl.name.clone(),
        decl.topology,
        decl.material.clone(),
        decl.shading.clone(),
    );

    // Base vertices
    for vd in &decl.vertices {
        if let Err(msg) = mesh.add_vert(
            vd.id.clone(),
            vd.pos,
            Origin {
                op_id: None,
                span: vd.span.clone(),
                parents: Vec::new(),
            },
        ) {
            errors.push(EvalError {
                code: "E008".to_string(),
                slug: "duplicate_vertex_id".to_string(),
                submesh: decl.name.clone(),
                op_id: None,
                span: vd.span.clone(),
                message: msg,
                hint: Some("give every vertex in a submesh a unique id".to_string()),
            });
        }
    }

    // Base faces
    for fd in &decl.faces {
        let mut v_indices = Vec::with_capacity(fd.verts.len());
        let mut ok = true;
        for vid in &fd.verts {
            if let Some(&idx) = mesh.vert_index.get(vid) {
                v_indices.push(idx);
            } else {
                ok = false;
                errors.push(EvalError {
                    code: "E007".to_string(),
                    slug: "undefined_id".to_string(),
                    submesh: decl.name.clone(),
                    op_id: None,
                    span: fd.span.clone(),
                    message: format!("face '{}' references undefined vertex '{vid}'", fd.id),
                    hint: Some("declare the vertex with `v <id> x y z` before referencing it".to_string()),
                });
            }
        }
        if ok && let Err(msg) = mesh.add_face(
            fd.id.clone(),
            v_indices,
            Origin {
                op_id: None,
                span: fd.span.clone(),
                parents: Vec::new(),
            },
            crate::dsl::FaceStrength::Medium,
        ) {
            errors.push(EvalError {
                code: "E006".to_string(),
                slug: "duplicate_face_id".to_string(),
                submesh: decl.name.clone(),
                op_id: None,
                span: fd.span.clone(),
                message: msg,
                hint: None,
            });
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let mut cage_snapshot: Option<PolyMesh> = None;
    let mut has_subdivide = false;
    let mut lattices = BTreeMap::new();
    let mut falloff_maps = BTreeMap::new();
    let mut unnamed_op_warnings = Vec::new();
    let mut auto_counter = 0usize;

    for stmt in &decl.ops {
        let op_id = match &stmt.id {
            Some(name) => name.clone(),
            None => {
                auto_counter += 1;
                let auto = format!("_op{auto_counter}");
                if stmt.kind.is_topology_modifying() {
                    unnamed_op_warnings.push((auto.clone(), stmt.span.clone()));
                }
                auto
            }
        };

        // Snapshot cage immediately before the first `subdivide` operation
        if matches!(stmt.kind, OpKind::Subdivide { .. }) && cage_snapshot.is_none() {
            cage_snapshot = Some(mesh.clone());
            has_subdivide = true;
        }

        let res: Result<(), String> = match &stmt.kind {
            OpKind::Mirror {
                plane,
                offset,
                weld_tol,
            } => mirror::apply_mirror(&mut mesh, &op_id, *plane, *offset, *weld_tol, &stmt.span),
            OpKind::Transform {
                translate,
                rotate_rad,
                scale,
                pivot,
            } => transform::apply_submesh_transform(
                &mut mesh,
                *translate,
                *rotate_rad,
                *scale,
                pivot,
            ),
            OpKind::Move {
                sel,
                delta,
                along_normal,
                params,
            } => transform::apply_move(&mut mesh, sel, *delta, *along_normal, params).map(|w| {
                falloff_maps.insert(op_id.clone(), w);
            }),
            OpKind::Rotate {
                sel,
                axis,
                angle_rad,
                params,
            } => transform::apply_rotate(&mut mesh, sel, axis, *angle_rad, params).map(|w| {
                falloff_maps.insert(op_id.clone(), w);
            }),
            OpKind::Scale {
                sel,
                factor,
                params,
            } => transform::apply_scale(&mut mesh, sel, *factor, params).map(|w| {
                falloff_maps.insert(op_id.clone(), w);
            }),
            OpKind::Slide {
                sel,
                amount,
                dir,
                toward,
                clamp,
                params,
            } => transform::apply_slide(
                &mut mesh,
                sel,
                *amount,
                *dir,
                toward.as_deref(),
                *clamp,
                params,
            )
            .map(|w| {
                falloff_maps.insert(op_id.clone(), w);
            }),
            OpKind::Align {
                sel,
                plane,
                offset,
                params,
            } => transform::apply_align(&mut mesh, sel, plane, *offset, params).map(|w| {
                falloff_maps.insert(op_id.clone(), w);
            }),
            OpKind::Lattice {
                name,
                target,
                res,
                interp,
                bounds,
                edits,
            } => {
                let target_verts: BTreeSet<usize> = match target {
                    LatticeTarget::All | LatticeTarget::Submeshes(_) => {
                        (0..mesh.verts.len()).collect()
                    }
                    LatticeTarget::Selection(sel_expr) => {
                        match eval_selection(&mesh, sel_expr, SelDomain::Verts) {
                            Ok(r) => r.to_vert_indices(&mesh),
                            Err(e) => {
                                errors.push(op_error(&decl.name, &op_id, &stmt.span, e));
                                continue;
                            }
                        }
                    }
                };
                let target_aabb = Aabb::from_points(target_verts.iter().map(|&vi| mesh.verts[vi].pos));
                LatticeState::build(name, *res, *interp, bounds, target_aabb).and_then(|mut lat| {
                    lat.apply_edits(edits)?;
                    for &vi in &target_verts {
                        mesh.verts[vi].pos = lat.deform_point(mesh.verts[vi].pos);
                    }
                    lattices.insert(name.clone(), lat);
                    Ok(())
                })
            }
            OpKind::Extrude {
                sel,
                dist,
                dir,
                mode,
            } => refine::apply_extrude(&mut mesh, &op_id, sel, *dist, *dir, *mode, &stmt.span),
            OpKind::Inset {
                sel,
                amount,
                depth,
                mode,
                boundary,
            } => refine::apply_inset(
                &mut mesh,
                &op_id,
                sel,
                *amount,
                *depth,
                *mode,
                *boundary,
                &stmt.span,
            ),
            OpKind::Bevel {
                sel,
                width,
                segments,
                profile,
            } => refine::apply_bevel(
                &mut mesh,
                &op_id,
                sel,
                *width,
                *segments,
                *profile,
                &stmt.span,
            ),
            OpKind::LoopCut {
                sel,
                cuts,
                offset,
                slide,
            } => refine::apply_loop_cut(&mut mesh, &op_id, sel, *cuts, *offset, *slide, &stmt.span),
            OpKind::Bridge {
                loop_a,
                loop_b,
                segments,
                twist,
                interp,
            } => refine::apply_bridge(
                &mut mesh,
                &op_id,
                loop_a,
                loop_b,
                *segments,
                *twist,
                *interp,
                &stmt.span,
            ),
            OpKind::Weld {
                sel,
                distance,
                mode,
            } => refine::apply_weld(&mut mesh, &op_id, sel, *distance, mode, &stmt.span),
            OpKind::Subdivide { levels, boundary } => {
                subdivide::apply_subdivide(&mut mesh, &op_id, *levels, *boundary, &stmt.span)
            }
            OpKind::Crease { sel, weight } => {
                eval_selection(&mesh, sel, SelDomain::Edges).map(|r| {
                    let w = weight.clamp(0.0, 1.0);
                    match r.domain {
                        SelDomain::Verts => {
                            for vi in r.verts {
                                mesh.verts[vi].crease = w;
                            }
                        }
                        _ => {
                            for ek in r.to_edge_keys(&mesh) {
                                if w > 0.0 {
                                    mesh.edge_creases.insert(ek, w);
                                } else {
                                    mesh.edge_creases.remove(&ek);
                                }
                            }
                        }
                    }
                })
            }
            OpKind::HardEdge { sel } => {
                eval_selection(&mesh, sel, SelDomain::Edges).map(|r| {
                    for ek in r.to_edge_keys(&mesh) {
                        mesh.smooth_edges.remove(&ek);
                        mesh.hard_edges.insert(ek);
                    }
                })
            }
            OpKind::SmoothEdge { sel } => {
                eval_selection(&mesh, sel, SelDomain::Edges).map(|r| {
                    for ek in r.to_edge_keys(&mesh) {
                        mesh.hard_edges.remove(&ek);
                        mesh.smooth_edges.insert(ek);
                    }
                })
            }
            OpKind::FaceStrength { strength, sel } => {
                eval_selection(&mesh, sel, SelDomain::Faces).map(|r| {
                    for fi in r.to_face_indices(&mesh) {
                        mesh.faces[fi].strength = *strength;
                    }
                })
            }
            OpKind::Revolve {
                profile: pname,
                axis,
                origin,
                segments,
                angle_rad,
                cap,
            } => match profiles.get(pname) {
                Some(prof) => profile::apply_revolve(
                    &mut mesh,
                    &op_id,
                    prof,
                    axis,
                    *origin,
                    *segments,
                    *angle_rad,
                    *cap,
                    &stmt.span,
                ),
                None => Err(format!("undefined profile '{pname}'")),
            },
            OpKind::Sweep {
                profile: pname,
                path: path_name,
                frame,
                twist_rad,
                scale_start,
                scale_end,
                cap,
            } => match (profiles.get(pname), paths.get(path_name)) {
                (Some(prof), Some(pth)) => profile::apply_sweep(
                    &mut mesh,
                    &op_id,
                    prof,
                    pth,
                    frame,
                    *twist_rad,
                    *scale_start,
                    *scale_end,
                    *cap,
                    &stmt.span,
                ),
                (None, _) => Err(format!("undefined profile '{pname}'")),
                (_, None) => Err(format!("undefined path '{path_name}'")),
            },
            OpKind::Group { name, sel } => {
                eval_selection(&mesh, sel, SelDomain::Faces).map(|r| {
                    let g = match r.domain {
                        SelDomain::Verts => SelectionGroup::verts(
                            r.verts.iter().map(|&vi| mesh.verts[vi].id.clone()).collect(),
                        ),
                        SelDomain::Edges => SelectionGroup::edges(r.edges),
                        SelDomain::Faces => SelectionGroup::faces(
                            r.faces.iter().map(|&fi| mesh.faces[fi].id.clone()).collect(),
                        ),
                    };
                    mesh.groups.insert(name.clone(), g);
                })
            }
        };

        if let Err(msg) = res {
            errors.push(op_error(&decl.name, &op_id, &stmt.span, msg));
            break;
        }

        if until_op.is_some_and(|u| u == op_id) {
            break;
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let allow_boundary_edges = if let Some(ref bsel) = decl.allow_boundary_sel {
        match eval_selection(&mesh, bsel, SelDomain::Edges) {
            Ok(r) => Some(r.to_edge_keys(&mesh)),
            Err(msg) => {
                errors.push(EvalError {
                    code: "E011".to_string(),
                    slug: "invalid_boundary_sel".to_string(),
                    submesh: decl.name.clone(),
                    op_id: None,
                    span: decl.span.clone(),
                    message: msg,
                    hint: None,
                });
                return Err(errors);
            }
        }
    } else {
        None
    };

    let cage = cage_snapshot.unwrap_or_else(|| mesh.clone());

    Ok(EvaluatedSubmesh {
        name: decl.name.clone(),
        cage,
        evaluated: mesh,
        allow_boundary_loops: decl.allow_boundary_loops,
        allow_boundary_edges,
        has_subdivide,
        lattices,
        falloff_maps,
        unnamed_op_warnings,
    })
}

fn op_error(submesh: &str, op_id: &str, span: &Span, msg: String) -> EvalError {
    let (code, slug) = if msg.contains("bevel_overlap") {
        ("E024", "bevel_overlap")
    } else if msg.contains("undefined") {
        ("E007", "undefined_id")
    } else {
        ("E020", "operation_failed")
    };
    EvalError {
        code: code.to_string(),
        slug: slug.to_string(),
        submesh: submesh.to_string(),
        op_id: Some(op_id.to_string()),
        span: span.clone(),
        message: msg,
        hint: None,
    }
}
