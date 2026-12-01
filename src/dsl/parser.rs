//! Recursive-descent parser for `.blu` files with actionable error messages.

use std::fmt;

use crate::dsl::ast::*;
use crate::dsl::lexer::{Span, Token, TokenKind, tokenize};
use crate::math::Vec3;

#[derive(Debug, Clone)]
pub struct ParseError {
    pub span: Span,
    pub message: String,
    pub hint: Option<String>,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error[P001] parse_error at {}: {}", self.span, self.message)?;
        if let Some(h) = &self.hint {
            write!(f, "\n  = hint: {h}")?;
        }
        Ok(())
    }
}

pub fn parse_file(file: &str, src: &str) -> Result<AssetFile, ParseError> {
    let tokens = tokenize(file, src).map_err(|e| ParseError {
        span: e.span,
        message: e.message,
        hint: None,
    })?;
    let mut p = Parser { tokens, pos: 0 };
    p.parse_asset_file()
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek_at(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> Token {
        let t = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek().kind, TokenKind::Newline) {
            self.advance();
        }
    }

    fn at_stmt_end(&self) -> bool {
        matches!(
            self.peek().kind,
            TokenKind::Newline | TokenKind::RBrace | TokenKind::Eof
        )
    }

    fn err(&self, msg: impl Into<String>, hint: Option<String>) -> ParseError {
        ParseError {
            span: self.peek().span.clone(),
            message: msg.into(),
            hint,
        }
    }

    fn expect(&mut self, kind: &TokenKind, what: &str) -> Result<Token, ParseError> {
        if &self.peek().kind == kind {
            Ok(self.advance())
        } else {
            Err(self.err(
                format!("expected {what}, found {:?}", self.peek().kind),
                None,
            ))
        }
    }

    fn expect_ident(&mut self, what: &str) -> Result<(String, Span), ParseError> {
        match self.peek().kind.clone() {
            TokenKind::Ident(s) => {
                let sp = self.advance().span;
                Ok((s, sp))
            }
            _ => Err(self.err(
                format!("expected {what}, found {:?}", self.peek().kind),
                None,
            )),
        }
    }

    fn expect_keyword(&mut self, kw: &str) -> Result<Span, ParseError> {
        match &self.peek().kind {
            TokenKind::Ident(s) if s == kw => Ok(self.advance().span),
            _ => Err(self.err(
                format!("expected keyword '{kw}', found {:?}", self.peek().kind),
                None,
            )),
        }
    }

    fn peek_ident(&self) -> Option<&str> {
        match &self.peek().kind {
            TokenKind::Ident(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn parse_dotted_ident(&mut self, what: &str) -> Result<(String, Span), ParseError> {
        let (mut name, mut span) = self.expect_ident(what)?;
        while matches!(self.peek().kind, TokenKind::Dot) {
            self.advance();
            let (seg, sp2) = match self.peek().kind.clone() {
                TokenKind::Ident(s) => (s, self.advance().span),
                TokenKind::Number(n) if n.fract() == 0.0 && n >= 0.0 => {
                    (format!("{}", n as u64), self.advance().span)
                }
                _ => {
                    return Err(self.err(
                        "expected identifier or index after '.'",
                        Some("e.g. `ins_screen.inner.top.e1`".to_string()),
                    ));
                }
            };
            name.push('.');
            name.push_str(&seg);
            span = span.merge(&sp2);
        }
        Ok((name, span))
    }

    fn parse_number(&mut self) -> Result<f64, ParseError> {
        let sign = if matches!(self.peek().kind, TokenKind::Minus) {
            self.advance();
            -1.0
        } else if matches!(self.peek().kind, TokenKind::Plus) {
            self.advance();
            1.0
        } else {
            1.0
        };
        match self.peek().kind {
            TokenKind::Number(n) => {
                self.advance();
                Ok(sign * n)
            }
            _ => Err(self.err("expected number", None)),
        }
    }

    fn parse_usize(&mut self, what: &str) -> Result<usize, ParseError> {
        let sp = self.peek().span.clone();
        let n = self.parse_number()?;
        if n < 0.0 || n.fract() != 0.0 {
            return Err(ParseError {
                span: sp,
                message: format!("expected non-negative integer for {what}, found {n}"),
                hint: None,
            });
        }
        Ok(n as usize)
    }

    fn parse_i32(&mut self, what: &str) -> Result<i32, ParseError> {
        let sp = self.peek().span.clone();
        let n = self.parse_number()?;
        if n.fract() != 0.0 {
            return Err(ParseError {
                span: sp,
                message: format!("expected integer for {what}, found {n}"),
                hint: None,
            });
        }
        Ok(n as i32)
    }

    /// Parses an angle and returns radians. Supports `15deg`, `0.5rad`, or bare degrees.
    fn parse_angle_rad(&mut self) -> Result<f64, ParseError> {
        let v = self.parse_number()?;
        match self.peek_ident() {
            Some("deg") => {
                self.advance();
                Ok(v.to_radians())
            }
            Some("rad") => {
                self.advance();
                Ok(v)
            }
            _ => Ok(v.to_radians()),
        }
    }

    fn parse_bool(&mut self) -> Result<bool, ParseError> {
        match self.peek_ident() {
            Some("true") => {
                self.advance();
                Ok(true)
            }
            Some("false") => {
                self.advance();
                Ok(false)
            }
            _ => Err(self.err("expected 'true' or 'false'", None)),
        }
    }

    fn parse_vec2(&mut self) -> Result<[f64; 2], ParseError> {
        self.expect(&TokenKind::LBracket, "'['")?;
        let x = self.parse_number()?;
        self.expect(&TokenKind::Comma, "','")?;
        let y = self.parse_number()?;
        self.expect(&TokenKind::RBracket, "']'")?;
        Ok([x, y])
    }

    fn parse_vec3(&mut self) -> Result<Vec3, ParseError> {
        self.expect(&TokenKind::LBracket, "'['")?;
        let x = self.parse_number()?;
        self.expect(&TokenKind::Comma, "','")?;
        let y = self.parse_number()?;
        self.expect(&TokenKind::Comma, "','")?;
        let z = self.parse_number()?;
        self.expect(&TokenKind::RBracket, "']'")?;
        Ok(Vec3::new(x, y, z))
    }

    fn parse_vec3_angles_rad(&mut self) -> Result<Vec3, ParseError> {
        self.expect(&TokenKind::LBracket, "'['")?;
        let x = self.parse_angle_rad()?;
        self.expect(&TokenKind::Comma, "','")?;
        let y = self.parse_angle_rad()?;
        self.expect(&TokenKind::Comma, "','")?;
        let z = self.parse_angle_rad()?;
        self.expect(&TokenKind::RBracket, "']'")?;
        Ok(Vec3::new(x, y, z))
    }

    fn parse_scalar_or_vec3(&mut self) -> Result<Vec3, ParseError> {
        if matches!(self.peek().kind, TokenKind::LBracket) {
            self.parse_vec3()
        } else {
            let s = self.parse_number()?;
            Ok(Vec3::new(s, s, s))
        }
    }

    fn parse_asset_file(&mut self) -> Result<AssetFile, ParseError> {
        let mut asset = AssetFile {
            name: "unnamed".to_string(),
            tier: None,
            category: AssetCategory::Prop,
            materials: Vec::new(),
            profiles: Vec::new(),
            paths: Vec::new(),
            cameras: Vec::new(),
            submeshes: Vec::new(),
            instances: Vec::new(),
            lattices: Vec::new(),
        };

        self.skip_newlines();
        while !matches!(self.peek().kind, TokenKind::Eof) {
            let kw = match self.peek_ident() {
                Some(s) => s.to_string(),
                None => {
                    return Err(self.err(
                        format!("expected top-level declaration, found {:?}", self.peek().kind),
                        Some("valid declarations: asset, material, profile, path, camera, submesh, instance, lattice".to_string()),
                    ));
                }
            };
            match kw.as_str() {
                "asset" => self.parse_asset_header(&mut asset)?,
                "material" => asset.materials.push(self.parse_material()?),
                "profile" => asset.profiles.push(self.parse_profile()?),
                "path" => asset.paths.push(self.parse_path()?),
                "camera" => asset.cameras.push(self.parse_camera()?),
                "submesh" => asset.submeshes.push(self.parse_submesh()?),
                "instance" => asset.instances.push(self.parse_instance()?),
                "lattice" => asset.lattices.push(self.parse_asset_lattice()?),
                other => {
                    return Err(self.err(
                        format!("unknown top-level declaration '{other}'"),
                        Some("valid declarations: asset, material, profile, path, camera, submesh, instance, lattice".to_string()),
                    ));
                }
            }
            self.skip_newlines();
        }
        Ok(asset)
    }

    fn parse_asset_header(&mut self, asset: &mut AssetFile) -> Result<(), ParseError> {
        self.advance(); // asset
        match self.peek().kind.clone() {
            TokenKind::StringLit(s) | TokenKind::Ident(s) => {
                self.advance();
                asset.name = s;
            }
            _ => {
                return Err(self.err("expected asset name string or identifier", None));
            }
        }
        self.expect(&TokenKind::LBrace, "'{'")?;
        self.skip_newlines();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (k, _) = self.expect_ident("asset property")?;
            match k.as_str() {
                "tier" => {
                    let (mut t, _) = self.expect_ident("fidelity tier")?;
                    // Support `low-poly`
                    if t == "low" && matches!(self.peek().kind, TokenKind::Minus) {
                        self.advance();
                        let (p, _) = self.expect_ident("'poly'")?;
                        t = format!("{t}-{p}");
                    }
                    asset.tier = Some(t);
                }
                "category" => {
                    let (c, _) = self.expect_ident("asset category")?;
                    asset.category = match c.as_str() {
                        "prop" => AssetCategory::Prop,
                        "hero" => AssetCategory::Hero,
                        _ => {
                            return Err(self.err(
                                format!("unknown category '{c}'"),
                                Some("valid categories: prop, hero".to_string()),
                            ));
                        }
                    };
                }
                other => {
                    return Err(self.err(
                        format!("unknown asset property '{other}'"),
                        Some("valid properties: tier, category".to_string()),
                    ));
                }
            }
            self.skip_newlines();
        }
        self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(())
    }

    fn parse_material(&mut self) -> Result<MaterialDecl, ParseError> {
        let start = self.advance().span;
        let (name, _) = self.expect_ident("material name")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        self.skip_newlines();
        let mut base_color = [0.7, 0.7, 0.7];
        let mut metallic = 0.0;
        let mut roughness = 0.5;
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (k, _) = self.expect_ident("material property")?;
            if matches!(self.peek().kind, TokenKind::Eq) {
                self.advance();
            }
            match k.as_str() {
                "base_color" => {
                    let v = self.parse_vec3()?;
                    base_color = [v.x, v.y, v.z];
                }
                "metallic" => metallic = self.parse_number()?,
                "roughness" => roughness = self.parse_number()?,
                other => {
                    return Err(self.err(
                        format!("unknown material property '{other}'"),
                        Some("valid properties: base_color, metallic, roughness".to_string()),
                    ));
                }
            }
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(MaterialDecl {
            name,
            base_color,
            metallic,
            roughness,
            span: start.merge(&end),
        })
    }

    fn parse_profile(&mut self) -> Result<ProfileDecl, ParseError> {
        let start = self.advance().span;
        let (name, _) = self.expect_ident("profile name")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        self.skip_newlines();
        let mut points = Vec::new();
        let mut closed = false;
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (id, sp) = self.expect_ident("profile point id or 'closed'")?;
            if id == "closed" {
                if matches!(self.peek().kind, TokenKind::Eq) {
                    self.advance();
                }
                closed = self.parse_bool()?;
            } else {
                let pos = if matches!(self.peek().kind, TokenKind::LBracket) {
                    self.parse_vec2()?
                } else {
                    let x = self.parse_number()?;
                    let y = self.parse_number()?;
                    [x, y]
                };
                points.push(ProfilePoint { id, pos, span: sp });
            }
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(ProfileDecl {
            name,
            points,
            closed,
            span: start.merge(&end),
        })
    }

    fn parse_path(&mut self) -> Result<PathDecl, ParseError> {
        let start = self.advance().span;
        let (name, _) = self.expect_ident("path name")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        self.skip_newlines();
        let mut points = Vec::new();
        let mut closed = false;
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (id, sp) = self.expect_ident("path point id or 'closed'")?;
            if id == "closed" {
                if matches!(self.peek().kind, TokenKind::Eq) {
                    self.advance();
                }
                closed = self.parse_bool()?;
            } else {
                let pos = if matches!(self.peek().kind, TokenKind::LBracket) {
                    self.parse_vec3()?
                } else {
                    let x = self.parse_number()?;
                    let y = self.parse_number()?;
                    let z = self.parse_number()?;
                    Vec3::new(x, y, z)
                };
                points.push(PathPoint { id, pos, span: sp });
            }
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        Ok(PathDecl {
            name,
            points,
            closed,
            span: start.merge(&end),
        })
    }

    fn parse_camera(&mut self) -> Result<CameraDecl, ParseError> {
        let start = self.advance().span;
        let (name, _) = self.expect_ident("camera name")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        self.skip_newlines();
        let mut cam = CameraDecl {
            name,
            yaw_deg: 35.0,
            pitch_deg: 25.0,
            distance: None,
            target: None,
            fov_deg: 45.0,
            ortho: false,
            offset: [0.0, 0.0],
            span: start.clone(),
        };
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (k, _) = self.expect_ident("camera property")?;
            if matches!(self.peek().kind, TokenKind::Eq) {
                self.advance();
            }
            match k.as_str() {
                "yaw" => cam.yaw_deg = self.parse_angle_rad()?.to_degrees(),
                "pitch" => cam.pitch_deg = self.parse_angle_rad()?.to_degrees(),
                "distance" => cam.distance = Some(self.parse_number()?),
                "target" => cam.target = Some(self.parse_vec3()?),
                "fov" => cam.fov_deg = self.parse_angle_rad()?.to_degrees(),
                "ortho" => cam.ortho = self.parse_bool()?,
                "offset" => cam.offset = self.parse_vec2()?,
                other => {
                    return Err(self.err(format!("unknown camera property '{other}'"), None));
                }
            }
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        cam.span = start.merge(&end);
        Ok(cam)
    }

    fn parse_instance(&mut self) -> Result<InstanceDecl, ParseError> {
        let start = self.advance().span;
        let (name, _) = self.expect_ident("instance name")?;
        self.expect_keyword("of")?;
        let (submesh, _) = self.expect_ident("target submesh name")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        self.skip_newlines();
        let mut inst = InstanceDecl {
            name,
            submesh,
            pos: Vec3::ZERO,
            rot_rad: Vec3::ZERO,
            scale: Vec3::ONE,
            material: None,
            span: start.clone(),
        };
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (k, _) = self.expect_ident("instance property")?;
            if matches!(self.peek().kind, TokenKind::Eq) {
                self.advance();
            }
            match k.as_str() {
                "pos" | "translate" => inst.pos = self.parse_vec3()?,
                "rot" | "rotate" => inst.rot_rad = self.parse_vec3_angles_rad()?,
                "scale" => inst.scale = self.parse_scalar_or_vec3()?,
                "material" => inst.material = Some(self.expect_ident("material name")?.0),
                other => {
                    return Err(self.err(
                        format!("unknown instance property '{other}'"),
                        Some("valid properties: pos, rot, scale, material".to_string()),
                    ));
                }
            }
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        inst.span = start.merge(&end);
        Ok(inst)
    }

    fn parse_asset_lattice(&mut self) -> Result<AssetLatticeDecl, ParseError> {
        let start = self.advance().span;
        let (name, _) = self.expect_ident("lattice name")?;
        let (target, res, interp, bounds, edits, end) = self.parse_lattice_body(&name, true)?;
        Ok(AssetLatticeDecl {
            name,
            target,
            res,
            interp,
            bounds,
            edits,
            span: start.merge(&end),
        })
    }

    #[allow(clippy::type_complexity)]
    fn parse_lattice_body(
        &mut self,
        lattice_name: &str,
        asset_level: bool,
    ) -> Result<
        (
            LatticeTarget,
            [usize; 3],
            LatticeInterp,
            LatticeBounds,
            Vec<LatticeEdit>,
            Span,
        ),
        ParseError,
    > {
        self.expect(&TokenKind::LBrace, "'{'")?;
        self.skip_newlines();
        let mut target = LatticeTarget::All;
        let mut res = [2, 2, 2];
        let mut interp = LatticeInterp::BSpline;
        let mut bounds = LatticeBounds::Fit { pad: 0.0 };
        let mut edits = Vec::new();
        let mut explicit_min: Option<Vec3> = None;
        let mut explicit_max: Option<Vec3> = None;

        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (kw, sp) = self.expect_ident("lattice directive")?;
            match kw.as_str() {
                "target" => {
                    if matches!(self.peek().kind, TokenKind::Eq) {
                        self.advance();
                    }
                    if self.peek_ident() == Some("all") {
                        self.advance();
                        target = LatticeTarget::All;
                    } else if asset_level && matches!(self.peek().kind, TokenKind::LBracket) {
                        self.advance();
                        let mut subs = Vec::new();
                        while !matches!(self.peek().kind, TokenKind::RBracket | TokenKind::Eof) {
                            subs.push(self.expect_ident("submesh name")?.0);
                            if matches!(self.peek().kind, TokenKind::Comma) {
                                self.advance();
                            }
                        }
                        self.expect(&TokenKind::RBracket, "']'")?;
                        target = LatticeTarget::Submeshes(subs);
                    } else if asset_level
                        && matches!(self.peek().kind, TokenKind::Ident(_))
                        && !matches!(
                            self.peek_ident(),
                            Some("faces" | "verts" | "edges" | "where" | "loop" | "ring")
                        )
                    {
                        target = LatticeTarget::Submeshes(vec![self.expect_ident("submesh name")?.0]);
                    } else {
                        target = LatticeTarget::Selection(self.parse_sel_expr()?);
                    }
                }
                "res" => {
                    if matches!(self.peek().kind, TokenKind::Eq) {
                        self.advance();
                    }
                    self.expect(&TokenKind::LBracket, "'['")?;
                    let u = self.parse_usize("u resolution")?;
                    self.expect(&TokenKind::Comma, "','")?;
                    let v = self.parse_usize("v resolution")?;
                    self.expect(&TokenKind::Comma, "','")?;
                    let w = self.parse_usize("w resolution")?;
                    self.expect(&TokenKind::RBracket, "']'")?;
                    res = [u, v, w];
                }
                "interp" => {
                    if matches!(self.peek().kind, TokenKind::Eq) {
                        self.advance();
                    }
                    let (m, _) = self.expect_ident("interpolation mode")?;
                    interp = match m.as_str() {
                        "linear" => LatticeInterp::Linear,
                        "bspline" => LatticeInterp::BSpline,
                        _ => {
                            return Err(self.err(
                                format!("unknown lattice interpolation '{m}'"),
                                Some("valid options: linear, bspline".to_string()),
                            ));
                        }
                    };
                }
                "fit" => {
                    let _ = self.expect_ident("'bounds'")?;
                    let mut pad = 0.0;
                    if self.peek_ident() == Some("pad") {
                        self.advance();
                        self.expect(&TokenKind::Eq, "'='")?;
                        pad = self.parse_number()?;
                    }
                    bounds = LatticeBounds::Fit { pad };
                }
                "min" => {
                    if matches!(self.peek().kind, TokenKind::Eq) {
                        self.advance();
                    }
                    explicit_min = Some(self.parse_vec3()?);
                    if self.peek_ident() == Some("max") {
                        self.advance();
                        if matches!(self.peek().kind, TokenKind::Eq) {
                            self.advance();
                        }
                        explicit_max = Some(self.parse_vec3()?);
                    }
                }
                "max" => {
                    if matches!(self.peek().kind, TokenKind::Eq) {
                        self.advance();
                    }
                    explicit_max = Some(self.parse_vec3()?);
                }
                "move" => {
                    let sel = self.parse_lattice_point_sel(lattice_name)?;
                    let mut delta = Vec3::ZERO;
                    let mut params = TransformParams::default();
                    while !self.at_stmt_end() {
                        let (k, _) = self.expect_ident("move parameter")?;
                        self.expect(&TokenKind::Eq, "'='")?;
                        match k.as_str() {
                            "delta" => delta = self.parse_vec3()?,
                            "pivot" => params.pivot = self.parse_pivot()?,
                            "orient" => params.orient = self.parse_orient()?,
                            "falloff" => params.falloff = Some(self.parse_falloff()?),
                            other => {
                                return Err(self.err(
                                    format!("unknown lattice move param '{other}'"),
                                    None,
                                ));
                            }
                        }
                    }
                    edits.push(LatticeEdit {
                        kind: LatticeEditKind::Move { sel, delta, params },
                        span: sp,
                    });
                }
                "rotate" => {
                    let sel = self.parse_lattice_point_sel(lattice_name)?;
                    let mut axis = AxisSpec::Y;
                    let mut angle_rad = 0.0;
                    let mut params = TransformParams::default();
                    while !self.at_stmt_end() {
                        let (k, _) = self.expect_ident("rotate parameter")?;
                        self.expect(&TokenKind::Eq, "'='")?;
                        match k.as_str() {
                            "axis" => axis = self.parse_axis()?,
                            "angle" => angle_rad = self.parse_angle_rad()?,
                            "pivot" => params.pivot = self.parse_pivot()?,
                            "orient" => params.orient = self.parse_orient()?,
                            "falloff" => params.falloff = Some(self.parse_falloff()?),
                            other => {
                                return Err(self.err(
                                    format!("unknown lattice rotate param '{other}'"),
                                    None,
                                ));
                            }
                        }
                    }
                    edits.push(LatticeEdit {
                        kind: LatticeEditKind::Rotate {
                            sel,
                            axis,
                            angle_rad,
                            params,
                        },
                        span: sp,
                    });
                }
                "scale" => {
                    let sel = self.parse_lattice_point_sel(lattice_name)?;
                    let mut factor = Vec3::ONE;
                    let mut params = TransformParams::default();
                    while !self.at_stmt_end() {
                        let (k, _) = self.expect_ident("scale parameter")?;
                        self.expect(&TokenKind::Eq, "'='")?;
                        match k.as_str() {
                            "factor" => factor = self.parse_scalar_or_vec3()?,
                            "pivot" => params.pivot = self.parse_pivot()?,
                            "orient" => params.orient = self.parse_orient()?,
                            "falloff" => params.falloff = Some(self.parse_falloff()?),
                            other => {
                                return Err(self.err(
                                    format!("unknown lattice scale param '{other}'"),
                                    None,
                                ));
                            }
                        }
                    }
                    edits.push(LatticeEdit {
                        kind: LatticeEditKind::Scale {
                            sel,
                            factor,
                            params,
                        },
                        span: sp,
                    });
                }
                "align" | "flatten" => {
                    let sel = self.parse_lattice_point_sel(lattice_name)?;
                    let mut plane = PlaneSpec::BestFit;
                    let mut offset = 0.0;
                    let mut params = TransformParams::default();
                    while !self.at_stmt_end() {
                        let (k, _) = self.expect_ident("align parameter")?;
                        self.expect(&TokenKind::Eq, "'='")?;
                        match k.as_str() {
                            "plane" => plane = self.parse_plane()?,
                            "offset" => offset = self.parse_number()?,
                            "falloff" => params.falloff = Some(self.parse_falloff()?),
                            other => {
                                return Err(self.err(
                                    format!("unknown lattice align param '{other}'"),
                                    None,
                                ));
                            }
                        }
                    }
                    edits.push(LatticeEdit {
                        kind: LatticeEditKind::Align {
                            sel,
                            plane,
                            offset,
                            params,
                        },
                        span: sp,
                    });
                }
                other => {
                    return Err(self.err(
                        format!("unknown lattice statement '{other}'"),
                        Some("valid: target, res, interp, fit, min, max, move, rotate, scale, align".to_string()),
                    ));
                }
            }
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        if let (Some(min), Some(max)) = (explicit_min, explicit_max) {
            bounds = LatticeBounds::Explicit { min, max };
        }
        Ok((target, res, interp, bounds, edits, end))
    }

    fn parse_lattice_point_sel(&mut self, default_name: &str) -> Result<LatticePointSel, ParseError> {
        let (name, start) = if matches!(self.peek().kind, TokenKind::LBracket) {
            (default_name.to_string(), self.peek().span.clone())
        } else {
            self.expect_ident("lattice name")?
        };
        self.expect(&TokenKind::LBracket, "'['")?;
        let u = self.parse_lattice_index()?;
        self.expect(&TokenKind::Comma, "','")?;
        let v = self.parse_lattice_index()?;
        self.expect(&TokenKind::Comma, "','")?;
        let w = self.parse_lattice_index()?;
        let end = self.expect(&TokenKind::RBracket, "']'")?.span;
        Ok(LatticePointSel {
            lattice_name: name,
            u,
            v,
            w,
            span: start.merge(&end),
        })
    }

    fn parse_lattice_index(&mut self) -> Result<LatticeIndex, ParseError> {
        if matches!(self.peek().kind, TokenKind::Star) {
            self.advance();
            return Ok(LatticeIndex::All);
        }
        let a = self.parse_usize("lattice index")?;
        if matches!(self.peek().kind, TokenKind::DotDot) {
            self.advance();
            let b = self.parse_usize("lattice range end")?;
            Ok(LatticeIndex::Range(a, b))
        } else {
            Ok(LatticeIndex::Single(a))
        }
    }

    fn parse_submesh(&mut self) -> Result<SubmeshDecl, ParseError> {
        let start = self.advance().span;
        let (name, _) = self.expect_ident("submesh name")?;
        self.expect(&TokenKind::LBrace, "'{'")?;
        self.skip_newlines();

        let mut sub = SubmeshDecl {
            name,
            topology: TopologyIntent::Closed,
            allow_boundary_loops: None,
            allow_boundary_sel: None,
            material: None,
            shading: ShadingConfig::default(),
            vertices: Vec::new(),
            faces: Vec::new(),
            ops: Vec::new(),
            span: start.clone(),
        };

        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            // Check for `op_name: <op>` prefix
            if matches!(self.peek().kind, TokenKind::Ident(_))
                && matches!(self.peek_at(1).kind, TokenKind::Colon)
            {
                let (op_id, op_span) = self.expect_ident("operation id")?;
                self.advance(); // ':'
                let op = self.parse_op(Some(op_id), op_span)?;
                sub.ops.push(op);
                self.skip_newlines();
                continue;
            }

            let kw = match self.peek_ident() {
                Some(s) => s.to_string(),
                None => {
                    return Err(self.err(
                        format!("unexpected token in submesh: {:?}", self.peek().kind),
                        None,
                    ));
                }
            };

            match kw.as_str() {
                "topology" => {
                    self.advance();
                    let (t, _) = self.expect_ident("topology intent")?;
                    sub.topology = match t.as_str() {
                        "closed" => TopologyIntent::Closed,
                        "open" => TopologyIntent::Open,
                        _ => {
                            return Err(self.err(
                                format!("unknown topology intent '{t}'"),
                                Some("valid options: closed, open".to_string()),
                            ));
                        }
                    };
                }
                "allow_boundary_loops" => {
                    self.advance();
                    if matches!(self.peek().kind, TokenKind::Eq) {
                        self.advance();
                    }
                    sub.allow_boundary_loops = Some(self.parse_usize("boundary loop count")?);
                }
                "allow_boundary" => {
                    self.advance();
                    sub.allow_boundary_sel = Some(self.parse_sel_expr()?);
                }
                "material" => {
                    self.advance();
                    sub.material = Some(self.expect_ident("material name")?.0);
                }
                "shading" => {
                    self.advance();
                    sub.shading = self.parse_shading()?;
                }
                "v" => {
                    let sp = self.advance().span;
                    let (id, _) = self.expect_ident("vertex id")?;
                    let x = self.parse_number()?;
                    let y = self.parse_number()?;
                    let z = self.parse_number()?;
                    sub.vertices.push(VertexDecl {
                        id,
                        pos: Vec3::new(x, y, z),
                        span: sp,
                    });
                }
                "f" => {
                    let sp = self.advance().span;
                    let (id, _) = self.expect_ident("face id")?;
                    let mut verts = Vec::new();
                    while !self.at_stmt_end() {
                        let (vid, _) = self.expect_ident("vertex id")?;
                        verts.push(vid);
                    }
                    if verts.len() != 3 && verts.len() != 4 {
                        return Err(ParseError {
                            span: sp,
                            message: format!(
                                "face '{id}' has {} vertices; only triangles (3) and quads (4) are allowed",
                                verts.len()
                            ),
                            hint: Some("split n-gons into quads or triangles".to_string()),
                        });
                    }
                    sub.faces.push(FaceDecl {
                        id,
                        verts,
                        span: sp,
                    });
                }
                // Reject forbidden shape primitives with an explicit anti-laziness diagnostic!
                "box" | "cube" | "sphere" | "cylinder" | "torus" | "plane" | "capsule" | "cone"
                | "icosphere" | "uvsphere" => {
                    return Err(self.err(
                        format!("shape primitive '{kw}' is forbidden by blunder"),
                        Some("author explicit vertices (`v`) and faces (`f`), or use `revolve`/`sweep` with an authored profile".to_string()),
                    ));
                }
                _ => {
                    let sp = self.peek().span.clone();
                    let op = self.parse_op(None, sp)?;
                    sub.ops.push(op);
                }
            }
            self.skip_newlines();
        }
        let end = self.expect(&TokenKind::RBrace, "'}'")?.span;
        sub.span = start.merge(&end);
        Ok(sub)
    }

    fn parse_shading(&mut self) -> Result<ShadingConfig, ParseError> {
        self.expect(&TokenKind::LBrace, "'{'")?;
        self.skip_newlines();
        let mut cfg = ShadingConfig::default();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (k, _) = self.expect_ident("shading property")?;
            if matches!(self.peek().kind, TokenKind::Eq) {
                self.advance();
            }
            match k.as_str() {
                "normals" => {
                    let (m, _) = self.expect_ident("normals mode")?;
                    cfg.normals = match m.as_str() {
                        "flat" => NormalMode::Flat,
                        "smooth" => NormalMode::Smooth,
                        "weighted" => NormalMode::Weighted,
                        _ => {
                            return Err(self.err(
                                format!("unknown normals mode '{m}'"),
                                Some("valid options: flat, smooth, weighted".to_string()),
                            ));
                        }
                    };
                }
                "weight" => {
                    let (w, _) = self.expect_ident("normal weight")?;
                    cfg.weight = match w.as_str() {
                        "area" => NormalWeight::Area,
                        "angle" => NormalWeight::Angle,
                        "area_angle" => NormalWeight::AreaAngle,
                        _ => {
                            return Err(self.err(
                                format!("unknown normal weight '{w}'"),
                                Some("valid options: area, angle, area_angle".to_string()),
                            ));
                        }
                    };
                }
                "auto_smooth" => {
                    cfg.auto_smooth_deg = Some(self.parse_angle_rad()?.to_degrees());
                }
                other => {
                    return Err(self.err(format!("unknown shading property '{other}'"), None));
                }
            }
            self.skip_newlines();
        }
        self.expect(&TokenKind::RBrace, "'}'")?;
        Ok(cfg)
    }

    fn parse_op(&mut self, id: Option<String>, start_span: Span) -> Result<OpStmt, ParseError> {
        let (kw, kw_span) = self.expect_ident("operation keyword")?;
        let span = start_span.merge(&kw_span);
        let kind = match kw.as_str() {
            "mirror" => {
                let mut plane = AxisPlane::X;
                let mut offset = 0.0;
                let mut weld_tol = 1e-4;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("mirror param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "plane" => {
                            let (ax, _) = self.expect_ident("plane axis")?;
                            plane = match ax.as_str() {
                                "x" => AxisPlane::X,
                                "y" => AxisPlane::Y,
                                "z" => AxisPlane::Z,
                                _ => {
                                    return Err(self.err(
                                        format!("unknown mirror plane '{ax}'"),
                                        Some("valid planes: x, y, z".to_string()),
                                    ));
                                }
                            };
                        }
                        "offset" => offset = self.parse_number()?,
                        "weld_tol" => weld_tol = self.parse_number()?,
                        other => return Err(self.err(format!("unknown mirror param '{other}'"), None)),
                    }
                }
                OpKind::Mirror {
                    plane,
                    offset,
                    weld_tol,
                }
            }
            "transform" => {
                let mut translate = Vec3::ZERO;
                let mut rotate_rad = Vec3::ZERO;
                let mut scale = Vec3::ONE;
                let mut pivot = PivotSpec::Origin;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("transform param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "translate" | "pos" => translate = self.parse_vec3()?,
                        "rotate" | "rot" => rotate_rad = self.parse_vec3_angles_rad()?,
                        "scale" => scale = self.parse_scalar_or_vec3()?,
                        "pivot" => pivot = self.parse_pivot()?,
                        other => {
                            return Err(self.err(format!("unknown transform param '{other}'"), None));
                        }
                    }
                }
                OpKind::Transform {
                    translate,
                    rotate_rad,
                    scale,
                    pivot,
                }
            }
            "move" => {
                let sel = self.parse_sel_expr()?;
                let mut delta = None;
                let mut along_normal = false;
                let mut dist = 0.0;
                let mut mode = NormalMoveMode::Average;
                let mut params = TransformParams::default();
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("move param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "delta" => delta = Some(self.parse_vec3()?),
                        "along" => {
                            let (a, _) = self.expect_ident("'normal'")?;
                            if a == "normal" {
                                along_normal = true;
                            } else {
                                return Err(self.err(
                                    format!("unknown along target '{a}'"),
                                    Some("use `along=normal` or `delta=[x,y,z]`".to_string()),
                                ));
                            }
                        }
                        "dist" => dist = self.parse_number()?,
                        "mode" => {
                            let (m, _) = self.expect_ident("normal move mode")?;
                            mode = match m.as_str() {
                                "average" => NormalMoveMode::Average,
                                "individual" => NormalMoveMode::Individual,
                                _ => {
                                    return Err(self.err(
                                        format!("unknown move mode '{m}'"),
                                        Some("valid: average, individual".to_string()),
                                    ));
                                }
                            };
                        }
                        "pivot" => params.pivot = self.parse_pivot()?,
                        "orient" => params.orient = self.parse_orient()?,
                        "falloff" => params.falloff = Some(self.parse_falloff()?),
                        other => return Err(self.err(format!("unknown move param '{other}'"), None)),
                    }
                }
                OpKind::Move {
                    sel,
                    delta,
                    along_normal: if along_normal { Some((dist, mode)) } else { None },
                    params,
                }
            }
            "rotate" => {
                let sel = self.parse_sel_expr()?;
                let mut axis = AxisSpec::Y;
                let mut angle_rad = 0.0;
                let mut params = TransformParams::default();
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("rotate param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "axis" => axis = self.parse_axis()?,
                        "angle" => angle_rad = self.parse_angle_rad()?,
                        "pivot" => params.pivot = self.parse_pivot()?,
                        "orient" => params.orient = self.parse_orient()?,
                        "falloff" => params.falloff = Some(self.parse_falloff()?),
                        other => return Err(self.err(format!("unknown rotate param '{other}'"), None)),
                    }
                }
                OpKind::Rotate {
                    sel,
                    axis,
                    angle_rad,
                    params,
                }
            }
            "scale" => {
                let sel = self.parse_sel_expr()?;
                let mut factor = Vec3::ONE;
                let mut params = TransformParams::default();
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("scale param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "factor" => factor = self.parse_scalar_or_vec3()?,
                        "pivot" => params.pivot = self.parse_pivot()?,
                        "orient" => params.orient = self.parse_orient()?,
                        "falloff" => params.falloff = Some(self.parse_falloff()?),
                        other => return Err(self.err(format!("unknown scale param '{other}'"), None)),
                    }
                }
                OpKind::Scale {
                    sel,
                    factor,
                    params,
                }
            }
            "slide" => {
                let sel = self.parse_sel_expr()?;
                let mut amount = 0.0;
                let mut dir = None;
                let mut toward = None;
                let mut clamp = true;
                let mut params = TransformParams::default();
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("slide param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "amount" | "factor" => amount = self.parse_number()?,
                        "dir" => dir = Some(self.parse_vec3()?),
                        "toward" => toward = Some(self.parse_dotted_ident("target vertex")?.0),
                        "clamp" => clamp = self.parse_bool()?,
                        "falloff" => params.falloff = Some(self.parse_falloff()?),
                        other => return Err(self.err(format!("unknown slide param '{other}'"), None)),
                    }
                }
                OpKind::Slide {
                    sel,
                    amount,
                    dir,
                    toward,
                    clamp,
                    params,
                }
            }
            "align" | "flatten" => {
                let sel = self.parse_sel_expr()?;
                let mut plane = PlaneSpec::BestFit;
                let mut offset = 0.0;
                let mut params = TransformParams::default();
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("align param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "plane" => plane = self.parse_plane()?,
                        "offset" => offset = self.parse_number()?,
                        "falloff" => params.falloff = Some(self.parse_falloff()?),
                        other => return Err(self.err(format!("unknown align param '{other}'"), None)),
                    }
                }
                OpKind::Align {
                    sel,
                    plane,
                    offset,
                    params,
                }
            }
            "lattice" => {
                let lat_name = if let Some(ref existing) = id {
                    existing.clone()
                } else if matches!(self.peek().kind, TokenKind::Ident(_)) {
                    self.expect_ident("lattice name")?.0
                } else {
                    "lattice".to_string()
                };
                let (target, res, interp, bounds, edits, _) =
                    self.parse_lattice_body(&lat_name, false)?;
                OpKind::Lattice {
                    name: lat_name,
                    target,
                    res,
                    interp,
                    bounds,
                    edits,
                }
            }
            "extrude" => {
                let sel = self.parse_sel_expr()?;
                let mut dist = 0.0;
                let mut dir = None;
                let mut mode = RegionMode::Region;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("extrude param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "dist" | "distance" => dist = self.parse_number()?,
                        "dir" => {
                            if self.peek_ident() == Some("normal") {
                                self.advance();
                                dir = None;
                            } else {
                                dir = Some(self.parse_vec3()?);
                            }
                        }
                        "mode" => {
                            let (m, _) = self.expect_ident("extrude mode")?;
                            mode = match m.as_str() {
                                "region" => RegionMode::Region,
                                "individual" => RegionMode::Individual,
                                _ => {
                                    return Err(self.err(
                                        format!("unknown extrude mode '{m}'"),
                                        Some("valid: region, individual".to_string()),
                                    ));
                                }
                            };
                        }
                        other => return Err(self.err(format!("unknown extrude param '{other}'"), None)),
                    }
                }
                OpKind::Extrude {
                    sel,
                    dist,
                    dir,
                    mode,
                }
            }
            "inset" => {
                let sel = self.parse_sel_expr()?;
                let mut amount = 0.01;
                let mut depth = 0.0;
                let mut mode = RegionMode::Region;
                let mut boundary = InsetBoundaryMode::Inset;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("inset param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "amount" | "thickness" => amount = self.parse_number()?,
                        "depth" => depth = self.parse_number()?,
                        "mode" => {
                            let (m, _) = self.expect_ident("inset mode")?;
                            mode = match m.as_str() {
                                "region" => RegionMode::Region,
                                "individual" => RegionMode::Individual,
                                _ => return Err(self.err(format!("unknown inset mode '{m}'"), None)),
                            };
                        }
                        "boundary" => {
                            let (b, _) = self.expect_ident("inset boundary mode")?;
                            boundary = match b.as_str() {
                                "inset" => InsetBoundaryMode::Inset,
                                "keep" => InsetBoundaryMode::Keep,
                                _ => return Err(self.err(format!("unknown boundary mode '{b}'"), None)),
                            };
                        }
                        other => return Err(self.err(format!("unknown inset param '{other}'"), None)),
                    }
                }
                OpKind::Inset {
                    sel,
                    amount,
                    depth,
                    mode,
                    boundary,
                }
            }
            "bevel" => {
                let sel = self.parse_sel_expr()?;
                let mut width = 0.01;
                let mut segments = 1usize;
                let mut profile = 0.5;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("bevel param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "width" => width = self.parse_number()?,
                        "segments" => segments = self.parse_usize("bevel segments")?.max(1),
                        "profile" => profile = self.parse_number()?,
                        other => return Err(self.err(format!("unknown bevel param '{other}'"), None)),
                    }
                }
                OpKind::Bevel {
                    sel,
                    width,
                    segments,
                    profile,
                }
            }
            "loop_cut" => {
                let sel = self.parse_sel_expr()?;
                let mut cuts = 1usize;
                let mut offset = 0.0;
                let mut slide = 0.0;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("loop_cut param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "cuts" => cuts = self.parse_usize("cuts")?.max(1),
                        "offset" => offset = self.parse_number()?,
                        "slide" => slide = self.parse_number()?,
                        other => {
                            return Err(self.err(format!("unknown loop_cut param '{other}'"), None));
                        }
                    }
                }
                OpKind::LoopCut {
                    sel,
                    cuts,
                    offset,
                    slide,
                }
            }
            "bridge" => {
                let loop_a = self.parse_sel_expr()?;
                let loop_b = self.parse_sel_expr()?;
                let mut segments = 1usize;
                let mut twist = 0i32;
                let mut interp = BridgeInterp::Linear;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("bridge param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "segments" => segments = self.parse_usize("bridge segments")?.max(1),
                        "twist" => twist = self.parse_i32("bridge twist")?,
                        "interp" => {
                            let (m, _) = self.expect_ident("bridge interp")?;
                            interp = match m.as_str() {
                                "linear" => BridgeInterp::Linear,
                                "smooth" => BridgeInterp::Smooth,
                                _ => return Err(self.err(format!("unknown bridge interp '{m}'"), None)),
                            };
                        }
                        other => return Err(self.err(format!("unknown bridge param '{other}'"), None)),
                    }
                }
                OpKind::Bridge {
                    loop_a,
                    loop_b,
                    segments,
                    twist,
                    interp,
                }
            }
            "weld" | "merge" => {
                let sel = self.parse_sel_expr()?;
                let mut distance = 1e-4;
                let mut mode = WeldMode::ByDistance;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("weld param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "distance" | "tol" => distance = self.parse_number()?,
                        "mode" => {
                            let (m, _) = self.expect_ident("weld mode")?;
                            mode = match m.as_str() {
                                "by_distance" => WeldMode::ByDistance,
                                "center" => WeldMode::Center,
                                "first" => WeldMode::First,
                                "last" => WeldMode::Last,
                                "target" => {
                                    self.expect(&TokenKind::LParen, "'('")?;
                                    let (tid, _) = self.parse_dotted_ident("target vertex")?;
                                    self.expect(&TokenKind::RParen, "')'")?;
                                    WeldMode::Target(tid)
                                }
                                _ => return Err(self.err(format!("unknown weld mode '{m}'"), None)),
                            };
                        }
                        other => return Err(self.err(format!("unknown weld param '{other}'"), None)),
                    }
                }
                OpKind::Weld {
                    sel,
                    distance,
                    mode,
                }
            }
            "subdivide" => {
                let mut levels = 1usize;
                let mut boundary = SubdivBoundary::Smooth;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("subdivide param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "levels" => levels = self.parse_usize("subdivision levels")?,
                        "boundary" => {
                            let (b, _) = self.expect_ident("boundary mode")?;
                            boundary = match b.as_str() {
                                "smooth" => SubdivBoundary::Smooth,
                                "keep_corners" => SubdivBoundary::KeepCorners,
                                _ => {
                                    return Err(self.err(
                                        format!("unknown subdivide boundary mode '{b}'"),
                                        None,
                                    ));
                                }
                            };
                        }
                        other => {
                            return Err(self.err(format!("unknown subdivide param '{other}'"), None));
                        }
                    }
                }
                OpKind::Subdivide { levels, boundary }
            }
            "crease" => {
                let sel = self.parse_sel_expr()?;
                let mut weight = 1.0;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("crease param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "weight" => weight = self.parse_number()?,
                        other => return Err(self.err(format!("unknown crease param '{other}'"), None)),
                    }
                }
                OpKind::Crease { sel, weight }
            }
            "hard_edge" => {
                let sel = self.parse_sel_expr()?;
                OpKind::HardEdge { sel }
            }
            "smooth_edge" => {
                let sel = self.parse_sel_expr()?;
                OpKind::SmoothEdge { sel }
            }
            "face_strength" => {
                let (s, _) = self.expect_ident("face strength")?;
                let strength = match s.as_str() {
                    "strong" => FaceStrength::Strong,
                    "medium" => FaceStrength::Medium,
                    "weak" => FaceStrength::Weak,
                    _ => {
                        return Err(self.err(
                            format!("unknown face strength '{s}'"),
                            Some("valid: strong, medium, weak".to_string()),
                        ));
                    }
                };
                let sel = self.parse_sel_expr()?;
                OpKind::FaceStrength { strength, sel }
            }
            "revolve" => {
                let mut profile = String::new();
                let mut axis = AxisSpec::Y;
                let mut origin = Vec3::ZERO;
                let mut segments = 24usize;
                let mut angle_rad = std::f64::consts::TAU;
                let mut cap = true;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("revolve param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "profile" => profile = self.expect_ident("profile name")?.0,
                        "axis" => axis = self.parse_axis()?,
                        "origin" => origin = self.parse_vec3()?,
                        "segments" => segments = self.parse_usize("revolve segments")?.max(3),
                        "angle" => angle_rad = self.parse_angle_rad()?,
                        "cap" => cap = self.parse_bool()?,
                        other => return Err(self.err(format!("unknown revolve param '{other}'"), None)),
                    }
                }
                if profile.is_empty() {
                    return Err(self.err("revolve requires `profile=<name>`", None));
                }
                OpKind::Revolve {
                    profile,
                    axis,
                    origin,
                    segments,
                    angle_rad,
                    cap,
                }
            }
            "sweep" => {
                let mut profile = String::new();
                let mut path = String::new();
                let mut frame = SweepFrame::Rmf;
                let mut twist_rad = 0.0;
                let mut scale_start = 1.0;
                let mut scale_end = 1.0;
                let mut cap = true;
                while !self.at_stmt_end() {
                    let (k, _) = self.expect_ident("sweep param")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match k.as_str() {
                        "profile" => profile = self.expect_ident("profile name")?.0,
                        "path" => path = self.expect_ident("path name")?.0,
                        "frame" => {
                            let (f, _) = self.expect_ident("sweep frame")?;
                            frame = match f.as_str() {
                                "rmf" => SweepFrame::Rmf,
                                "up" => {
                                    self.expect(&TokenKind::LParen, "'('")?;
                                    let v = self.parse_vec3()?;
                                    self.expect(&TokenKind::RParen, "')'")?;
                                    SweepFrame::Up(v)
                                }
                                _ => {
                                    return Err(self.err(
                                        format!("unknown sweep frame '{f}'"),
                                        Some("valid: rmf, up([x,y,z])".to_string()),
                                    ));
                                }
                            };
                        }
                        "twist" => twist_rad = self.parse_angle_rad()?,
                        "scale_start" => scale_start = self.parse_number()?,
                        "scale_end" => scale_end = self.parse_number()?,
                        "cap" => cap = self.parse_bool()?,
                        other => return Err(self.err(format!("unknown sweep param '{other}'"), None)),
                    }
                }
                if profile.is_empty() || path.is_empty() {
                    return Err(self.err("sweep requires both `profile=<name>` and `path=<name>`", None));
                }
                OpKind::Sweep {
                    profile,
                    path,
                    frame,
                    twist_rad,
                    scale_start,
                    scale_end,
                    cap,
                }
            }
            "group" => {
                self.expect(&TokenKind::At, "'@'")?;
                let (name, _) = self.parse_dotted_ident("group name")?;
                self.expect(&TokenKind::Eq, "'='")?;
                let sel = self.parse_sel_expr()?;
                OpKind::Group { name, sel }
            }
            other => {
                return Err(self.err(
                    format!("unknown operation '{other}'"),
                    Some("valid operations: mirror, transform, move, rotate, scale, slide, align, flatten, lattice, extrude, inset, bevel, loop_cut, bridge, weld, merge, subdivide, crease, hard_edge, smooth_edge, face_strength, revolve, sweep, group".to_string()),
                ));
            }
        };

        Ok(OpStmt { id, kind, span })
    }

    fn parse_pivot(&mut self) -> Result<PivotSpec, ParseError> {
        let (k, _) = self.expect_ident("pivot")?;
        match k.as_str() {
            "origin" => Ok(PivotSpec::Origin),
            "center" => Ok(PivotSpec::Center),
            "bbox" => Ok(PivotSpec::Bbox),
            "individual" => Ok(PivotSpec::Individual),
            "vertex" => {
                self.expect(&TokenKind::LParen, "'('")?;
                let (vid, _) = self.parse_dotted_ident("vertex id")?;
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(PivotSpec::Vertex(vid))
            }
            "point" => {
                self.expect(&TokenKind::LParen, "'('")?;
                let p = if matches!(self.peek().kind, TokenKind::LBracket) {
                    self.parse_vec3()?
                } else {
                    let x = self.parse_number()?;
                    self.expect(&TokenKind::Comma, "','")?;
                    let y = self.parse_number()?;
                    self.expect(&TokenKind::Comma, "','")?;
                    let z = self.parse_number()?;
                    Vec3::new(x, y, z)
                };
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(PivotSpec::Point(p))
            }
            other => Err(self.err(
                format!("unknown pivot '{other}'"),
                Some("valid: origin, center, bbox, individual, vertex(id), point(x,y,z)".to_string()),
            )),
        }
    }

    fn parse_orient(&mut self) -> Result<OrientSpec, ParseError> {
        let (k, _) = self.expect_ident("orientation")?;
        match k.as_str() {
            "world" => Ok(OrientSpec::World),
            "local" => Ok(OrientSpec::Local),
            "normal" => Ok(OrientSpec::Normal),
            "axis" => {
                self.expect(&TokenKind::LParen, "'('")?;
                let v = if matches!(self.peek().kind, TokenKind::LBracket) {
                    self.parse_vec3()?
                } else {
                    let x = self.parse_number()?;
                    self.expect(&TokenKind::Comma, "','")?;
                    let y = self.parse_number()?;
                    self.expect(&TokenKind::Comma, "','")?;
                    let z = self.parse_number()?;
                    Vec3::new(x, y, z)
                };
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(OrientSpec::Axis(v))
            }
            other => Err(self.err(
                format!("unknown orient '{other}'"),
                Some("valid: world, local, normal, axis(x,y,z)".to_string()),
            )),
        }
    }

    fn parse_axis(&mut self) -> Result<AxisSpec, ParseError> {
        if matches!(self.peek().kind, TokenKind::LBracket) {
            return Ok(AxisSpec::Dir(self.parse_vec3()?));
        }
        let (k, _) = self.expect_ident("axis")?;
        match k.as_str() {
            "x" => Ok(AxisSpec::X),
            "y" => Ok(AxisSpec::Y),
            "z" => Ok(AxisSpec::Z),
            "local_x" => Ok(AxisSpec::LocalX),
            "local_y" => Ok(AxisSpec::LocalY),
            "local_z" => Ok(AxisSpec::LocalZ),
            "normal" => Ok(AxisSpec::Normal),
            "line" => {
                self.expect(&TokenKind::LParen, "'('")?;
                let p1 = self.parse_vec3()?;
                self.expect(&TokenKind::Comma, "','")?;
                let p2 = self.parse_vec3()?;
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(AxisSpec::Line(p1, p2))
            }
            other => Err(self.err(
                format!("unknown axis '{other}'"),
                Some("valid: x, y, z, local_x, local_y, local_z, normal, [x,y,z], line([p1],[p2])".to_string()),
            )),
        }
    }

    fn parse_plane(&mut self) -> Result<PlaneSpec, ParseError> {
        let (k, _) = self.expect_ident("plane")?;
        match k.as_str() {
            "best_fit" => Ok(PlaneSpec::BestFit),
            "x" => Ok(PlaneSpec::X),
            "y" => Ok(PlaneSpec::Y),
            "z" => Ok(PlaneSpec::Z),
            "face" => {
                self.expect(&TokenKind::LParen, "'('")?;
                let (fid, _) = self.parse_dotted_ident("face id")?;
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(PlaneSpec::Face(fid))
            }
            "plane" => {
                self.expect(&TokenKind::LParen, "'('")?;
                let mut normal = Vec3::Y;
                let mut point = Vec3::ZERO;
                while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                    let (pk, _) = self.expect_ident("plane arg")?;
                    self.expect(&TokenKind::Eq, "'='")?;
                    match pk.as_str() {
                        "normal" => normal = self.parse_vec3()?,
                        "point" => point = self.parse_vec3()?,
                        other => return Err(self.err(format!("unknown plane arg '{other}'"), None)),
                    }
                    if matches!(self.peek().kind, TokenKind::Comma) {
                        self.advance();
                    }
                }
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(PlaneSpec::Explicit { normal, point })
            }
            other => Err(self.err(
                format!("unknown plane '{other}'"),
                Some("valid: best_fit, x, y, z, face(id), plane(normal=[...], point=[...])".to_string()),
            )),
        }
    }

    fn parse_falloff(&mut self) -> Result<FalloffSpec, ParseError> {
        self.expect(&TokenKind::LParen, "'('")?;
        let mut radius = 0.1;
        let mut curve = FalloffCurve::Smooth;
        let mut connected = true;
        let mut scope = None;
        while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
            let (k, _) = self.expect_ident("falloff parameter")?;
            self.expect(&TokenKind::Eq, "'='")?;
            match k.as_str() {
                "radius" => radius = self.parse_number()?,
                "curve" => {
                    let (c, _) = self.expect_ident("falloff curve")?;
                    curve = match c.as_str() {
                        "smooth" => FalloffCurve::Smooth,
                        "sphere" => FalloffCurve::Sphere,
                        "root" => FalloffCurve::Root,
                        "linear" => FalloffCurve::Linear,
                        "sharp" => FalloffCurve::Sharp,
                        "constant" => FalloffCurve::Constant,
                        _ => {
                            return Err(self.err(
                                format!("unknown falloff curve '{c}'"),
                                Some("valid: smooth, sphere, root, linear, sharp, constant".to_string()),
                            ));
                        }
                    };
                }
                "connected" => connected = self.parse_bool()?,
                "scope" => scope = Some(self.parse_sel_expr()?),
                other => return Err(self.err(format!("unknown falloff param '{other}'"), None)),
            }
            if matches!(self.peek().kind, TokenKind::Comma) {
                self.advance();
            }
        }
        self.expect(&TokenKind::RParen, "')'")?;
        Ok(FalloffSpec {
            radius,
            curve,
            connected,
            scope,
        })
    }

    fn parse_sel_expr(&mut self) -> Result<SelExpr, ParseError> {
        let mut lhs = self.parse_sel_intersect()?;
        while matches!(self.peek().kind, TokenKind::Plus | TokenKind::Minus) {
            let op = self.advance().kind;
            let rhs = self.parse_sel_intersect()?;
            lhs = match op {
                TokenKind::Plus => SelExpr::Union(Box::new(lhs), Box::new(rhs)),
                TokenKind::Minus => SelExpr::Diff(Box::new(lhs), Box::new(rhs)),
                _ => unreachable!(),
            };
        }
        Ok(lhs)
    }

    fn parse_sel_intersect(&mut self) -> Result<SelExpr, ParseError> {
        let mut lhs = self.parse_sel_atom()?;
        while matches!(self.peek().kind, TokenKind::Amp) {
            self.advance();
            let rhs = self.parse_sel_atom()?;
            lhs = SelExpr::Intersect(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_sel_atom(&mut self) -> Result<SelExpr, ParseError> {
        match &self.peek().kind {
            TokenKind::LParen => {
                self.advance();
                let inner = self.parse_sel_expr()?;
                self.expect(&TokenKind::RParen, "')'")?;
                Ok(inner)
            }
            TokenKind::LBracket => {
                self.advance();
                let mut items = Vec::new();
                while !matches!(self.peek().kind, TokenKind::RBracket | TokenKind::Eof) {
                    items.push(self.parse_sel_expr()?);
                    if matches!(self.peek().kind, TokenKind::Comma) {
                        self.advance();
                    }
                }
                self.expect(&TokenKind::RBracket, "']'")?;
                Ok(SelExpr::List(items))
            }
            TokenKind::At => {
                self.advance();
                let (name, _) = self.parse_dotted_ident("group name")?;
                Ok(SelExpr::Group(name))
            }
            TokenKind::Ident(s) => {
                let kw = s.clone();
                match kw.as_str() {
                    "all" => {
                        self.advance();
                        Ok(SelExpr::All)
                    }
                    "verts" | "edges" | "faces" if matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                        self.advance();
                        let domain = match kw.as_str() {
                            "verts" => SelDomain::Verts,
                            "edges" => SelDomain::Edges,
                            _ => SelDomain::Faces,
                        };
                        self.expect(&TokenKind::LParen, "'('")?;
                        let inner = self.parse_sel_expr()?;
                        self.expect(&TokenKind::RParen, "')'")?;
                        Ok(SelExpr::DomainCast(domain, Box::new(inner)))
                    }
                    "edge" if matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                        self.advance();
                        self.expect(&TokenKind::LParen, "'('")?;
                        let (a, _) = self.parse_dotted_ident("first vertex id")?;
                        self.expect(&TokenKind::Comma, "','")?;
                        let (b, _) = self.parse_dotted_ident("second vertex id")?;
                        self.expect(&TokenKind::RParen, "')'")?;
                        Ok(SelExpr::EdgePair(a, b))
                    }
                    "loop" if matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                        self.advance();
                        self.expect(&TokenKind::LParen, "'('")?;
                        let inner = self.parse_sel_expr()?;
                        self.expect(&TokenKind::RParen, "')'")?;
                        Ok(SelExpr::Loop(Box::new(inner)))
                    }
                    "ring" if matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                        self.advance();
                        self.expect(&TokenKind::LParen, "'('")?;
                        let inner = self.parse_sel_expr()?;
                        self.expect(&TokenKind::RParen, "')'")?;
                        Ok(SelExpr::Ring(Box::new(inner)))
                    }
                    "boundary" if matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                        self.advance();
                        self.expect(&TokenKind::LParen, "'('")?;
                        let inner = if matches!(self.peek().kind, TokenKind::RParen) {
                            SelExpr::All
                        } else {
                            self.parse_sel_expr()?
                        };
                        self.expect(&TokenKind::RParen, "')'")?;
                        Ok(SelExpr::Boundary(Box::new(inner)))
                    }
                    "grow" if matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                        self.advance();
                        self.expect(&TokenKind::LParen, "'('")?;
                        let inner = self.parse_sel_expr()?;
                        let mut steps = 1usize;
                        if matches!(self.peek().kind, TokenKind::Comma) {
                            self.advance();
                            if self.peek_ident() == Some("steps") {
                                self.advance();
                                self.expect(&TokenKind::Eq, "'='")?;
                            }
                            steps = self.parse_usize("grow steps")?;
                        }
                        self.expect(&TokenKind::RParen, "')'")?;
                        Ok(SelExpr::Grow(Box::new(inner), steps))
                    }
                    "shrink" if matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                        self.advance();
                        self.expect(&TokenKind::LParen, "'('")?;
                        let inner = self.parse_sel_expr()?;
                        let mut steps = 1usize;
                        if matches!(self.peek().kind, TokenKind::Comma) {
                            self.advance();
                            if self.peek_ident() == Some("steps") {
                                self.advance();
                                self.expect(&TokenKind::Eq, "'='")?;
                            }
                            steps = self.parse_usize("shrink steps")?;
                        }
                        self.expect(&TokenKind::RParen, "')'")?;
                        Ok(SelExpr::Shrink(Box::new(inner), steps))
                    }
                    "linked" if matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                        self.advance();
                        self.expect(&TokenKind::LParen, "'('")?;
                        let inner = self.parse_sel_expr()?;
                        self.expect(&TokenKind::RParen, "')'")?;
                        Ok(SelExpr::Linked(Box::new(inner)))
                    }
                    "where" if matches!(self.peek_at(1).kind, TokenKind::LParen) => {
                        self.parse_where_expr()
                    }
                    _ => {
                        let (id, _) = self.parse_dotted_ident("element id")?;
                        Ok(SelExpr::Id(id))
                    }
                }
            }
            _ => Err(self.err(
                format!("expected selection expression, found {:?}", self.peek().kind),
                Some("examples: faces(top), @group, loop(top.e1), where(edges, angle > 25deg)".to_string()),
            )),
        }
    }

    fn parse_where_expr(&mut self) -> Result<SelExpr, ParseError> {
        self.advance(); // where
        self.expect(&TokenKind::LParen, "'('")?;
        let (dom_str, _) = self.expect_ident("selection domain")?;
        let domain = match dom_str.as_str() {
            "verts" => SelDomain::Verts,
            "edges" => SelDomain::Edges,
            "faces" => SelDomain::Faces,
            _ => {
                return Err(self.err(
                    format!("unknown where domain '{dom_str}'"),
                    Some("valid: verts, edges, faces".to_string()),
                ));
            }
        };
        let mut preds = Vec::new();
        while matches!(self.peek().kind, TokenKind::Comma) {
            self.advance();
            if matches!(self.peek().kind, TokenKind::RParen) {
                break;
            }
            let (pk, _) = self.expect_ident("where predicate")?;
            match pk.as_str() {
                "normal" => {
                    self.expect(&TokenKind::TildeEq, "'~='")?;
                    let dir = self.parse_vec3()?;
                    let mut tol_rad = 15.0f64.to_radians();
                    if matches!(self.peek().kind, TokenKind::Comma)
                        && matches!(self.peek_at(1).kind, TokenKind::Ident(ref s) if s == "tol")
                    {
                        self.advance();
                        self.advance();
                        self.expect(&TokenKind::Eq, "'='")?;
                        tol_rad = self.parse_angle_rad()?;
                    }
                    preds.push(WherePred::NormalNear { dir, tol_rad });
                }
                "in_box" => {
                    self.expect(&TokenKind::Eq, "'='")?;
                    self.expect(&TokenKind::LBracket, "'['")?;
                    let min = self.parse_vec3()?;
                    self.expect(&TokenKind::Comma, "','")?;
                    let max = self.parse_vec3()?;
                    self.expect(&TokenKind::RBracket, "']'")?;
                    preds.push(WherePred::InBox { min, max });
                }
                "coplanar" => {
                    self.expect(&TokenKind::LParen, "'('")?;
                    let (face_id, _) = self.parse_dotted_ident("face id")?;
                    let mut tol_rad = 2.0f64.to_radians();
                    if matches!(self.peek().kind, TokenKind::Comma) {
                        self.advance();
                        if self.peek_ident() == Some("tol") {
                            self.advance();
                            self.expect(&TokenKind::Eq, "'='")?;
                        }
                        tol_rad = self.parse_angle_rad()?;
                    }
                    self.expect(&TokenKind::RParen, "')'")?;
                    preds.push(WherePred::Coplanar { face_id, tol_rad });
                }
                "area" => {
                    let op = self.parse_cmp_op()?;
                    let value = self.parse_number()?;
                    preds.push(WherePred::Area { op, value });
                }
                "angle" => {
                    let op = self.parse_cmp_op()?;
                    let rad = self.parse_angle_rad()?;
                    preds.push(WherePred::DihedralAngle { op, rad });
                }
                "boundary" => preds.push(WherePred::Boundary),
                "hard" => preds.push(WherePred::Hard),
                "crease" => {
                    let op = self.parse_cmp_op()?;
                    let value = self.parse_number()?;
                    preds.push(WherePred::Crease { op, value });
                }
                "valence" => {
                    let op = self.parse_cmp_op()?;
                    let value = self.parse_usize("valence")?;
                    preds.push(WherePred::Valence { op, value });
                }
                other => {
                    return Err(self.err(
                        format!("unknown where predicate '{other}'"),
                        Some("valid: normal ~= [...], in_box=[...], coplanar(...), area, angle, boundary, hard, crease, valence".to_string()),
                    ));
                }
            }
        }
        self.expect(&TokenKind::RParen, "')'")?;
        Ok(SelExpr::Where { domain, preds })
    }

    fn parse_cmp_op(&mut self) -> Result<CmpOp, ParseError> {
        let op = match self.peek().kind {
            TokenKind::Lt => CmpOp::Lt,
            TokenKind::Le => CmpOp::Le,
            TokenKind::Gt => CmpOp::Gt,
            TokenKind::Ge => CmpOp::Ge,
            TokenKind::EqEq | TokenKind::Eq => CmpOp::Eq,
            TokenKind::NotEq => CmpOp::Ne,
            _ => return Err(self.err("expected comparison operator (<, <=, >, >=, ==, !=)", None)),
        };
        self.advance();
        Ok(op)
    }
}
