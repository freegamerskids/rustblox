//! Assemblies: the rigid connected components of the joint graph.
//!
//! Section 3.5 of `docs/spec/physics.md` defines activation, root selection
//! and the derived mass properties. The solver is a later task; this module
//! only builds the components and their static properties, plus the
//! kinematic pose projection that keeps an anchored assembly on its joint
//! equations.

use std::collections::{HashMap, VecDeque};

use rbx_math::{CFrame, Vector3};

use crate::joint::Joint;
use crate::mat3::Mat3;
use crate::part::{Part, PartId};

/// One rigid body of the solver.
#[derive(Debug, Clone)]
pub struct Assembly {
    root: PartId,
    parts: Vec<PartId>,
    anchored: bool,
    mass: f32,
    center_of_mass: Vector3,
    inertia: Mat3,
}

impl Assembly {
    /// The assembly's root part.
    pub fn root(&self) -> PartId {
        self.root
    }

    /// Every part in the assembly, in ascending [`PartId`] order.
    pub fn parts(&self) -> &[PartId] {
        &self.parts
    }

    /// Whether the assembly contains an anchored part.
    pub fn anchored(&self) -> bool {
        self.anchored
    }

    /// `AssemblyMass`: the sum of the contributing part masses, or positive
    /// infinity for an anchored assembly.
    pub fn mass(&self) -> f32 {
        self.mass
    }

    /// `AssemblyCenterOfMass`: the world centre of mass.
    pub fn center_of_mass(&self) -> Vector3 {
        self.center_of_mass
    }

    /// The assembly inertia about its centre of mass, in the world frame.
    ///
    /// It is the zero matrix for an anchored assembly, which is immovable.
    pub fn inertia(&self) -> Mat3 {
        self.inertia
    }

    /// Whether `part` belongs to this assembly.
    pub fn contains(&self, part: PartId) -> bool {
        self.parts.contains(&part)
    }
}

/// The assemblies of a world plus a part-to-assembly lookup.
#[derive(Debug, Clone, Default)]
pub(crate) struct AssemblySet {
    assemblies: Vec<Assembly>,
    index: HashMap<PartId, usize>,
}

impl AssemblySet {
    /// Every assembly, ordered by the lowest part id it contains.
    pub(crate) fn assemblies(&self) -> &[Assembly] {
        &self.assemblies
    }

    /// The assembly that contains `part`.
    pub(crate) fn of(&self, part: PartId) -> Option<&Assembly> {
        self.index
            .get(&part)
            .and_then(|index| self.assemblies.get(*index))
    }
}

/// Builds the assembly graph, project anchored poses and derive mass
/// properties.
///
/// Joints are considered in ascending id order: an enabled joint between two
/// live, distinct parts activates unless its endpoints are already in one
/// component (a cycle) or both components already contain an anchored part.
/// A previously selected root is kept when the assembly's part set is
/// unchanged; this is the canonical reading of vector A4 of the spec, where a
/// part becoming massless does not demote its own root.
pub(crate) fn build(
    parts: &mut [Option<Part>],
    joints: &mut [Option<Joint>],
    previous: &AssemblySet,
) -> (AssemblySet, bool) {
    let count = parts.len();
    let mut parent: Vec<usize> = (0..count).collect();
    let mut has_anchored: Vec<bool> = parts
        .iter()
        .map(|part| part.as_ref().is_some_and(|part| part.anchored))
        .collect();
    let mut active_joints: Vec<Joint> = Vec::new();

    for joint in joints.iter_mut().flatten() {
        let mut active = false;
        if joint.enabled && joint.part0 != joint.part1 {
            let first = joint.part0.slot();
            let second = joint.part1.slot();
            let live = parts.get(first).is_some_and(Option::is_some)
                && parts.get(second).is_some_and(Option::is_some);
            if live {
                let first_root = find(&mut parent, first);
                let second_root = find(&mut parent, second);
                if first_root != second_root
                    && !(has_anchored[first_root] && has_anchored[second_root])
                {
                    parent[second_root] = first_root;
                    has_anchored[first_root] =
                        has_anchored[first_root] || has_anchored[second_root];
                    active = true;
                }
            }
        }
        joint.active = active;
        if active {
            active_joints.push(joint.clone());
        }
    }

    let mut groups: Vec<Vec<PartId>> = vec![Vec::new(); count];
    for (slot, part) in parts.iter().enumerate() {
        if part.is_some() {
            let root = find(&mut parent, slot);
            groups[root].push(PartId::from_raw(slot as u32));
        }
    }

    let mut set = AssemblySet::default();
    let mut positions_changed = false;
    for group in groups.into_iter().filter(|group| !group.is_empty()) {
        let anchored_part = group
            .iter()
            .copied()
            .find(|id| parts[id.slot()].as_ref().is_some_and(|part| part.anchored));
        let root = match anchored_part {
            Some(part) => part,
            None => previous
                .of(group[0])
                .filter(|assembly| assembly.parts() == group.as_slice())
                .map_or_else(|| select_root(parts, &group), |assembly| assembly.root()),
        };
        if let Some(anchored) = anchored_part {
            positions_changed = project_poses(parts, &active_joints, anchored) || positions_changed;
        }
        let assembly = derive(parts, &group, root, anchored_part.is_some());
        let index = set.assemblies.len();
        for part in &group {
            set.index.insert(*part, index);
        }
        set.assemblies.push(assembly);
    }
    (set, positions_changed)
}

fn find(parent: &mut [usize], index: usize) -> usize {
    let mut root = index;
    while parent[root] != root {
        root = parent[root];
    }
    let mut current = index;
    while parent[current] != current {
        let next = parent[current];
        parent[current] = root;
        current = next;
    }
    root
}

/// Chooses the root by the total order of section 3.5.3, without anchored
/// parts (an anchored candidate is always the root).
fn select_root(parts: &[Option<Part>], group: &[PartId]) -> PartId {
    let mut candidates: Vec<&Part> = group
        .iter()
        .filter_map(|id| parts[id.slot()].as_ref())
        .collect();
    if candidates.iter().any(|part| !part.massless) {
        candidates.retain(|part| !part.massless);
    }
    candidates.sort_by(|first, second| {
        second
            .root_priority
            .cmp(&first.root_priority)
            .then_with(|| second.root_score().total_cmp(&first.root_score()))
            .then_with(|| first.id.cmp(&second.id))
    });
    candidates[0].id
}

/// Places every part of an anchored assembly on its active joint equations.
///
/// Returns whether any part's frame changed.
fn project_poses(parts: &mut [Option<Part>], active_joints: &[Joint], anchored: PartId) -> bool {
    let mut placed: HashMap<PartId, ()> = HashMap::new();
    placed.insert(anchored, ());
    let mut queue = VecDeque::new();
    queue.push_back(anchored);
    let mut changed = false;
    while let Some(current) = queue.pop_front() {
        let Some(current_part) = parts[current.slot()].as_ref() else {
            continue;
        };
        let current_cframe: CFrame = current_part.cframe;
        for joint in active_joints {
            let Some(other) = joint.other(current) else {
                continue;
            };
            if placed.contains_key(&other) {
                continue;
            }
            let Some(other_part) = parts[other.slot()].as_mut() else {
                continue;
            };
            let placed_is_part0 = joint.part0 == current;
            let pose = joint.posed_other(current_cframe, placed_is_part0);
            if !pose.fuzzy_eq(other_part.cframe) {
                changed = true;
            }
            other_part.cframe = pose;
            placed.insert(other, ());
            queue.push_back(other);
        }
    }
    changed
}

/// Computes the mass, centre of mass and inertia of one component.
fn derive(parts: &[Option<Part>], group: &[PartId], root: PartId, anchored: bool) -> Assembly {
    if anchored {
        let anchored_part = group
            .iter()
            .filter_map(|id| parts[id.slot()].as_ref())
            .find(|part| part.anchored)
            .or_else(|| parts[root.slot()].as_ref());
        return Assembly {
            root,
            parts: group.to_vec(),
            anchored: true,
            mass: f32::INFINITY,
            center_of_mass: anchored_part.map_or(Vector3::ZERO, Part::world_center_of_mass),
            inertia: Mat3::ZERO,
        };
    }

    let mut mass = 0.0_f32;
    let mut weighted_center = Vector3::ZERO;
    let mut contributions: Vec<(f32, Vector3, Mat3, CFrame)> = Vec::with_capacity(group.len());
    for id in group {
        let Some(part) = parts[id.slot()].as_ref() else {
            continue;
        };
        let weight = if *id == root || !part.massless {
            part.mass()
        } else {
            0.0
        };
        if weight <= 0.0 {
            continue;
        }
        mass += weight;
        let world_center = part.world_center_of_mass();
        weighted_center = weighted_center + world_center * weight;
        contributions.push((weight, world_center, part.inertia(), part.cframe));
    }
    let center_of_mass = if mass > 0.0 {
        weighted_center / mass
    } else {
        Vector3::ZERO
    };
    let mut inertia = Mat3::ZERO;
    for (weight, world_center, local_inertia, cframe) in contributions {
        let rotation = Mat3::from_cframe(cframe);
        inertia = inertia
            + local_inertia.rotated(rotation)
            + Mat3::parallel_axis(weight, world_center - center_of_mass);
    }
    Assembly {
        root,
        parts: group.to_vec(),
        anchored: false,
        mass,
        center_of_mass,
        inertia,
    }
}
