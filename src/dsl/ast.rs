//! Abstract Syntax Tree for `.blu` asset files.

use crate::dsl::Span;
use crate::math::Vec3;

#[derive(Debug, Clone)]
pub struct AssetFile {
    pub name: String,
    pub tier: Option<String>,
    pub category: AssetCategory,
    pub materials: Vec<MaterialDecl>,
    pub profiles: Vec<ProfileDecl>,
    pub paths: Vec<PathDecl>,
    pub cameras: Vec<CameraDecl>,
    pub submeshes: Vec<SubmeshDecl>,
    pub instances: Vec<InstanceDecl>,
    pub lattices: Vec<AssetLatticeDecl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AssetCategory {
    #[default]
    Prop,
    Hero,
}

#[derive(Debug, Clone)]
pub struct MaterialDecl {
    pub name: String,
    pub base_color: [f64; 3],
    pub metallic: f64,
    pub roughness: f64,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ProfilePoint {
    pub id: String,
    pub pos: [f64; 2],
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ProfileDecl {
    pub name: String,
    pub points: Vec<ProfilePoint>,
    pub closed: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct PathPoint {
    pub id: String,
    pub pos: Vec3,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct PathDecl {
    pub name: String,
    pub points: Vec<PathPoint>,
    pub closed: bool,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct CameraDecl {
    pub name: String,
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub distance: Option<f64>,
    pub target: Option<Vec3>,
    pub fov_deg: f64,
    pub ortho: bool,
    pub offset: [f64; 2],
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TopologyIntent {
    #[default]
    Closed,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NormalMode {
    Flat,
    Smooth,
    #[default]
    Weighted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NormalWeight {
    Area,
    Angle,
    #[default]
    AreaAngle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum FaceStrength {
    Weak = 0,
    #[default]
    Medium = 1,
    Strong = 2,
}

#[derive(Debug, Clone)]
pub struct ShadingConfig {
    pub normals: NormalMode,
    pub weight: NormalWeight,
    pub auto_smooth_deg: Option<f64>,
}

impl Default for ShadingConfig {
    fn default() -> Self {
        Self {
            normals: NormalMode::Weighted,
            weight: NormalWeight::AreaAngle,
            auto_smooth_deg: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct VertexDecl {
    pub id: String,
    pub pos: Vec3,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FaceDecl {
    pub id: String,
    pub verts: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct SubmeshDecl {
    pub name: String,
    pub topology: TopologyIntent,
    pub allow_boundary_loops: Option<usize>,
    pub allow_boundary_sel: Option<SelExpr>,
    pub material: Option<String>,
    pub shading: ShadingConfig,
    pub vertices: Vec<VertexDecl>,
    pub faces: Vec<FaceDecl>,
    pub ops: Vec<OpStmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct InstanceDecl {
    pub name: String,
    pub submesh: String,
    pub pos: Vec3,
    pub rot_rad: Vec3,
    pub scale: Vec3,
    pub material: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct AssetLatticeDecl {
    pub name: String,
    pub target: LatticeTarget,
    pub res: [usize; 3],
    pub interp: LatticeInterp,
    pub bounds: LatticeBounds,
    pub edits: Vec<LatticeEdit>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum LatticeTarget {
    All,
    Submeshes(Vec<String>),
    Selection(SelExpr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LatticeInterp {
    Linear,
    #[default]
    BSpline,
}

#[derive(Debug, Clone)]
pub enum LatticeBounds {
    Fit { pad: f64 },
    Explicit { min: Vec3, max: Vec3 },
}

#[derive(Debug, Clone)]
pub enum LatticeIndex {
    Single(usize),
    All,
    Range(usize, usize), // inclusive
}

#[derive(Debug, Clone)]
pub struct LatticePointSel {
    pub lattice_name: String,
    pub u: LatticeIndex,
    pub v: LatticeIndex,
    pub w: LatticeIndex,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct LatticeEdit {
    pub kind: LatticeEditKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum LatticeEditKind {
    Move {
        sel: LatticePointSel,
        delta: Vec3,
        params: TransformParams,
    },
    Rotate {
        sel: LatticePointSel,
        axis: AxisSpec,
        angle_rad: f64,
        params: TransformParams,
    },
    Scale {
        sel: LatticePointSel,
        factor: Vec3,
        params: TransformParams,
    },
    Align {
        sel: LatticePointSel,
        plane: PlaneSpec,
        offset: f64,
        params: TransformParams,
    },
}

#[derive(Debug, Clone)]
pub struct OpStmt {
    pub id: Option<String>,
    pub kind: OpKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisPlane {
    X,
    Y,
    Z,
}

#[derive(Debug, Clone)]
pub enum PivotSpec {
    Origin,
    Center,
    Bbox,
    Individual,
    Vertex(String),
    Point(Vec3),
}

#[derive(Debug, Clone)]
pub enum OrientSpec {
    World,
    Local,
    Normal,
    Axis(Vec3),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FalloffCurve {
    Smooth,
    Sphere,
    Root,
    Linear,
    Sharp,
    Constant,
}

#[derive(Debug, Clone)]
pub struct FalloffSpec {
    pub radius: f64,
    pub curve: FalloffCurve,
    pub connected: bool,
    pub scope: Option<SelExpr>,
}

#[derive(Debug, Clone)]
pub struct TransformParams {
    pub pivot: PivotSpec,
    pub orient: OrientSpec,
    pub falloff: Option<FalloffSpec>,
}

impl Default for TransformParams {
    fn default() -> Self {
        Self {
            pivot: PivotSpec::Center,
            orient: OrientSpec::World,
            falloff: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum AxisSpec {
    X,
    Y,
    Z,
    LocalX,
    LocalY,
    LocalZ,
    Normal,
    Dir(Vec3),
    Line(Vec3, Vec3),
}

#[derive(Debug, Clone)]
pub enum PlaneSpec {
    BestFit,
    X,
    Y,
    Z,
    Face(String),
    Explicit { normal: Vec3, point: Vec3 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalMoveMode {
    Average,
    Individual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionMode {
    Region,
    Individual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsetBoundaryMode {
    Inset,
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeInterp {
    Linear,
    Smooth,
}

#[derive(Debug, Clone)]
pub enum WeldMode {
    ByDistance,
    Center,
    First,
    Last,
    Target(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubdivBoundary {
    Smooth,
    KeepCorners,
}

#[derive(Debug, Clone)]
pub enum SweepFrame {
    Rmf,
    Up(Vec3),
}

#[derive(Debug, Clone)]
pub enum OpKind {
    Mirror {
        plane: AxisPlane,
        offset: f64,
        weld_tol: f64,
    },
    Transform {
        translate: Vec3,
        rotate_rad: Vec3,
        scale: Vec3,
        pivot: PivotSpec,
    },
    Move {
        sel: SelExpr,
        delta: Option<Vec3>,
        along_normal: Option<(f64, NormalMoveMode)>,
        params: TransformParams,
    },
    Rotate {
        sel: SelExpr,
        axis: AxisSpec,
        angle_rad: f64,
        params: TransformParams,
    },
    Scale {
        sel: SelExpr,
        factor: Vec3,
        params: TransformParams,
    },
    Slide {
        sel: SelExpr,
        amount: f64,
        dir: Option<Vec3>,
        toward: Option<String>,
        clamp: bool,
        params: TransformParams,
    },
    Align {
        sel: SelExpr,
        plane: PlaneSpec,
        offset: f64,
        params: TransformParams,
    },
    Lattice {
        name: String,
        target: LatticeTarget,
        res: [usize; 3],
        interp: LatticeInterp,
        bounds: LatticeBounds,
        edits: Vec<LatticeEdit>,
    },
    Extrude {
        sel: SelExpr,
        dist: f64,
        dir: Option<Vec3>,
        mode: RegionMode,
    },
    Inset {
        sel: SelExpr,
        amount: f64,
        depth: f64,
        mode: RegionMode,
        boundary: InsetBoundaryMode,
    },
    Bevel {
        sel: SelExpr,
        width: f64,
        segments: usize,
        profile: f64,
    },
    LoopCut {
        sel: SelExpr,
        cuts: usize,
        offset: f64,
        slide: f64,
    },
    Bridge {
        loop_a: SelExpr,
        loop_b: SelExpr,
        segments: usize,
        twist: i32,
        interp: BridgeInterp,
    },
    Weld {
        sel: SelExpr,
        distance: f64,
        mode: WeldMode,
    },
    Subdivide {
        levels: usize,
        boundary: SubdivBoundary,
    },
    Crease {
        sel: SelExpr,
        weight: f64,
    },
    HardEdge {
        sel: SelExpr,
    },
    SmoothEdge {
        sel: SelExpr,
    },
    FaceStrength {
        strength: FaceStrength,
        sel: SelExpr,
    },
    Revolve {
        profile: String,
        axis: AxisSpec,
        origin: Vec3,
        segments: usize,
        angle_rad: f64,
        cap: bool,
    },
    Sweep {
        profile: String,
        path: String,
        frame: SweepFrame,
        twist_rad: f64,
        scale_start: f64,
        scale_end: f64,
        cap: bool,
    },
    Group {
        name: String,
        sel: SelExpr,
    },
}

impl OpKind {
    pub fn is_topology_modifying(&self) -> bool {
        matches!(
            self,
            OpKind::Mirror { .. }
                | OpKind::Extrude { .. }
                | OpKind::Inset { .. }
                | OpKind::Bevel { .. }
                | OpKind::LoopCut { .. }
                | OpKind::Bridge { .. }
                | OpKind::Weld { .. }
                | OpKind::Subdivide { .. }
                | OpKind::Revolve { .. }
                | OpKind::Sweep { .. }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelDomain {
    Verts,
    Edges,
    Faces,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

#[derive(Debug, Clone)]
pub enum WherePred {
    NormalNear { dir: Vec3, tol_rad: f64 },
    InBox { min: Vec3, max: Vec3 },
    Coplanar { face_id: String, tol_rad: f64 },
    Area { op: CmpOp, value: f64 },
    DihedralAngle { op: CmpOp, rad: f64 },
    Boundary,
    Hard,
    Crease { op: CmpOp, value: f64 },
    Valence { op: CmpOp, value: usize },
}

#[derive(Debug, Clone)]
pub enum SelExpr {
    All,
    Id(String),
    EdgePair(String, String),
    Group(String),
    List(Vec<SelExpr>),
    DomainCast(SelDomain, Box<SelExpr>),
    Loop(Box<SelExpr>),
    Ring(Box<SelExpr>),
    Boundary(Box<SelExpr>),
    Grow(Box<SelExpr>, usize),
    Shrink(Box<SelExpr>, usize),
    Linked(Box<SelExpr>),
    Where {
        domain: SelDomain,
        preds: Vec<WherePred>,
    },
    Union(Box<SelExpr>, Box<SelExpr>),
    Diff(Box<SelExpr>, Box<SelExpr>),
    Intersect(Box<SelExpr>, Box<SelExpr>),
}
