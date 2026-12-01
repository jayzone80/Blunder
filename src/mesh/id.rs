//! Core topological IDs, canonical edge keys, and face-corner resolution.

use std::fmt;

/// Canonical undirected edge key identified by sorted vertex IDs (`a <= b`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EdgeKey {
    pub a: String,
    pub b: String,
}

impl EdgeKey {
    pub fn new(v1: impl Into<String>, v2: impl Into<String>) -> Self {
        let a = v1.into();
        let b = v2.into();
        if a <= b {
            Self { a, b }
        } else {
            Self { a: b, b: a }
        }
    }

    pub fn dsl_string(&self) -> String {
        format!("edge({}, {})", self.a, self.b)
    }
}

impl fmt::Display for EdgeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "edge({}, {})", self.a, self.b)
    }
}

/// Parsed face-corner reference: `face_id.v<k>` or `face_id.e<k>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaceCornerRef<'a> {
    Face(&'a str),
    Vertex { face_id: &'a str, corner: usize },
    Edge { face_id: &'a str, edge: usize },
}

/// Split a dotted reference into face / face-corner vertex / face-corner edge.
/// Examples:
/// - `top` -> `Face("top")`
/// - `top.v2` -> `Vertex { face_id: "top", corner: 2 }`
/// - `ins1.inner.top.e1` -> `Edge { face_id: "ins1.inner.top", edge: 1 }`
pub fn parse_face_corner_ref(s: &str) -> FaceCornerRef<'_> {
    if let Some((prefix, suffix)) = s.rsplit_once('.') {
        if let Some(num) = suffix.strip_prefix('v')
            && let Ok(k) = num.parse::<usize>()
        {
            return FaceCornerRef::Vertex {
                face_id: prefix,
                corner: k,
            };
        }
        if let Some(num) = suffix.strip_prefix('e')
            && let Ok(k) = num.parse::<usize>()
        {
            return FaceCornerRef::Edge {
                face_id: prefix,
                edge: k,
            };
        }
    }
    FaceCornerRef::Face(s)
}
