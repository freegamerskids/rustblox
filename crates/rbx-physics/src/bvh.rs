//! A bounding-volume hierarchy over the parts of one world.
//!
//! The tree is rebuilt wholesale whenever a part's box changes. Queries walk
//! it depth-first and hand every part whose leaf box passes the broad test to
//! a callback; the caller then runs its exact test. Part ids arrive in
//! ascending order inside a leaf but the traversal order across leaves is
//! unspecified, so callers that need a total order sort their results.

use rbx_math::Vector3;

use crate::aabb::Aabb;
use crate::part::PartId;

/// A leaf holds at most this many parts.
const LEAF_CAPACITY: usize = 4;

/// One node of the tree.
#[derive(Debug, Clone)]
enum Node {
    /// A node with a range of items in [`Bvh::items`].
    Leaf {
        bounds: Aabb,
        start: usize,
        end: usize,
    },
    /// A node with two children.
    Inner {
        bounds: Aabb,
        left: usize,
        right: usize,
    },
}

impl Node {
    fn bounds(&self) -> Aabb {
        match self {
            Node::Leaf { bounds, .. } | Node::Inner { bounds, .. } => *bounds,
        }
    }
}

/// A binary bounding-volume hierarchy of part boxes.
#[derive(Debug, Default)]
pub(crate) struct Bvh {
    nodes: Vec<Node>,
    items: Vec<(PartId, Aabb)>,
    root: Option<usize>,
}

impl Bvh {
    /// Builds a tree from the supplied boxes. Part ids must be distinct.
    pub(crate) fn build(items: Vec<(PartId, Aabb)>) -> Self {
        let mut bvh = Self {
            nodes: Vec::new(),
            items,
            root: None,
        };
        if bvh.items.is_empty() {
            return bvh;
        }
        let count = bvh.items.len();
        bvh.root = Some(bvh.build_range(0, count));
        bvh
    }

    fn build_range(&mut self, start: usize, end: usize) -> usize {
        let mut bounds = self.items[start].1;
        let mut centroid_min = bounds.center();
        let mut centroid_max = centroid_min;
        for (_, item) in &self.items[start..end] {
            bounds = bounds.union(*item);
            let center = item.center();
            centroid_min = centroid_min.min(center);
            centroid_max = centroid_max.max(center);
        }
        let count = end - start;
        if count <= LEAF_CAPACITY {
            let index = self.nodes.len();
            self.nodes.push(Node::Leaf { bounds, start, end });
            return index;
        }
        let extent = centroid_max - centroid_min;
        let axis = if extent.x >= extent.y && extent.x >= extent.z {
            0
        } else if extent.y >= extent.z {
            1
        } else {
            2
        };
        let compare = |a: &(PartId, Aabb), b: &(PartId, Aabb)| {
            let first = match axis {
                0 => a.1.center().x,
                1 => a.1.center().y,
                _ => a.1.center().z,
            };
            let second = match axis {
                0 => b.1.center().x,
                1 => b.1.center().y,
                _ => b.1.center().z,
            };
            first.total_cmp(&second)
        };
        self.items[start..end].sort_by(compare);
        let middle = start + count / 2;
        let left = self.build_range(start, middle);
        let right = self.build_range(middle, end);
        let index = self.nodes.len();
        self.nodes.push(Node::Inner {
            bounds,
            left,
            right,
        });
        index
    }

    /// Calls `visit` for every part whose leaf box overlaps `query`.
    pub(crate) fn for_each_in_aabb(&self, query: Aabb, mut visit: impl FnMut(PartId)) {
        let Some(root) = self.root else {
            return;
        };
        let mut stack = vec![root];
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index];
            if !node.bounds().intersects(query) {
                continue;
            }
            match node {
                Node::Leaf { start, end, .. } => {
                    for (id, bounds) in &self.items[*start..*end] {
                        if bounds.intersects(query) {
                            visit(*id);
                        }
                    }
                }
                Node::Inner { left, right, .. } => {
                    stack.push(*right);
                    stack.push(*left);
                }
            }
        }
    }

    /// Calls `visit` for every part whose leaf box the ray crosses within
    /// `max_distance`.
    pub(crate) fn for_each_in_ray(
        &self,
        origin: Vector3,
        direction: Vector3,
        max_distance: f32,
        mut visit: impl FnMut(PartId),
    ) {
        let Some(root) = self.root else {
            return;
        };
        let mut stack = vec![root];
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index];
            let Some((enter, exit)) = node.bounds().ray_interval(origin, direction) else {
                continue;
            };
            if exit < 0.0 || enter > max_distance {
                continue;
            }
            match node {
                Node::Leaf { start, end, .. } => {
                    for (id, bounds) in &self.items[*start..*end] {
                        let Some((enter, exit)) = bounds.ray_interval(origin, direction) else {
                            continue;
                        };
                        if exit >= 0.0 && enter <= max_distance {
                            visit(*id);
                        }
                    }
                }
                Node::Inner { left, right, .. } => {
                    stack.push(*right);
                    stack.push(*left);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Bvh;
    use crate::aabb::Aabb;
    use crate::part::PartId;
    use rbx_math::Vector3;

    fn boxes(count: u32) -> Vec<(PartId, Aabb)> {
        (0..count)
            .map(|index| {
                let x = index as f32 * 10.0;
                (
                    PartId::from_raw(index),
                    Aabb::from_center_half_extents(Vector3::new(x, 0.0, 0.0), Vector3::ONE),
                )
            })
            .collect()
    }

    #[test]
    fn aabb_query_finds_neighbourhood() {
        let bvh = Bvh::build(boxes(10));
        let mut found = Vec::new();
        bvh.for_each_in_aabb(
            Aabb::from_center_half_extents(
                Vector3::new(25.0, 0.0, 0.0),
                Vector3::new(4.5, 1.0, 1.0),
            ),
            |id| found.push(id.raw()),
        );
        found.sort_unstable();
        assert_eq!(found, vec![2, 3]);
    }

    #[test]
    fn ray_query_finds_every_box_on_the_line() {
        let bvh = Bvh::build(boxes(10));
        let mut found = Vec::new();
        bvh.for_each_in_ray(
            Vector3::new(-10.0, 0.0, 0.0),
            Vector3::X_AXIS,
            100.0,
            |id| found.push(id.raw()),
        );
        found.sort_unstable();
        assert_eq!(found, (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn empty_tree_is_harmless() {
        let bvh = Bvh::build(Vec::new());
        let mut visits = 0;
        bvh.for_each_in_aabb(Aabb::default(), |_| visits += 1);
        bvh.for_each_in_ray(Vector3::ZERO, Vector3::X_AXIS, 10.0, |_| visits += 1);
        assert_eq!(visits, 0);
    }
}
