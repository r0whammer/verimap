//! Operator annotations: explicit, operator-made facts kept separate from
//! sensor-derived state.

use crate::{DomainError, ObjectId, ScenePoint, validate_label};

/// Where a placed position's height came from. Every annotation position
/// records it, so a height is never presented as measured when it was
/// assumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Placement {
    /// Placed on the scene frame's ground plane, z = 0 m (the synthetic
    /// ground of the demo site). The height is an assumption, not a pick
    /// of reconstructed surface.
    GroundPlane,
    /// A cell-aligned surface patch at an explicitly entered height.
    OperatorHeight,
}

impl Placement {
    /// Stable lowercase name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GroundPlane => "ground_plane",
            Self::OperatorHeight => "operator_height",
        }
    }
}

/// An operator annotation. A marker has no additional vertices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    id: ObjectId,
    label: String,
    position: ScenePoint,
    remaining: Vec<ScenePoint>,
    closed: bool,
    placement: Placement,
}

impl Annotation {
    /// Longest accepted label, in bytes.
    pub const LABEL_MAX_BYTES: usize = 128;

    /// Validates the label. A ground-plane placement forces `z = 0`.
    pub fn marker(
        id: ObjectId,
        label: &str,
        position: ScenePoint,
        placement: Placement,
    ) -> Result<Self, DomainError> {
        validate_label("label", label, Self::LABEL_MAX_BYTES)?;
        let position = match placement {
            Placement::GroundPlane => position.with_z(0)?,
            Placement::OperatorHeight => {
                return Err(DomainError::OutOfRange {
                    field: "marker placement",
                });
            }
        };
        Ok(Self {
            id,
            label: label.to_owned(),
            position,
            remaining: Vec::new(),
            closed: false,
            placement,
        })
    }

    /// A 2 × 2 m footprint starting at the southwest corner of the
    /// selected cell. The store checks all corners against site bounds.
    pub fn correction(id: ObjectId, at: ScenePoint) -> Result<Self, DomainError> {
        let x = at.x_mm().div_euclid(1000) * 1000;
        let y = at.y_mm().div_euclid(1000) * 1000;
        let z = at.z_mm();
        Ok(Self {
            id,
            label: format!("Correction · {z} mm"),
            position: ScenePoint::new(x, y, z)?,
            remaining: vec![
                ScenePoint::new(x + 2000, y, z)?,
                ScenePoint::new(x + 2000, y + 2000, z)?,
                ScenePoint::new(x, y + 2000, z)?,
            ],
            closed: true,
            placement: Placement::OperatorHeight,
        })
    }

    pub(crate) fn with_id(self, id: ObjectId) -> Self {
        Self { id, ..self }
    }

    /// Stable annotation ID.
    pub fn id(&self) -> &ObjectId {
        &self.id
    }

    /// Display label. Untrusted text: render as text only.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// An open line or simple polygon, implicitly closed on the ground plane.
    pub fn path(
        id: ObjectId,
        label: &str,
        mut vertices: Vec<ScenePoint>,
        closed: bool,
    ) -> Result<Self, DomainError> {
        if !(if closed { 3 } else { 2 }..=256).contains(&vertices.len()) {
            return Err(DomainError::OutOfRange {
                field: "vertex count (line 2-256, polygon 3-256)",
            });
        }
        for p in &mut vertices {
            *p = p.with_z(0)?;
        }
        let invalid = DomainError::OutOfRange {
            field: "geometry (use distinct vertices and a simple polygon)",
        };
        for (i, p) in vertices.iter().enumerate() {
            if vertices.iter().take(i).any(|q| p == q) {
                return Err(invalid);
            }
        }
        if closed {
            let edges = vertices.iter().zip(vertices.iter().cycle().skip(1));
            for (i, (a, b)) in edges.clone().enumerate() {
                for (c, d) in edges.clone().skip(i + 1) {
                    if b == c || a == d {
                        // Adjacent edges may share only their endpoint.
                        let (x, y, z) = if b == c { (a, b, d) } else { (b, a, c) };
                        if turn(x, y, z) == 0 && (between(x, y, z) || between(y, z, x)) {
                            return Err(invalid);
                        }
                    } else if intersects(a, b, c, d) {
                        return Err(invalid);
                    }
                }
            }
        }
        // The length check guarantees a first vertex.
        let first = vertices.remove(0);
        let mut annotation = Self::marker(id, label, first, Placement::GroundPlane)?;
        annotation.remaining = vertices;
        annotation.closed = closed;
        Ok(annotation)
    }

    /// Ordered vertices, without repeating the closing vertex.
    pub fn vertices(&self) -> impl Iterator<Item = &ScenePoint> {
        std::iter::once(&self.position).chain(&self.remaining)
    }

    /// Whether to connect the final vertex to the first.
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Whether this annotation is a single pin.
    ///
    /// False when `remaining` is non-empty. Demo export must use this and
    /// refuse the rest: [`Self::position`] is only the first vertex of a path.
    pub fn is_marker(&self) -> bool {
        self.remaining.is_empty()
    }

    /// Marker position or first vertex.
    pub fn position(&self) -> &ScenePoint {
        &self.position
    }

    /// Where the position's height came from.
    pub fn placement(&self) -> Placement {
        self.placement
    }
}

// Coordinate differences are at most 200 million mm, so cross products fit i64.
fn turn(a: &ScenePoint, b: &ScenePoint, c: &ScenePoint) -> i64 {
    ((b.x_mm() - a.x_mm()) * (c.y_mm() - a.y_mm()) - (b.y_mm() - a.y_mm()) * (c.x_mm() - a.x_mm()))
        .signum()
}

fn between(a: &ScenePoint, b: &ScenePoint, p: &ScenePoint) -> bool {
    (a.x_mm().min(b.x_mm())..=a.x_mm().max(b.x_mm())).contains(&p.x_mm())
        && (a.y_mm().min(b.y_mm())..=a.y_mm().max(b.y_mm())).contains(&p.y_mm())
}

fn intersects(a: &ScenePoint, b: &ScenePoint, c: &ScenePoint, d: &ScenePoint) -> bool {
    let (u, v, w, t) = (turn(a, b, c), turn(a, b, d), turn(c, d, a), turn(c, d, b));
    (u * v < 0 && w * t < 0)
        || (u == 0 && between(a, b, c))
        || (v == 0 && between(a, b, d))
        || (w == 0 && between(c, d, a))
        || (t == 0 && between(c, d, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_require_distinct_vertices_and_simple_rings() {
        let p = |x, y| ScenePoint::new(x, y, 7).unwrap();
        let (a, b, c, d) = (p(0, 0), p(4, 0), p(4, 4), p(0, 4));
        let path = |v, closed| {
            Annotation::path(ObjectId::parse("id", "op:1").unwrap(), "Route", v, closed)
        };
        for v in [vec![], vec![a], vec![a, a.with_z(0).unwrap()], vec![a; 257]] {
            assert!(path(v, false).is_err());
        }
        for v in [
            vec![a, b],
            vec![a, b, p(2, 0)],
            vec![a, c, b, d],
            vec![a, b, c, p(2, 0), d],
            vec![a, b, c, a],
        ] {
            assert!(path(v, true).is_err());
        }
        assert!(path(vec![a, p(2, 0), b, c, d], true).is_ok());
        assert!(path(vec![a, p(2, 0), p(-1, 0), c], true).is_err());
        let m = p(2, 0);
        for (x, y, z, t) in [(a, b, m, c), (a, b, c, m), (m, c, a, b), (c, m, a, b)] {
            assert!(intersects(&x, &y, &z, &t));
        }
        let e = p(6, 0);
        let f = p(8, 0);
        assert!(!intersects(&a, &b, &e, &f));
        let polygon = path(vec![a, b, c, p(2, 2), d], true).unwrap();
        assert!(polygon.closed());
        assert!(polygon.vertices().all(|v| v.z_mm() == 0));
        assert!(!path(vec![a, b], false).unwrap().is_marker());
    }

    #[test]
    fn ground_plane_markers_sit_at_zero() {
        let id = ObjectId::parse("id", "op:1").unwrap();
        let p = ScenePoint::new(1_000, 2_000, 3_000).unwrap();
        let m = Annotation::marker(id, "Gate", p, Placement::GroundPlane).unwrap();
        assert_eq!(m.position().z_mm(), 0);
        assert_eq!(m.position().x_mm(), 1_000);
    }

    #[test]
    fn labels_are_validated() {
        let id = || ObjectId::parse("id", "op:1").unwrap();
        let p = ScenePoint::new(0, 0, 0).unwrap();
        assert!(Annotation::marker(id(), "", p, Placement::GroundPlane).is_err());
        assert!(Annotation::marker(id(), "a\u{0}b", p, Placement::GroundPlane).is_err());
        let long = "x".repeat(Annotation::LABEL_MAX_BYTES + 1);
        assert!(Annotation::marker(id(), &long, p, Placement::GroundPlane).is_err());
        // Markup is just text.
        assert!(Annotation::marker(id(), "<b>x</b>", p, Placement::GroundPlane).is_ok());
    }
}
