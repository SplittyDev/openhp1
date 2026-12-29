//! A bounding volume hierarchy over the static world's triangles.

use glam::Vec3;

const LEAF_TRIANGLES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::renderer) struct Hit {
    /// The triangle's index in the list the tracer was built from.
    pub(in crate::renderer) triangle: usize,
    pub(in crate::renderer) distance: f32,
    /// Weights of the triangle's second and third vertices.
    pub(in crate::renderer) barycentric: [f32; 2],
}

struct Node {
    minimum: Vec3,
    maximum: Vec3,
    /// A leaf's first entry in `order`, or an inner node's second child; the
    /// first child follows its parent.
    first: usize,
    /// Zero for an inner node.
    count: usize,
}

pub(in crate::renderer) struct Tracer {
    triangles: Vec<[Vec3; 3]>,
    order: Vec<usize>,
    nodes: Vec<Node>,
}

impl Tracer {
    pub(in crate::renderer) fn new(triangles: Vec<[Vec3; 3]>) -> Self {
        let mut tracer = Self {
            order: (0..triangles.len()).collect(),
            triangles,
            nodes: Vec::new(),
        };
        if !tracer.triangles.is_empty() {
            tracer.build(0, tracer.triangles.len());
        }
        tracer
    }

    fn build(&mut self, start: usize, end: usize) {
        let mut minimum = Vec3::INFINITY;
        let mut maximum = Vec3::NEG_INFINITY;
        for &triangle in &self.order[start..end] {
            for corner in self.triangles[triangle] {
                minimum = minimum.min(corner);
                maximum = maximum.max(corner);
            }
        }
        let node = self.nodes.len();
        self.nodes.push(Node {
            minimum,
            maximum,
            first: start,
            count: end - start,
        });
        if end - start <= LEAF_TRIANGLES {
            return;
        }
        // Halving by position along the longest axis always terminates, even
        // when every triangle shares a centre.
        let axis = (maximum - minimum).max_position();
        let middle = (start + end) / 2;
        let triangles = &self.triangles;
        let center = |triangle: &usize| triangles[*triangle].iter().map(|c| c[axis]).sum::<f32>();
        self.order[start..end]
            .select_nth_unstable_by(middle - start, |a, b| center(a).total_cmp(&center(b)));
        self.build(start, middle);
        self.nodes[node].first = self.nodes.len();
        self.nodes[node].count = 0;
        self.build(middle, end);
    }

    /// The nearest triangle, of either facing, within `limit` of `origin`.
    pub(in crate::renderer) fn trace(
        &self,
        origin: Vec3,
        direction: Vec3,
        limit: f32,
    ) -> Option<Hit> {
        let inverse = direction.recip();
        let entry = |node: &Node, nearest: f32| {
            let near = (node.minimum - origin) * inverse;
            let far = (node.maximum - origin) * inverse;
            let enter = near.min(far).max_element().max(0.0);
            (enter <= near.max(far).min_element() && enter < nearest).then_some(enter)
        };
        let mut nearest = limit;
        let mut hit = None;
        let mut stack = Vec::with_capacity(48);
        if !self.nodes.is_empty() {
            stack.push(0);
        }
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index];
            if entry(node, nearest).is_none() {
                continue;
            }
            if node.count == 0 {
                let children = [index + 1, node.first];
                let enters = children.map(|child| entry(&self.nodes[child], nearest));
                // Visit the nearer child first by pushing it last.
                let swap = enters[0].unwrap_or(f32::MAX) < enters[1].unwrap_or(f32::MAX);
                for child in if swap { [1, 0] } else { [0, 1] } {
                    if enters[child].is_some() {
                        stack.push(children[child]);
                    }
                }
                continue;
            }
            for &triangle in &self.order[node.first..node.first + node.count] {
                if let Some((distance, barycentric)) =
                    intersect(&self.triangles[triangle], origin, direction)
                    && distance < nearest
                {
                    nearest = distance;
                    hit = Some(Hit {
                        triangle,
                        distance,
                        barycentric,
                    });
                }
            }
        }
        hit
    }
}

/// Möller-Trumbore, for either facing.
fn intersect(corners: &[Vec3; 3], origin: Vec3, direction: Vec3) -> Option<(f32, [f32; 2])> {
    let first = corners[1] - corners[0];
    let second = corners[2] - corners[0];
    let across = direction.cross(second);
    let determinant = first.dot(across);
    if determinant == 0.0 {
        return None;
    }
    let offset = origin - corners[0];
    let u = offset.dot(across) / determinant;
    let around = offset.cross(first);
    let v = direction.dot(around) / determinant;
    let distance = second.dot(around) / determinant;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && distance > 0.0).then_some((distance, [u, v]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_same_nearest_hit_as_testing_every_triangle() {
        // A repeatable scatter of triangles and rays.
        let mut state = 1u32;
        let mut random = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / 16_777_216.0 - 0.5
        };
        let mut point = |scale: f32| Vec3::new(random(), random(), random()) * scale;
        let triangles = (0..300)
            .map(|_| {
                let center = point(200.0);
                [
                    center + point(40.0),
                    center + point(40.0),
                    center + point(40.0),
                ]
            })
            .collect::<Vec<_>>();
        let tracer = Tracer::new(triangles.clone());
        let mut hits = 0;
        for _ in 0..500 {
            let (origin, direction) = (point(200.0), point(1.0).normalize());
            let expected = triangles
                .iter()
                .filter_map(|triangle| intersect(triangle, origin, direction))
                .map(|(distance, _)| distance)
                .filter(|&distance| distance < 150.0)
                .min_by(f32::total_cmp);
            let hit = tracer.trace(origin, direction, 150.0);
            assert_eq!(hit.map(|hit| hit.distance), expected);
            hits += usize::from(hit.is_some());
        }
        assert!(hits > 100);
        assert!(
            Tracer::new(Vec::new())
                .trace(Vec3::ZERO, Vec3::X, 1.0)
                .is_none()
        );
    }
}
