//! `EditableMesh` element storage, topology queries and edits.
//!
//! The element model follows Roblox's public class reference: each attribute
//! type owns a namespace of stable, type-tagged IDs; faces hold one attribute
//! ID per corner; bones carry a bind-pose `CFrame`, a parent and skinning
//! influence; FACS poses are per-bone `CFrame` lists keyed by action unit.
//!
//! Vertex normals are either manually assigned or automatic, in which case the
//! normal is the area-weighted average of the normals of the faces whose
//! corners use that normal ID. A quad face is treated as two triangles for the
//! triangle budget and for ray/point queries, split along the diagonal used by
//! [`MeshState::sub_triangles`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use mlua::{Lua, MultiValue, Value};
use rbx_math::{CFrame, Color3, Vector2, Vector3};

use super::{
    array_values, boolean_argument, cframe_argument, color3_argument, enum_argument, enum_value_of,
    integer_argument, invalid_argument, number_argument, optional, string_argument, table_argument,
    vector2_argument, vector3_argument,
};
use crate::host::HostState;

/// The documented vertex limit of one mesh.
const MAX_VERTICES: usize = 60_000;

/// The documented triangle limit; a quad counts as two triangles.
const MAX_TRIANGLES: usize = 20_000;

/// Bits 32 and above of an ID hold its attribute type.
const TAG_SHIFT: u32 = 32;

/// ID type tags, matching the order of `Enum.MeshAttribute`'s first entries.
const TAG_VERTEX: i64 = 1;
const TAG_NORMAL: i64 = 2;
const TAG_UV: i64 = 3;
const TAG_COLOR: i64 = 4;
const TAG_FACE: i64 = 5;
const TAG_BONE: i64 = 6;

/// The attribute type an ID belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IdKind {
    Vertex,
    Normal,
    UV,
    Color,
    Face,
    Bone,
}

impl IdKind {
    /// The type tag stored in the ID.
    fn tag(self) -> i64 {
        match self {
            Self::Vertex => TAG_VERTEX,
            Self::Normal => TAG_NORMAL,
            Self::UV => TAG_UV,
            Self::Color => TAG_COLOR,
            Self::Face => TAG_FACE,
            Self::Bone => TAG_BONE,
        }
    }

    /// The human-readable type name used in errors.
    fn name(self) -> &'static str {
        match self {
            Self::Vertex => "vertex",
            Self::Normal => "normal",
            Self::UV => "UV",
            Self::Color => "color",
            Self::Face => "face",
            Self::Bone => "bone",
        }
    }

    /// The debug-string prefix of the ID type (`IdDebugString`).
    pub(super) fn prefix(self) -> char {
        match self {
            Self::Vertex => 'v',
            Self::Normal => 'n',
            Self::UV => 'u',
            Self::Color => 'c',
            Self::Face => 'f',
            Self::Bone => 'b',
        }
    }

    /// The index of the type's serial counter.
    fn slot(self) -> usize {
        (self.tag() - 1) as usize
    }
}

/// Decodes the attribute type stored in an ID.
pub(super) fn id_kind(id: i64) -> Option<IdKind> {
    if id <= 0 {
        return None;
    }
    let kind = match id >> TAG_SHIFT {
        TAG_VERTEX => IdKind::Vertex,
        TAG_NORMAL => IdKind::Normal,
        TAG_UV => IdKind::UV,
        TAG_COLOR => IdKind::Color,
        TAG_FACE => IdKind::Face,
        TAG_BONE => IdKind::Bone,
        _ => return None,
    };
    (id & 0xffff_ffff != 0).then_some(kind)
}

/// The per-type serial number stored in an ID.
pub(super) fn id_serial(id: i64) -> i64 {
    id & 0xffff_ffff
}

/// One face corner: the vertex plus the attribute IDs used at it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Corner {
    pub(super) vertex: i64,
    pub(super) normal: i64,
    pub(super) uv: i64,
    pub(super) color: i64,
}

/// One bone of the mesh's skeleton.
#[derive(Clone, Debug)]
pub(super) struct Bone {
    pub(super) name: String,
    pub(super) parent: i64,
    pub(super) cframe: CFrame,
    pub(super) virtual_bone: bool,
}

/// The CPU representation behind one `EditableMesh`.
#[derive(Clone, Debug)]
pub(crate) struct MeshState {
    pub(super) destroyed: bool,
    pub(super) fixed_size: bool,
    pub(super) vertices: BTreeMap<i64, Vector3>,
    pub(super) faces: BTreeMap<i64, Vec<Corner>>,
    pub(super) normals: BTreeMap<i64, Option<Vector3>>,
    pub(super) uvs: BTreeMap<i64, Vector2>,
    pub(super) colors: BTreeMap<i64, (Color3, f32)>,
    pub(super) bones: BTreeMap<i64, Bone>,
    pub(super) vertex_bones: BTreeMap<i64, Vec<i64>>,
    pub(super) vertex_weights: BTreeMap<i64, Vec<f32>>,
    pub(super) facs_poses: BTreeMap<u32, Vec<(i64, CFrame)>>,
    pub(super) facs_corrective: BTreeMap<Vec<u32>, Vec<(i64, CFrame)>>,
    serials: [i64; 6],
}

impl MeshState {
    /// A blank mesh.
    pub(super) fn new(fixed_size: bool) -> Self {
        Self {
            destroyed: false,
            fixed_size,
            vertices: BTreeMap::new(),
            faces: BTreeMap::new(),
            normals: BTreeMap::new(),
            uvs: BTreeMap::new(),
            colors: BTreeMap::new(),
            bones: BTreeMap::new(),
            vertex_bones: BTreeMap::new(),
            vertex_weights: BTreeMap::new(),
            facs_poses: BTreeMap::new(),
            facs_corrective: BTreeMap::new(),
            serials: [0; 6],
        }
    }

    /// Refuses every member on a destroyed mesh.
    pub(super) fn ensure_alive(&self, member: &str) -> mlua::Result<()> {
        if self.destroyed {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member} cannot be used because the EditableMesh has been destroyed"
            )));
        }
        Ok(())
    }

    /// Refuses a topology change on a destroyed or fixed-size mesh.
    fn ensure_topology(&self, member: &str) -> mlua::Result<()> {
        self.ensure_alive(member)?;
        if self.fixed_size {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member} cannot change the topology of a fixed-size mesh"
            )));
        }
        Ok(())
    }

    /// Allocates a fresh ID of `kind`; IDs are never reused.
    fn allocate(&mut self, kind: IdKind) -> i64 {
        let slot = kind.slot();
        self.serials[slot] += 1;
        (kind.tag() << TAG_SHIFT) | self.serials[slot]
    }

    /// How many triangles the current faces describe.
    fn triangle_count(&self) -> usize {
        self.faces
            .values()
            .map(|corners| if corners.len() == 4 { 2 } else { 1 })
            .sum()
    }

    /// The required position of `vertex`.
    fn position(&self, vertex: i64, member: &str) -> mlua::Result<Vector3> {
        self.vertices
            .get(&vertex)
            .copied()
            .ok_or_else(|| invalid_id(member, IdKind::Vertex, vertex))
    }

    /// The required face corners.
    fn face(&self, face: i64, member: &str) -> mlua::Result<&[Corner]> {
        self.faces
            .get(&face)
            .map(Vec::as_slice)
            .ok_or_else(|| invalid_id(member, IdKind::Face, face))
    }

    /// Checks that `id` names a live element of `kind`.
    fn require(&self, id: i64, kind: IdKind, member: &str) -> mlua::Result<()> {
        let exists = match kind {
            IdKind::Vertex => self.vertices.contains_key(&id),
            IdKind::Normal => self.normals.contains_key(&id),
            IdKind::UV => self.uvs.contains_key(&id),
            IdKind::Color => self.colors.contains_key(&id),
            IdKind::Face => self.faces.contains_key(&id),
            IdKind::Bone => self.bones.contains_key(&id),
        };
        if exists && id_kind(id) == Some(kind) {
            Ok(())
        } else {
            Err(invalid_id(member, kind, id))
        }
    }

    /// The polygon normal of a face (Newell's method).
    fn face_normal(&self, corners: &[Corner]) -> Vector3 {
        let mut normal = Vector3::ZERO;
        if corners.len() < 3 {
            return normal;
        }
        for index in 0..corners.len() {
            let Some(current) = self.vertices.get(&corners[index].vertex) else {
                continue;
            };
            let Some(next) = self
                .vertices
                .get(&corners[(index + 1) % corners.len()].vertex)
            else {
                continue;
            };
            normal.x += (current.y - next.y) * (current.z + next.z);
            normal.y += (current.z - next.z) * (current.x + next.x);
            normal.z += (current.x - next.x) * (current.y + next.y);
        }
        if normal.magnitude() > 0.0 {
            normal.unit()
        } else {
            Vector3::ZERO
        }
    }

    /// The value of a normal ID; automatic normals are averaged from faces.
    fn normal_value(&self, normal: i64) -> Option<Vector3> {
        let manual = *self.normals.get(&normal)?;
        if let Some(value) = manual {
            return Some(value);
        }
        let mut sum = Vector3::ZERO;
        for corners in self.faces.values() {
            if corners.iter().any(|corner| corner.normal == normal) {
                sum = sum + self.face_normal(corners);
            }
        }
        Some(if sum.magnitude() > 0.0 {
            sum.unit()
        } else {
            Vector3::ZERO
        })
    }

    /// The first corner of `vertex` across all faces, in face order.
    fn existing_corner(&self, vertex: i64) -> Option<Corner> {
        for corners in self.faces.values() {
            if let Some(corner) = corners.iter().find(|corner| corner.vertex == vertex) {
                return Some(*corner);
            }
        }
        None
    }

    /// Adds a vertex and returns its ID.
    fn add_vertex(&mut self, position: Vector3, member: &str) -> mlua::Result<i64> {
        self.ensure_topology(member)?;
        if self.vertices.len() >= MAX_VERTICES {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member} cannot add more than {MAX_VERTICES} vertices"
            )));
        }
        let id = self.allocate(IdKind::Vertex);
        self.vertices.insert(id, position);
        Ok(id)
    }

    /// Adds a normal (`None` for automatic) and returns its ID.
    fn add_normal(&mut self, normal: Option<Vector3>) -> i64 {
        let id = self.allocate(IdKind::Normal);
        self.normals.insert(id, normal);
        id
    }

    /// Adds a UV coordinate and returns its ID.
    fn add_uv(&mut self, uv: Vector2) -> i64 {
        let id = self.allocate(IdKind::UV);
        self.uvs.insert(id, uv);
        id
    }

    /// Adds a color and alpha and returns its ID.
    fn add_color(&mut self, color: Color3, alpha: f32) -> i64 {
        let id = self.allocate(IdKind::Color);
        self.colors.insert(id, (color, alpha));
        id
    }

    /// Adds a triangle or quad face with automatic corner attributes.
    fn add_face(&mut self, vertices: &[i64], member: &str) -> mlua::Result<i64> {
        self.ensure_topology(member)?;
        if vertices.len() != 3 && vertices.len() != 4 {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member} expects 3 or 4 vertex IDs, got {}",
                vertices.len()
            )));
        }
        let mut seen = BTreeSet::new();
        for vertex in vertices {
            self.require(*vertex, IdKind::Vertex, member)?;
            if !seen.insert(*vertex) {
                return Err(mlua::Error::RuntimeError(format!(
                    "EditableMesh:{member} received the same vertex ID twice"
                )));
            }
        }
        let triangles = if vertices.len() == 4 { 2 } else { 1 };
        if self.triangle_count() + triangles > MAX_TRIANGLES {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member} cannot add more than {MAX_TRIANGLES} triangles"
            )));
        }
        let mut corners = Vec::with_capacity(vertices.len());
        for vertex in vertices {
            // A vertex that already belongs to a face reuses that face's
            // attribute IDs; a fresh vertex gets auto normal, (0, 0) UV and
            // white color IDs.
            let corner = match self.existing_corner(*vertex) {
                Some(corner) => Corner {
                    vertex: *vertex,
                    ..corner
                },
                None => Corner {
                    vertex: *vertex,
                    normal: self.add_normal(None),
                    uv: self.add_uv(Vector2::ZERO),
                    color: self.add_color(Color3::new(1.0, 1.0, 1.0), 1.0),
                },
            };
            corners.push(corner);
        }
        let id = self.allocate(IdKind::Face);
        self.faces.insert(id, corners);
        Ok(id)
    }

    /// The triangle decomposition of one face: up to two corner triples.
    pub(super) fn sub_triangles(corners: &[Corner]) -> Vec<[Corner; 3]> {
        match corners.len() {
            3 => vec![[corners[0], corners[1], corners[2]]],
            4 => vec![
                [corners[0], corners[1], corners[2]],
                [corners[0], corners[2], corners[3]],
            ],
            _ => Vec::new(),
        }
    }

    /// Removes faces and returns nothing.
    fn remove_face(&mut self, face: i64, member: &str) -> mlua::Result<()> {
        self.ensure_topology(member)?;
        self.require(face, IdKind::Face, member)?;
        self.faces.remove(&face);
        Ok(())
    }

    /// Removes every element not referenced by a face and returns the IDs.
    fn remove_unused(&mut self, member: &str) -> mlua::Result<Vec<i64>> {
        self.ensure_topology(member)?;
        let mut used_vertices = BTreeSet::new();
        let mut used_normals = BTreeSet::new();
        let mut used_uvs = BTreeSet::new();
        let mut used_colors = BTreeSet::new();
        for corners in self.faces.values() {
            for corner in corners {
                used_vertices.insert(corner.vertex);
                used_normals.insert(corner.normal);
                used_uvs.insert(corner.uv);
                used_colors.insert(corner.color);
            }
        }
        let mut removed = Vec::new();
        let unused_vertices: Vec<i64> = self
            .vertices
            .keys()
            .copied()
            .filter(|id| !used_vertices.contains(id))
            .collect();
        for id in unused_vertices {
            self.vertices.remove(&id);
            self.vertex_bones.remove(&id);
            self.vertex_weights.remove(&id);
            removed.push(id);
        }
        let unused_normals: Vec<i64> = self
            .normals
            .keys()
            .copied()
            .filter(|id| !used_normals.contains(id))
            .collect();
        for id in unused_normals {
            self.normals.remove(&id);
            removed.push(id);
        }
        let unused_uvs: Vec<i64> = self
            .uvs
            .keys()
            .copied()
            .filter(|id| !used_uvs.contains(id))
            .collect();
        for id in unused_uvs {
            self.uvs.remove(&id);
            removed.push(id);
        }
        let unused_colors: Vec<i64> = self
            .colors
            .keys()
            .copied()
            .filter(|id| !used_colors.contains(id))
            .collect();
        for id in unused_colors {
            self.colors.remove(&id);
            removed.push(id);
        }
        Ok(removed)
    }

    /// Merges vertices within `tolerance` and returns the old-to-new mapping.
    fn merge_vertices(&mut self, tolerance: f32, member: &str) -> mlua::Result<BTreeMap<i64, i64>> {
        self.ensure_topology(member)?;
        if !tolerance.is_finite() || tolerance < 0.0 {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member} expects a non-negative merge tolerance"
            )));
        }
        let ids: Vec<i64> = self.vertices.keys().copied().collect();
        let mut mapping: BTreeMap<i64, i64> = BTreeMap::new();
        for (index, keep) in ids.iter().enumerate() {
            if mapping.contains_key(keep) {
                continue;
            }
            let Some(position) = self.vertices.get(keep).copied() else {
                continue;
            };
            for other in &ids[index + 1..] {
                if mapping.contains_key(other) {
                    continue;
                }
                let Some(other_position) = self.vertices.get(other).copied() else {
                    continue;
                };
                if (other_position - position).magnitude() <= tolerance {
                    mapping.insert(*other, *keep);
                }
            }
        }
        if mapping.is_empty() {
            return Ok(mapping);
        }
        for corners in self.faces.values_mut() {
            for corner in corners.iter_mut() {
                if let Some(replacement) = mapping.get(&corner.vertex) {
                    corner.vertex = *replacement;
                }
            }
        }
        for old in mapping.keys() {
            self.vertices.remove(old);
            self.vertex_bones.remove(old);
            self.vertex_weights.remove(old);
        }
        Ok(mapping)
    }

    /// Splits every quad into two triangles along its shorter diagonal.
    fn triangulate(&mut self, member: &str) -> mlua::Result<()> {
        self.ensure_alive(member)?;
        let quads: Vec<i64> = self
            .faces
            .iter()
            .filter(|(_, corners)| corners.len() == 4)
            .map(|(id, _)| *id)
            .collect();
        for id in quads {
            let Some(corners) = self.faces.get(&id).cloned() else {
                continue;
            };
            let position = |index: usize| {
                self.vertices
                    .get(&corners[index].vertex)
                    .copied()
                    .unwrap_or(Vector3::ZERO)
            };
            let diagonal_02 = (position(0) - position(2)).magnitude();
            let diagonal_13 = (position(1) - position(3)).magnitude();
            let (first, second) = if diagonal_02 <= diagonal_13 {
                ([0, 1, 2], [0, 2, 3])
            } else {
                ([1, 2, 3], [1, 3, 0])
            };
            let first_corners: Vec<Corner> = first.iter().map(|index| corners[*index]).collect();
            let second_corners: Vec<Corner> = second.iter().map(|index| corners[*index]).collect();
            let new_id = self.allocate(IdKind::Face);
            self.faces.insert(id, first_corners);
            self.faces.insert(new_id, second_corners);
        }
        Ok(())
    }

    /// The vertices sharing an edge with `vertex`.
    fn adjacent_vertices(&self, vertex: i64) -> Vec<i64> {
        let mut result = Vec::new();
        for corners in self.faces.values() {
            let Some(index) = corners.iter().position(|corner| corner.vertex == vertex) else {
                continue;
            };
            let length = corners.len();
            if length < 2 {
                continue;
            }
            for offset in [length - 1, 1] {
                let neighbour = corners[(index + offset) % length].vertex;
                if neighbour != vertex && !result.contains(&neighbour) {
                    result.push(neighbour);
                }
            }
        }
        result
    }

    /// The faces sharing an edge with `face`.
    fn adjacent_faces(&self, face: i64, member: &str) -> mlua::Result<Vec<i64>> {
        self.require(face, IdKind::Face, member)?;
        let target = &self.faces[&face];
        let edges = face_edges(target);
        let mut result = Vec::new();
        for (id, corners) in &self.faces {
            if *id == face {
                continue;
            }
            let candidate = face_edges(corners);
            let shared = edges.iter().any(|edge| {
                candidate.iter().any(|other| {
                    (edge.0 == other.0 && edge.1 == other.1)
                        || (edge.0 == other.1 && edge.1 == other.0)
                })
            });
            if shared {
                result.push(*id);
            }
        }
        Ok(result)
    }

    /// The faces that reference `vertex`.
    fn faces_with_vertex(&self, vertex: i64) -> Vec<i64> {
        self.faces
            .iter()
            .filter(|(_, corners)| corners.iter().any(|corner| corner.vertex == vertex))
            .map(|(id, _)| *id)
            .collect()
    }

    /// The corner index of `vertex` inside `face`.
    fn corner_index(&self, face: i64, vertex: i64, member: &str) -> mlua::Result<usize> {
        let corners = self.face(face, member)?;
        corners
            .iter()
            .position(|corner| corner.vertex == vertex)
            .ok_or_else(|| {
                mlua::Error::RuntimeError(format!(
                    "EditableMesh:{member}: vertex {vertex} is not a corner of face {face}"
                ))
            })
    }

    /// Replaces one corner attribute of a face.
    fn set_corner(
        &mut self,
        face: i64,
        vertex: i64,
        kind: IdKind,
        id: i64,
        member: &str,
    ) -> mlua::Result<()> {
        self.require(id, kind, member)?;
        let index = self.corner_index(face, vertex, member)?;
        let Some(corners) = self.faces.get_mut(&face) else {
            return Err(invalid_id(member, IdKind::Face, face));
        };
        match kind {
            IdKind::Normal => corners[index].normal = id,
            IdKind::UV => corners[index].uv = id,
            IdKind::Color => corners[index].color = id,
            _ => return Err(invalid_argument(member, 2, kind.name())),
        }
        Ok(())
    }

    /// Assigns a full attribute array to a face's corners.
    fn set_face_attributes(
        &mut self,
        face: i64,
        kind: IdKind,
        ids: &[i64],
        member: &str,
    ) -> mlua::Result<()> {
        let length = self.face(face, member)?.len();
        if ids.len() != length {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member}: face {face} has {length} corners, got {} IDs",
                ids.len()
            )));
        }
        if kind == IdKind::Vertex {
            self.set_face_vertices(face, ids, member)?;
            return Ok(());
        }
        for id in ids {
            self.require(*id, kind, member)?;
        }
        let Some(corners) = self.faces.get_mut(&face) else {
            return Err(invalid_id(member, IdKind::Face, face));
        };
        for (corner, id) in corners.iter_mut().zip(ids) {
            match kind {
                IdKind::Normal => corner.normal = *id,
                IdKind::UV => corner.uv = *id,
                IdKind::Color => corner.color = *id,
                _ => return Err(invalid_argument(member, 1, kind.name())),
            }
        }
        Ok(())
    }

    /// Replaces a face's vertex IDs, preserving existing corner attributes.
    fn set_face_vertices(&mut self, face: i64, vertices: &[i64], member: &str) -> mlua::Result<()> {
        self.ensure_topology(member)?;
        if vertices.len() != 3 && vertices.len() != 4 {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member} expects 3 or 4 vertex IDs, got {}",
                vertices.len()
            )));
        }
        let previous = self.face(face, member)?.to_vec();
        let mut seen = BTreeSet::new();
        for vertex in vertices {
            self.require(*vertex, IdKind::Vertex, member)?;
            if !seen.insert(*vertex) {
                return Err(mlua::Error::RuntimeError(format!(
                    "EditableMesh:{member} received the same vertex ID twice"
                )));
            }
        }
        let before = if previous.len() == 4 {
            2
        } else if previous.len() == 3 {
            1
        } else {
            0
        };
        let after = if vertices.len() == 4 { 2 } else { 1 };
        if self.triangle_count() - before + after > MAX_TRIANGLES {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member} cannot add more than {MAX_TRIANGLES} triangles"
            )));
        }
        let mut corners = Vec::with_capacity(vertices.len());
        for (index, vertex) in vertices.iter().enumerate() {
            if let Some(existing) = previous.get(index) {
                corners.push(Corner {
                    vertex: *vertex,
                    ..*existing
                });
            } else {
                let corner = match self.existing_corner(*vertex) {
                    Some(corner) => Corner {
                        vertex: *vertex,
                        ..corner
                    },
                    None => Corner {
                        vertex: *vertex,
                        normal: self.add_normal(None),
                        uv: self.add_uv(Vector2::ZERO),
                        color: self.add_color(Color3::new(1.0, 1.0, 1.0), 1.0),
                    },
                };
                corners.push(corner);
            }
        }
        self.faces.insert(face, corners);
        Ok(())
    }

    /// Adds a bone from its documented property table.
    fn add_bone(&mut self, properties: &mlua::Table, member: &str) -> mlua::Result<i64> {
        self.ensure_topology(member)?;
        let mut name: Option<String> = None;
        let mut parent = 0;
        let mut cframe = CFrame::IDENTITY;
        let mut virtual_bone = false;
        for pair in properties.clone().pairs::<Value, Value>() {
            let (key, value) = pair?;
            let Value::String(key) = key else {
                continue;
            };
            let key = key.to_str()?.to_string();
            match key.as_str() {
                "Name" => {
                    let Value::String(text) = &value else {
                        return Err(mlua::Error::RuntimeError(
                            "EditableMesh:AddBone: Name must be a string".to_owned(),
                        ));
                    };
                    let text = text.to_str()?.to_string();
                    if text.chars().count() > 100 {
                        return Err(mlua::Error::RuntimeError(
                            "EditableMesh:AddBone: bone names can be at most 100 characters"
                                .to_owned(),
                        ));
                    }
                    name = Some(text);
                }
                "ParentId" => {
                    parent = integer_value(&value, "AddBone")?;
                }
                "CFrame" => {
                    cframe =
                        crate::datatypes::userdata::<CFrame>(&value, "CFrame").map_err(|_| {
                            mlua::Error::RuntimeError(
                                "EditableMesh:AddBone: CFrame must be a CFrame".to_owned(),
                            )
                        })?;
                }
                "Virtual" => {
                    let Value::Boolean(value) = value else {
                        return Err(mlua::Error::RuntimeError(
                            "EditableMesh:AddBone: Virtual must be a boolean".to_owned(),
                        ));
                    };
                    virtual_bone = value;
                }
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "EditableMesh:AddBone: Unknown option parameter: {other}"
                    )));
                }
            }
        }
        let Some(name) = name else {
            return Err(mlua::Error::RuntimeError(
                "EditableMesh:AddBone: boneProperties must include a Name".to_owned(),
            ));
        };
        if self.bones.values().any(|bone| bone.name == name) {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:AddBone: a bone named '{name}' already exists"
            )));
        }
        if parent != 0 {
            self.require(parent, IdKind::Bone, "AddBone")?;
        }
        let id = self.allocate(IdKind::Bone);
        self.bones.insert(
            id,
            Bone {
                name,
                parent,
                cframe,
                virtual_bone,
            },
        );
        Ok(id)
    }

    /// Removes a bone and every reference to it.
    fn remove_bone(&mut self, bone: i64, member: &str) -> mlua::Result<()> {
        self.ensure_topology(member)?;
        self.require(bone, IdKind::Bone, member)?;
        self.bones.remove(&bone);
        for child in self.bones.values_mut() {
            if child.parent == bone {
                child.parent = 0;
            }
        }
        // Weights stay index-aligned with the bone list, so the weight at the
        // removed bone's index is dropped too.
        for (vertex, bones) in self.vertex_bones.iter_mut() {
            if let Some(index) = bones.iter().position(|id| *id == bone) {
                bones.remove(index);
                if let Some(weights) = self.vertex_weights.get_mut(vertex)
                    && index < weights.len()
                {
                    weights.remove(index);
                }
            }
        }
        for poses in self.facs_poses.values_mut() {
            poses.retain(|(id, _)| *id != bone);
        }
        for poses in self.facs_corrective.values_mut() {
            poses.retain(|(id, _)| *id != bone);
        }
        Ok(())
    }

    /// Checks that every ID in `ids` names a bone, at most four of them.
    fn validate_skin_bones(&self, ids: &[i64], member: &str) -> mlua::Result<()> {
        if ids.len() > 4 {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableMesh:{member} accepts at most 4 bones per vertex"
            )));
        }
        for id in ids {
            self.require(*id, IdKind::Bone, member)?;
        }
        Ok(())
    }
}

/// The unordered edges of a face, in winding order.
fn face_edges(corners: &[Corner]) -> Vec<(i64, i64)> {
    if corners.len() < 2 {
        return Vec::new();
    }
    (0..corners.len())
        .map(|index| {
            (
                corners[index].vertex,
                corners[(index + 1) % corners.len()].vertex,
            )
        })
        .collect()
}

/// A typed invalid-ID error.
fn invalid_id(member: &str, kind: IdKind, id: i64) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "EditableMesh:{member}: {id} is not a valid {} ID",
        kind.name()
    ))
}

/// Wraps one value into a `MultiValue`.
fn one(lua: &Lua, value: impl mlua::IntoLua) -> mlua::Result<MultiValue> {
    Ok(MultiValue::from_vec(vec![value.into_lua(lua)?]))
}

/// A table of IDs in sequence order.
fn id_table(lua: &Lua, ids: impl IntoIterator<Item = i64>) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    for (index, id) in ids.into_iter().enumerate() {
        table.raw_set(index + 1, id)?;
    }
    Ok(Value::Table(table))
}

/// A table of ID arrays.
fn nested_id_table(lua: &Lua, groups: impl IntoIterator<Item = Vec<i64>>) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    for (index, ids) in groups.into_iter().enumerate() {
        table.raw_set(index + 1, id_table(lua, ids)?)?;
    }
    Ok(Value::Table(table))
}

/// Reads one integer value.
fn integer_value(value: &Value, member: &str) -> mlua::Result<i64> {
    match value {
        Value::Integer(number) => Ok(*number),
        Value::Number(number)
            if number.is_finite()
                && number.fract() == 0.0
                && *number >= -(2f64.powi(62))
                && *number <= 2f64.powi(62) =>
        {
            Ok(*number as i64)
        }
        _ => Err(mlua::Error::RuntimeError(format!(
            "EditableMesh:{member} expects an int64"
        ))),
    }
}

/// Reads one ID out of an array value.
fn array_id(value: &Value, member: &str) -> mlua::Result<i64> {
    integer_value(value, member).map_err(|_| {
        mlua::Error::RuntimeError(format!("EditableMesh:{member} expects an array of IDs"))
    })
}

/// Reads an array of IDs.
fn id_array(args: &[Value], index: usize, member: &str) -> mlua::Result<Vec<i64>> {
    let table = table_argument(args, index, member)?;
    array_values(table, member, index)?
        .iter()
        .map(|value| array_id(value, member))
        .collect()
}

/// Reads all remaining arguments as vertex IDs (`AddFace`).
fn variadic_ids(args: &[Value], member: &str) -> mlua::Result<Vec<i64>> {
    (0..args.len())
        .map(|index| integer_argument(args, index, member))
        .collect()
}

/// The action-unit name of a FACS value.
fn facs_name(host: &Rc<RefCell<HostState>>, value: u32) -> Option<String> {
    let items = host.borrow().metadata.enum_items("FacsActionUnit")?;
    items
        .iter()
        .find(|(_, item)| *item == value)
        .map(|(name, _)| name.clone())
}

/// Requires a FACS action-unit value.
fn facs_argument(
    host: &Rc<RefCell<HostState>>,
    args: &[Value],
    index: usize,
    member: &str,
) -> mlua::Result<u32> {
    let value = enum_argument(args, index, "FacsActionUnit", member)?;
    if facs_name(host, value).is_none() {
        return Err(invalid_argument(member, index, "FacsActionUnit"));
    }
    Ok(value)
}

/// Builds the two arrays of a pose result.
fn pose_values(lua: &Lua, pose: Option<&Vec<(i64, CFrame)>>) -> mlua::Result<MultiValue> {
    let bones = lua.create_table()?;
    let frames = lua.create_table()?;
    if let Some(pose) = pose {
        for (index, (bone, cframe)) in pose.iter().enumerate() {
            bones.raw_set(index + 1, *bone)?;
            frames.raw_set(index + 1, crate::datatypes::create_userdata(lua, *cframe)?)?;
        }
    }
    Ok(MultiValue::from_vec(vec![
        Value::Table(bones),
        Value::Table(frames),
    ]))
}

/// Dispatches one `EditableMesh` member on a live state.
pub(super) fn call(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    state: &Rc<RefCell<MeshState>>,
    member: &str,
    args: &[Value],
) -> mlua::Result<MultiValue> {
    let mut mesh = state.borrow_mut();
    if member != "Destroy" {
        mesh.ensure_alive(member)?;
    }
    match member {
        // ------------------------------------------------------------------
        // Creation and element access
        // ------------------------------------------------------------------
        "AddVertex" => {
            let position = vector3_argument(args, 0, member)?;
            let id = mesh.add_vertex(position, member)?;
            one(lua, id)
        }
        "AddNormal" => {
            let normal = match optional(args, 0) {
                None => None,
                Some(value) => Some(
                    crate::datatypes::userdata::<Vector3>(value, "Vector3")
                        .map_err(|_| invalid_argument(member, 0, "Vector3?"))?,
                ),
            };
            let id = mesh.add_normal(normal);
            one(lua, id)
        }
        "AddUV" => {
            let uv = vector2_argument(args, 0, member)?;
            one(lua, mesh.add_uv(uv))
        }
        "AddColor" => {
            let color = color3_argument(args, 0, member)?;
            let alpha = number_argument(args, 1, member)?;
            one(lua, mesh.add_color(color, alpha))
        }
        "AddFace" => {
            let vertices = variadic_ids(args, member)?;
            one(lua, mesh.add_face(&vertices, member)?)
        }
        "AddTriangle" => {
            let first = integer_argument(args, 0, member)?;
            let second = integer_argument(args, 1, member)?;
            let third = integer_argument(args, 2, member)?;
            one(lua, mesh.add_face(&[first, second, third], member)?)
        }
        "GetVertices" => one(lua, id_table(lua, mesh.vertices.keys().copied())?),
        "GetFaces" => one(lua, id_table(lua, mesh.faces.keys().copied())?),
        "GetNormals" => one(lua, id_table(lua, mesh.normals.keys().copied())?),
        "GetUVs" => one(lua, id_table(lua, mesh.uvs.keys().copied())?),
        "GetColors" => one(lua, id_table(lua, mesh.colors.keys().copied())?),
        "GetPosition" => {
            let vertex = integer_argument(args, 0, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            one(
                lua,
                crate::datatypes::create_userdata(lua, mesh.position(vertex, member)?)?,
            )
        }
        "SetPosition" => {
            let vertex = integer_argument(args, 0, member)?;
            let position = vector3_argument(args, 1, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            mesh.vertices.insert(vertex, position);
            Ok(MultiValue::new())
        }
        "GetNormal" => {
            let normal = integer_argument(args, 0, member)?;
            let value = if id_kind(normal) == Some(IdKind::Normal) {
                mesh.normal_value(normal)
            } else {
                None
            };
            match value {
                Some(normal) => one(lua, crate::datatypes::create_userdata(lua, normal)?),
                None => one(lua, Value::Nil),
            }
        }
        "SetNormal" => {
            let normal = integer_argument(args, 0, member)?;
            let value = vector3_argument(args, 1, member)?;
            mesh.require(normal, IdKind::Normal, member)?;
            mesh.normals.insert(normal, Some(value));
            Ok(MultiValue::new())
        }
        "ResetNormal" => {
            let normal = integer_argument(args, 0, member)?;
            mesh.require(normal, IdKind::Normal, member)?;
            mesh.normals.insert(normal, None);
            Ok(MultiValue::new())
        }
        "GetUV" => {
            let uv = integer_argument(args, 0, member)?;
            match mesh.uvs.get(&uv) {
                Some(value) => one(lua, crate::datatypes::create_userdata(lua, *value)?),
                None => one(lua, Value::Nil),
            }
        }
        "SetUV" => {
            let uv = integer_argument(args, 0, member)?;
            let value = vector2_argument(args, 1, member)?;
            mesh.require(uv, IdKind::UV, member)?;
            mesh.uvs.insert(uv, value);
            Ok(MultiValue::new())
        }
        "GetColor" => {
            let color = integer_argument(args, 0, member)?;
            match mesh.colors.get(&color) {
                Some((value, _)) => one(lua, crate::datatypes::create_userdata(lua, *value)?),
                None => one(lua, Value::Nil),
            }
        }
        "GetColorAlpha" => {
            let color = integer_argument(args, 0, member)?;
            match mesh.colors.get(&color) {
                Some((_, alpha)) => one(lua, *alpha),
                None => one(lua, Value::Nil),
            }
        }
        "SetColor" => {
            let color = integer_argument(args, 0, member)?;
            let value = color3_argument(args, 1, member)?;
            mesh.require(color, IdKind::Color, member)?;
            if let Some(entry) = mesh.colors.get_mut(&color) {
                entry.0 = value;
            }
            Ok(MultiValue::new())
        }
        "SetColorAlpha" => {
            let color = integer_argument(args, 0, member)?;
            let alpha = number_argument(args, 1, member)?;
            mesh.require(color, IdKind::Color, member)?;
            if let Some(entry) = mesh.colors.get_mut(&color) {
                entry.1 = alpha.clamp(0.0, 1.0);
            }
            Ok(MultiValue::new())
        }
        "GetFaceVertices" => {
            let face = integer_argument(args, 0, member)?;
            let corners = mesh.face(face, member)?;
            one(
                lua,
                id_table(lua, corners.iter().map(|corner| corner.vertex))?,
            )
        }
        "GetFaceNormals" => {
            let face = integer_argument(args, 0, member)?;
            let corners = mesh.face(face, member)?;
            one(
                lua,
                id_table(lua, corners.iter().map(|corner| corner.normal))?,
            )
        }
        "GetFaceUVs" => {
            let face = integer_argument(args, 0, member)?;
            let corners = mesh.face(face, member)?;
            one(lua, id_table(lua, corners.iter().map(|corner| corner.uv))?)
        }
        "GetFaceColors" => {
            let face = integer_argument(args, 0, member)?;
            let corners = mesh.face(face, member)?;
            one(
                lua,
                id_table(lua, corners.iter().map(|corner| corner.color))?,
            )
        }
        "GetVertexFaceNormal" => {
            let vertex = integer_argument(args, 0, member)?;
            let face = integer_argument(args, 1, member)?;
            let index = mesh.corner_index(face, vertex, member)?;
            one(lua, mesh.faces[&face][index].normal)
        }
        "GetVertexFaceUV" => {
            let vertex = integer_argument(args, 0, member)?;
            let face = integer_argument(args, 1, member)?;
            let index = mesh.corner_index(face, vertex, member)?;
            one(lua, mesh.faces[&face][index].uv)
        }
        "GetVertexFaceColor" => {
            let vertex = integer_argument(args, 0, member)?;
            let face = integer_argument(args, 1, member)?;
            let index = mesh.corner_index(face, vertex, member)?;
            one(lua, mesh.faces[&face][index].color)
        }
        "GetVertexFaces" => {
            let vertex = integer_argument(args, 0, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            one(lua, id_table(lua, mesh.faces_with_vertex(vertex))?)
        }
        "GetVertexNormals" => {
            let vertex = integer_argument(args, 0, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            one(
                lua,
                id_table(lua, corner_attribute(&mesh, vertex, |corner| corner.normal))?,
            )
        }
        "GetVertexUVs" => {
            let vertex = integer_argument(args, 0, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            one(
                lua,
                id_table(lua, corner_attribute(&mesh, vertex, |corner| corner.uv))?,
            )
        }
        "GetVertexColors" => {
            let vertex = integer_argument(args, 0, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            one(
                lua,
                id_table(lua, corner_attribute(&mesh, vertex, |corner| corner.color))?,
            )
        }
        "SetVertexFaceNormal" => {
            let vertex = integer_argument(args, 0, member)?;
            let face = integer_argument(args, 1, member)?;
            let normal = integer_argument(args, 2, member)?;
            mesh.set_corner(face, vertex, IdKind::Normal, normal, member)?;
            Ok(MultiValue::new())
        }
        "SetVertexFaceUV" => {
            let vertex = integer_argument(args, 0, member)?;
            let face = integer_argument(args, 1, member)?;
            let uv = integer_argument(args, 2, member)?;
            mesh.set_corner(face, vertex, IdKind::UV, uv, member)?;
            Ok(MultiValue::new())
        }
        "SetVertexFaceColor" => {
            let vertex = integer_argument(args, 0, member)?;
            let face = integer_argument(args, 1, member)?;
            let color = integer_argument(args, 2, member)?;
            mesh.set_corner(face, vertex, IdKind::Color, color, member)?;
            Ok(MultiValue::new())
        }
        "SetFaceVertices" => {
            let face = integer_argument(args, 0, member)?;
            let vertices = id_array(args, 1, member)?;
            mesh.set_face_vertices(face, &vertices, member)?;
            Ok(MultiValue::new())
        }
        "SetFaceNormals" => {
            let face = integer_argument(args, 0, member)?;
            let ids = id_array(args, 1, member)?;
            mesh.set_face_attributes(face, IdKind::Normal, &ids, member)?;
            Ok(MultiValue::new())
        }
        "SetFaceUVs" => {
            let face = integer_argument(args, 0, member)?;
            let ids = id_array(args, 1, member)?;
            mesh.set_face_attributes(face, IdKind::UV, &ids, member)?;
            Ok(MultiValue::new())
        }
        "SetFaceColors" => {
            let face = integer_argument(args, 0, member)?;
            let ids = id_array(args, 1, member)?;
            mesh.set_face_attributes(face, IdKind::Color, &ids, member)?;
            Ok(MultiValue::new())
        }
        "GetFacesWithNormal" => {
            let normal = integer_argument(args, 0, member)?;
            mesh.require(normal, IdKind::Normal, member)?;
            one(
                lua,
                id_table(
                    lua,
                    faces_with_attribute(&mesh, |corner| corner.normal == normal),
                )?,
            )
        }
        "GetFacesWithUV" => {
            let uv = integer_argument(args, 0, member)?;
            mesh.require(uv, IdKind::UV, member)?;
            one(
                lua,
                id_table(lua, faces_with_attribute(&mesh, |corner| corner.uv == uv))?,
            )
        }
        "GetFacesWithColor" => {
            let color = integer_argument(args, 0, member)?;
            mesh.require(color, IdKind::Color, member)?;
            one(
                lua,
                id_table(
                    lua,
                    faces_with_attribute(&mesh, |corner| corner.color == color),
                )?,
            )
        }
        "GetVerticesWithNormal" => {
            let normal = integer_argument(args, 0, member)?;
            mesh.require(normal, IdKind::Normal, member)?;
            one(
                lua,
                id_table(
                    lua,
                    vertices_with_attribute(&mesh, |corner| corner.normal == normal),
                )?,
            )
        }
        "GetVerticesWithUV" => {
            let uv = integer_argument(args, 0, member)?;
            mesh.require(uv, IdKind::UV, member)?;
            one(
                lua,
                id_table(
                    lua,
                    vertices_with_attribute(&mesh, |corner| corner.uv == uv),
                )?,
            )
        }
        "GetVerticesWithColor" => {
            let color = integer_argument(args, 0, member)?;
            mesh.require(color, IdKind::Color, member)?;
            one(
                lua,
                id_table(
                    lua,
                    vertices_with_attribute(&mesh, |corner| corner.color == color),
                )?,
            )
        }
        "GetFacesWithAttribute" => {
            let id = integer_argument(args, 0, member)?;
            match id_kind(id) {
                Some(IdKind::Vertex) => {
                    mesh.require(id, IdKind::Vertex, member)?;
                    one(
                        lua,
                        id_table(
                            lua,
                            faces_with_attribute(&mesh, |corner| corner.vertex == id),
                        )?,
                    )
                }
                Some(IdKind::Normal) => {
                    mesh.require(id, IdKind::Normal, member)?;
                    one(
                        lua,
                        id_table(
                            lua,
                            faces_with_attribute(&mesh, |corner| corner.normal == id),
                        )?,
                    )
                }
                Some(IdKind::UV) => {
                    mesh.require(id, IdKind::UV, member)?;
                    one(
                        lua,
                        id_table(lua, faces_with_attribute(&mesh, |corner| corner.uv == id))?,
                    )
                }
                Some(IdKind::Color) => {
                    mesh.require(id, IdKind::Color, member)?;
                    one(
                        lua,
                        id_table(
                            lua,
                            faces_with_attribute(&mesh, |corner| corner.color == id),
                        )?,
                    )
                }
                _ => Err(invalid_argument(member, 0, "attribute ID")),
            }
        }
        "GetVerticesWithAttribute" => {
            let id = integer_argument(args, 0, member)?;
            match id_kind(id) {
                Some(IdKind::Face) => {
                    mesh.require(id, IdKind::Face, member)?;
                    one(
                        lua,
                        id_table(lua, mesh.faces[&id].iter().map(|corner| corner.vertex))?,
                    )
                }
                Some(IdKind::Normal) => {
                    mesh.require(id, IdKind::Normal, member)?;
                    one(
                        lua,
                        id_table(
                            lua,
                            vertices_with_attribute(&mesh, |corner| corner.normal == id),
                        )?,
                    )
                }
                Some(IdKind::UV) => {
                    mesh.require(id, IdKind::UV, member)?;
                    one(
                        lua,
                        id_table(
                            lua,
                            vertices_with_attribute(&mesh, |corner| corner.uv == id),
                        )?,
                    )
                }
                Some(IdKind::Color) => {
                    mesh.require(id, IdKind::Color, member)?;
                    one(
                        lua,
                        id_table(
                            lua,
                            vertices_with_attribute(&mesh, |corner| corner.color == id),
                        )?,
                    )
                }
                _ => Err(invalid_argument(member, 0, "attribute ID")),
            }
        }

        // ------------------------------------------------------------------
        // Batch operations
        // ------------------------------------------------------------------
        "BatchAdd" => {
            let attribute = enum_argument(args, 0, "MeshAttribute", member)?;
            batch_add(lua, &mut mesh, attribute, args, member)
        }
        "BatchGetValues" => {
            let ids = id_array(args, 0, member)?;
            batch_get_values(lua, &mesh, &ids, member)
        }
        "BatchGetFaceAttributes" => {
            let attribute = enum_argument(args, 0, "MeshAttribute", member)?;
            let faces = id_array(args, 1, member)?;
            let kind = require_attribute(
                mesh_attribute_kind(attribute, member)?,
                &[IdKind::Vertex, IdKind::Normal, IdKind::Color, IdKind::UV],
                member,
            )?;
            let mut groups = Vec::with_capacity(faces.len());
            for face in faces {
                let corners = mesh.face(face, member)?;
                groups.push(
                    corners
                        .iter()
                        .map(|corner| match kind {
                            IdKind::Vertex => corner.vertex,
                            IdKind::Normal => corner.normal,
                            IdKind::UV => corner.uv,
                            IdKind::Color => corner.color,
                            _ => corner.vertex,
                        })
                        .collect(),
                );
            }
            one(lua, nested_id_table(lua, groups)?)
        }
        "BatchGetVertexAttributes" => {
            let attribute = enum_argument(args, 0, "MeshAttribute", member)?;
            let vertices = id_array(args, 1, member)?;
            let kind = require_attribute(
                mesh_attribute_kind(attribute, member)?,
                &[IdKind::Normal, IdKind::Color, IdKind::UV, IdKind::Face],
                member,
            )?;
            let mut groups = Vec::with_capacity(vertices.len());
            for vertex in vertices {
                mesh.require(vertex, IdKind::Vertex, member)?;
                if kind == IdKind::Face {
                    groups.push(mesh.faces_with_vertex(vertex));
                } else {
                    groups.push(corner_attribute(&mesh, vertex, |corner| match kind {
                        IdKind::Normal => corner.normal,
                        IdKind::UV => corner.uv,
                        IdKind::Color => corner.color,
                        _ => corner.vertex,
                    }));
                }
            }
            one(lua, nested_id_table(lua, groups)?)
        }
        "BatchGetVertexFaceAttributes" => {
            let attribute = enum_argument(args, 0, "MeshAttribute", member)?;
            let vertices = id_array(args, 1, member)?;
            let faces = id_array(args, 2, member)?;
            if vertices.len() != faces.len() {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:BatchGetVertexFaceAttributes expects vertexIds and faceIds of the same length"
                        .to_owned(),
                ));
            }
            let kind = require_attribute(
                mesh_attribute_kind(attribute, member)?,
                &[IdKind::Normal, IdKind::Color, IdKind::UV],
                member,
            )?;
            let mut ids = Vec::with_capacity(vertices.len());
            for (vertex, face) in vertices.into_iter().zip(faces) {
                let index = mesh.corner_index(face, vertex, member)?;
                let corner = mesh.faces[&face][index];
                ids.push(match kind {
                    IdKind::Normal => corner.normal,
                    IdKind::UV => corner.uv,
                    IdKind::Color => corner.color,
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "EditableMesh:BatchGetVertexFaceAttributes does not support this MeshAttribute"
                                .to_owned(),
                        ));
                    }
                });
            }
            one(lua, id_table(lua, ids)?)
        }
        "BatchSetValues" => {
            let ids = id_array(args, 0, member)?;
            batch_set_values(&mut mesh, &ids, args, member)?;
            Ok(MultiValue::new())
        }
        "BatchSetFaceAttributes" => {
            let faces = id_array(args, 0, member)?;
            let arrays = table_argument(args, 1, member)?.clone();
            let groups = array_values(&arrays, member, 1)?;
            if faces.len() != groups.len() {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:BatchSetFaceAttributes expects faceIds and attrIdArrays of the same length"
                        .to_owned(),
                ));
            }
            let mut parsed: Vec<(i64, Vec<Value>)> = Vec::with_capacity(faces.len());
            for (face, group) in faces.into_iter().zip(groups) {
                let Value::Table(table) = group else {
                    return Err(mlua::Error::RuntimeError(
                        "EditableMesh:BatchSetFaceAttributes expects a 2D array of IDs".to_owned(),
                    ));
                };
                parsed.push((face, array_values(&table, member, 1)?));
            }
            let kind = parsed
                .iter()
                .flat_map(|(_, values)| values.iter())
                .next()
                .map(|value| array_id(value, member))
                .transpose()?
                .and_then(id_kind);
            let Some(kind) = kind else {
                return Ok(MultiValue::new());
            };
            if !matches!(
                kind,
                IdKind::Vertex | IdKind::Normal | IdKind::UV | IdKind::Color
            ) {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:BatchSetFaceAttributes expects vertex, normal, UV or color IDs"
                        .to_owned(),
                ));
            }
            for (face, values) in parsed {
                let ids: Vec<i64> = values
                    .iter()
                    .map(|value| array_id(value, member))
                    .collect::<mlua::Result<_>>()?;
                mesh.set_face_attributes(face, kind, &ids, member)?;
            }
            Ok(MultiValue::new())
        }
        "BatchSetVertexFaceAttributes" => {
            let vertices = id_array(args, 0, member)?;
            let faces = id_array(args, 1, member)?;
            let attributes = id_array(args, 2, member)?;
            if vertices.len() != faces.len() || vertices.len() != attributes.len() {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:BatchSetVertexFaceAttributes expects arrays of the same length"
                        .to_owned(),
                ));
            }
            let kind = attributes.first().and_then(|id| id_kind(*id));
            let Some(kind) = kind else {
                return Ok(MultiValue::new());
            };
            if !matches!(kind, IdKind::Normal | IdKind::UV | IdKind::Color) {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:BatchSetVertexFaceAttributes expects normal, UV or color IDs"
                        .to_owned(),
                ));
            }
            for ((vertex, face), attribute) in vertices.into_iter().zip(faces).zip(attributes) {
                mesh.set_corner(face, vertex, kind, attribute, member)?;
            }
            Ok(MultiValue::new())
        }
        "BatchRemove" => {
            let faces = id_array(args, 0, member)?;
            mesh.ensure_topology(member)?;
            let unique: BTreeSet<i64> = faces.iter().copied().collect();
            for face in &unique {
                mesh.require(*face, IdKind::Face, member)?;
            }
            for face in unique {
                mesh.faces.remove(&face);
            }
            Ok(MultiValue::new())
        }

        // ------------------------------------------------------------------
        // Topology and queries
        // ------------------------------------------------------------------
        "RemoveFace" => {
            let face = integer_argument(args, 0, member)?;
            mesh.remove_face(face, member)?;
            Ok(MultiValue::new())
        }
        "RemoveUnused" => {
            let removed = mesh.remove_unused(member)?;
            one(lua, id_table(lua, removed)?)
        }
        "Clear" => {
            mesh.ensure_topology(member)?;
            mesh.vertices.clear();
            mesh.faces.clear();
            mesh.normals.clear();
            mesh.uvs.clear();
            mesh.colors.clear();
            mesh.bones.clear();
            mesh.vertex_bones.clear();
            mesh.vertex_weights.clear();
            mesh.facs_poses.clear();
            mesh.facs_corrective.clear();
            Ok(MultiValue::new())
        }
        "Destroy" => {
            mesh.destroyed = true;
            mesh.vertices.clear();
            mesh.faces.clear();
            mesh.normals.clear();
            mesh.uvs.clear();
            mesh.colors.clear();
            mesh.bones.clear();
            mesh.vertex_bones.clear();
            mesh.vertex_weights.clear();
            mesh.facs_poses.clear();
            mesh.facs_corrective.clear();
            Ok(MultiValue::new())
        }
        "Triangulate" => {
            // Splitting a quad into two triangles keeps the triangle budget
            // unchanged, so the reference documents this call for the
            // fixed-size meshes produced by `CreateEditableMeshAsync`.
            mesh.ensure_alive(member)?;
            mesh.triangulate(member)?;
            Ok(MultiValue::new())
        }
        "GetCenter" => {
            let (center, _) = super::mesh_bounds(&mesh);
            one(lua, crate::datatypes::create_userdata(lua, center)?)
        }
        "GetSize" => {
            let (_, size) = super::mesh_bounds(&mesh);
            one(lua, crate::datatypes::create_userdata(lua, size)?)
        }
        "GetAdjacentVertices" => {
            let vertex = integer_argument(args, 0, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            one(lua, id_table(lua, mesh.adjacent_vertices(vertex))?)
        }
        "GetAdjacentFaces" => {
            let face = integer_argument(args, 0, member)?;
            one(lua, id_table(lua, mesh.adjacent_faces(face, member)?)?)
        }
        "FindClosestVertex" => {
            let point = vector3_argument(args, 0, member)?;
            let mut best: Option<(f32, i64)> = None;
            for (id, position) in &mesh.vertices {
                let distance = (*position - point).magnitude();
                if best.is_none_or(|(current, _)| distance < current) {
                    best = Some((distance, *id));
                }
            }
            match best {
                Some((_, id)) => one(lua, id),
                None => Err(mlua::Error::RuntimeError(format!(
                    "EditableMesh:{member} has no vertices to search"
                ))),
            }
        }
        "FindVerticesWithinSphere" => {
            let center = vector3_argument(args, 0, member)?;
            let radius = number_argument(args, 1, member)?;
            let mut ids = Vec::new();
            if radius >= 0.0 {
                for (id, position) in &mesh.vertices {
                    if (*position - center).magnitude() <= radius {
                        ids.push(*id);
                    }
                }
            }
            one(lua, id_table(lua, ids)?)
        }
        "FindClosestPointOnSurface" => {
            let point = vector3_argument(args, 0, member)?;
            closest_on_surface(lua, &mesh, point, member)
        }
        "RaycastLocal" => {
            let origin = vector3_argument(args, 0, member)?;
            let direction = vector3_argument(args, 1, member)?;
            raycast_local(lua, &mesh, origin, direction)
        }
        "MergeVertices" => {
            let tolerance = number_argument(args, 0, member)?;
            let mapping = mesh.merge_vertices(tolerance, member)?;
            let table = lua.create_table()?;
            for (old, new) in mapping {
                table.raw_set(old, new)?;
            }
            one(lua, Value::Table(table))
        }
        "IdDebugString" => {
            let id = integer_argument(args, 0, member)?;
            let Some(kind) = id_kind(id) else {
                return Err(invalid_argument(member, 0, "element ID"));
            };
            one(lua, format!("{}{}", kind.prefix(), id_serial(id)))
        }

        // ------------------------------------------------------------------
        // Bones and skinning
        // ------------------------------------------------------------------
        "AddBone" => {
            let properties = table_argument(args, 0, member)?;
            one(lua, mesh.add_bone(properties, member)?)
        }
        "RemoveBone" => {
            let bone = integer_argument(args, 0, member)?;
            mesh.remove_bone(bone, member)?;
            Ok(MultiValue::new())
        }
        "GetBones" => one(lua, id_table(lua, mesh.bones.keys().copied())?),
        "GetBoneName" => {
            let bone = integer_argument(args, 0, member)?;
            mesh.require(bone, IdKind::Bone, member)?;
            one(lua, mesh.bones[&bone].name.clone())
        }
        "GetBoneByName" => {
            let name = string_argument(args, 0, member)?;
            match mesh.bones.iter().find(|(_, bone)| bone.name == name) {
                Some((id, _)) => one(lua, *id),
                None => Err(mlua::Error::RuntimeError(format!(
                    "EditableMesh:GetBoneByName: no bone named '{name}'"
                ))),
            }
        }
        "SetBoneName" => {
            let bone = integer_argument(args, 0, member)?;
            let name = string_argument(args, 1, member)?;
            mesh.require(bone, IdKind::Bone, member)?;
            if name.chars().count() > 100 {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:SetBoneName: bone names can be at most 100 characters".to_owned(),
                ));
            }
            if mesh
                .bones
                .iter()
                .any(|(id, other)| *id != bone && other.name == name)
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "EditableMesh:SetBoneName: a bone named '{name}' already exists"
                )));
            }
            if let Some(entry) = mesh.bones.get_mut(&bone) {
                entry.name = name;
            }
            Ok(MultiValue::new())
        }
        "GetBoneCFrame" => {
            let bone = integer_argument(args, 0, member)?;
            mesh.require(bone, IdKind::Bone, member)?;
            one(
                lua,
                crate::datatypes::create_userdata(lua, mesh.bones[&bone].cframe)?,
            )
        }
        "SetBoneCFrame" => {
            let bone = integer_argument(args, 0, member)?;
            let cframe = cframe_argument(args, 1, member)?;
            mesh.require(bone, IdKind::Bone, member)?;
            if let Some(entry) = mesh.bones.get_mut(&bone) {
                entry.cframe = cframe;
            }
            Ok(MultiValue::new())
        }
        "GetBoneIsVirtual" => {
            let bone = integer_argument(args, 0, member)?;
            mesh.require(bone, IdKind::Bone, member)?;
            one(lua, mesh.bones[&bone].virtual_bone)
        }
        "SetBoneIsVirtual" => {
            let bone = integer_argument(args, 0, member)?;
            let virtual_bone = boolean_argument(args, 1, member)?;
            mesh.require(bone, IdKind::Bone, member)?;
            if let Some(entry) = mesh.bones.get_mut(&bone) {
                entry.virtual_bone = virtual_bone;
            }
            Ok(MultiValue::new())
        }
        "GetBoneParent" => {
            let bone = integer_argument(args, 0, member)?;
            mesh.require(bone, IdKind::Bone, member)?;
            one(lua, mesh.bones[&bone].parent)
        }
        "SetBoneParent" => {
            let bone = integer_argument(args, 0, member)?;
            let parent = integer_argument(args, 1, member)?;
            mesh.require(bone, IdKind::Bone, member)?;
            if parent != 0 {
                mesh.require(parent, IdKind::Bone, member)?;
                let mut cursor = parent;
                let mut guard = 0;
                while cursor != 0 {
                    if cursor == bone {
                        return Err(mlua::Error::RuntimeError(
                            "EditableMesh:SetBoneParent: the parent would create a cycle"
                                .to_owned(),
                        ));
                    }
                    cursor = mesh
                        .bones
                        .get(&cursor)
                        .map(|entry| entry.parent)
                        .unwrap_or(0);
                    guard += 1;
                    if guard > mesh.bones.len() {
                        break;
                    }
                }
            }
            if let Some(entry) = mesh.bones.get_mut(&bone) {
                entry.parent = parent;
            }
            Ok(MultiValue::new())
        }
        "GetVertexBones" => {
            let vertex = integer_argument(args, 0, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            let bones = mesh.vertex_bones.get(&vertex).cloned().unwrap_or_default();
            one(lua, id_table(lua, bones)?)
        }
        "SetVertexBones" => {
            let vertex = integer_argument(args, 0, member)?;
            let bones = id_array(args, 1, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            mesh.validate_skin_bones(&bones, member)?;
            mesh.vertex_weights
                .entry(vertex)
                .or_insert_with(|| vec![0.0; bones.len()]);
            if let Some(weights) = mesh.vertex_weights.get_mut(&vertex) {
                weights.resize(bones.len(), 0.0);
            }
            mesh.vertex_bones.insert(vertex, bones);
            Ok(MultiValue::new())
        }
        "GetVertexBoneWeights" => {
            let vertex = integer_argument(args, 0, member)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            let weights = mesh
                .vertex_weights
                .get(&vertex)
                .cloned()
                .unwrap_or_default();
            let table = lua.create_table()?;
            for (index, weight) in weights.iter().enumerate() {
                table.raw_set(index + 1, *weight)?;
            }
            one(lua, Value::Table(table))
        }
        "SetVertexBoneWeights" => {
            let vertex = integer_argument(args, 0, member)?;
            let table = table_argument(args, 1, member)?;
            let values = array_values(table, member, 1)?;
            mesh.require(vertex, IdKind::Vertex, member)?;
            let bones = mesh.vertex_bones.get(&vertex).cloned().unwrap_or_default();
            if values.len() != bones.len() {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:SetVertexBoneWeights expects one weight per bone of the vertex"
                        .to_owned(),
                ));
            }
            let mut weights = Vec::with_capacity(values.len());
            for value in &values {
                let weight = crate::datatypes::number(value)
                    .map_err(|_| invalid_argument(member, 1, "number"))?;
                if !weight.is_finite() || !(0.0..=1.0).contains(&weight) {
                    return Err(mlua::Error::RuntimeError(
                        "EditableMesh:SetVertexBoneWeights expects weights between 0 and 1"
                            .to_owned(),
                    ));
                }
                weights.push(weight);
            }
            mesh.vertex_weights.insert(vertex, weights);
            Ok(MultiValue::new())
        }

        // ------------------------------------------------------------------
        // FACS poses
        // ------------------------------------------------------------------
        "GetFacsPoses" => {
            let table = lua.create_table()?;
            for (index, action) in mesh.facs_poses.keys().enumerate() {
                table.raw_set(
                    index + 1,
                    crate::anim_api::enum_item_for_value(lua, host, "FacsActionUnit", *action)?,
                )?;
            }
            one(lua, Value::Table(table))
        }
        "GetFacsPose" => {
            let action = facs_argument(host, args, 0, member)?;
            pose_values(lua, mesh.facs_poses.get(&action))
        }
        "SetFacsPose" => {
            let action = facs_argument(host, args, 0, member)?;
            let bones = id_array(args, 1, member)?;
            let cframes = pose_frames(lua, args, 2, member)?;
            if bones.len() != cframes.len() {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:SetFacsPose expects boneIds and cframes of the same length"
                        .to_owned(),
                ));
            }
            for bone in &bones {
                mesh.require(*bone, IdKind::Bone, member)?;
                if !mesh.bones[bone].virtual_bone {
                    return Err(mlua::Error::RuntimeError(
                        "EditableMesh:SetFacsPose requires virtual bones".to_owned(),
                    ));
                }
            }
            let pose: Vec<(i64, CFrame)> = bones.into_iter().zip(cframes).collect();
            mesh.facs_poses.insert(action, pose);
            Ok(MultiValue::new())
        }
        "SetFacsBonePose" => {
            let action = facs_argument(host, args, 0, member)?;
            let bone = integer_argument(args, 1, member)?;
            let cframe = cframe_argument(args, 2, member)?;
            mesh.require(bone, IdKind::Bone, member)?;
            if !mesh.bones[&bone].virtual_bone {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:SetFacsBonePose requires a virtual bone".to_owned(),
                ));
            }
            let pose = mesh.facs_poses.entry(action).or_default();
            match pose.iter_mut().find(|(id, _)| *id == bone) {
                Some(entry) => entry.1 = cframe,
                None => pose.push((bone, cframe)),
            }
            Ok(MultiValue::new())
        }
        "GetFacsCorrectivePoses" => {
            let table = lua.create_table()?;
            for (index, actions) in mesh.facs_corrective.keys().enumerate() {
                let inner = lua.create_table()?;
                for (position, action) in actions.iter().enumerate() {
                    inner.raw_set(
                        position + 1,
                        crate::anim_api::enum_item_for_value(lua, host, "FacsActionUnit", *action)?,
                    )?;
                }
                table.raw_set(index + 1, Value::Table(inner))?;
            }
            one(lua, Value::Table(table))
        }
        "GetFacsCorrectivePose" => {
            let actions = corrective_actions(host, args, 0, member, false)?;
            pose_values(lua, mesh.facs_corrective.get(&actions))
        }
        "SetFacsCorrectivePose" => {
            let actions = corrective_actions(host, args, 0, member, true)?;
            let bones = id_array(args, 1, member)?;
            let cframes = pose_frames(lua, args, 2, member)?;
            if bones.len() != cframes.len() {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:SetFacsCorrectivePose expects boneIds and cframes of the same length"
                        .to_owned(),
                ));
            }
            for bone in &bones {
                mesh.require(*bone, IdKind::Bone, member)?;
                if !mesh.bones[bone].virtual_bone {
                    return Err(mlua::Error::RuntimeError(
                        "EditableMesh:SetFacsCorrectivePose requires virtual bones".to_owned(),
                    ));
                }
            }
            let pose: Vec<(i64, CFrame)> = bones.into_iter().zip(cframes).collect();
            mesh.facs_corrective.insert(actions, pose);
            Ok(MultiValue::new())
        }

        _ => Err(mlua::Error::RuntimeError(format!(
            "EditableMesh:{member} is not implemented"
        ))),
    }
}

/// The distinct attribute IDs used at every corner of `vertex`.
fn corner_attribute(mesh: &MeshState, vertex: i64, attribute: impl Fn(&Corner) -> i64) -> Vec<i64> {
    let mut result = Vec::new();
    for corners in mesh.faces.values() {
        for corner in corners {
            if corner.vertex == vertex {
                let id = attribute(corner);
                if !result.contains(&id) {
                    result.push(id);
                }
            }
        }
    }
    result
}

/// The faces with at least one corner satisfying `predicate`.
fn faces_with_attribute(mesh: &MeshState, predicate: impl Fn(&Corner) -> bool) -> Vec<i64> {
    mesh.faces
        .iter()
        .filter(|(_, corners)| corners.iter().any(&predicate))
        .map(|(id, _)| *id)
        .collect()
}

/// The vertices with at least one corner satisfying `predicate`.
fn vertices_with_attribute(mesh: &MeshState, predicate: impl Fn(&Corner) -> bool) -> Vec<i64> {
    let mut result = Vec::new();
    for corners in mesh.faces.values() {
        for corner in corners {
            if predicate(corner) && !result.contains(&corner.vertex) {
                result.push(corner.vertex);
            }
        }
    }
    result
}

/// The attribute kind a `Enum.MeshAttribute` value names.
fn mesh_attribute_kind(value: u32, member: &str) -> mlua::Result<IdKind> {
    match value {
        0 => Ok(IdKind::Vertex),
        1 => Ok(IdKind::Normal),
        2 => Ok(IdKind::Color),
        3 => Ok(IdKind::UV),
        4 => Ok(IdKind::Face),
        _ => Err(mlua::Error::RuntimeError(format!(
            "EditableMesh:{member} does not support MeshAttribute value {value}"
        ))),
    }
}

/// Requires one of `allowed` for a batch member.
fn require_attribute(kind: IdKind, allowed: &[IdKind], member: &str) -> mlua::Result<IdKind> {
    if allowed.contains(&kind) {
        Ok(kind)
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "EditableMesh:{member} does not support MeshAttribute.{}",
            match kind {
                IdKind::Vertex => "Vertex",
                IdKind::Normal => "Normal",
                IdKind::Color => "Color",
                IdKind::UV => "UV",
                IdKind::Face => "Face",
                IdKind::Bone => "Bone",
            }
        )))
    }
}

/// Implements `BatchAdd`.
fn batch_add(
    lua: &Lua,
    mesh: &mut MeshState,
    attribute: u32,
    args: &[Value],
    member: &str,
) -> mlua::Result<MultiValue> {
    let data = table_argument(args, 1, member)?.clone();
    let values = array_values(&data, member, 1)?;
    mesh.ensure_topology(member)?;
    match mesh_attribute_kind(attribute, member)? {
        IdKind::Vertex => {
            if mesh.vertices.len() + values.len() > MAX_VERTICES {
                return Err(mlua::Error::RuntimeError(format!(
                    "EditableMesh:{member} cannot add more than {MAX_VERTICES} vertices"
                )));
            }
            let mut ids = Vec::with_capacity(values.len());
            for value in &values {
                let position = crate::datatypes::userdata::<Vector3>(value, "Vector3")
                    .map_err(|_| invalid_argument(member, 1, "Vector3"))?;
                let id = mesh.allocate(IdKind::Vertex);
                mesh.vertices.insert(id, position);
                ids.push(id);
            }
            one(lua, id_table(lua, ids)?)
        }
        IdKind::Normal => {
            let mut ids = Vec::with_capacity(values.len());
            for value in &values {
                let normal = match value {
                    Value::Nil => None,
                    other => Some(
                        crate::datatypes::userdata::<Vector3>(other, "Vector3")
                            .map_err(|_| invalid_argument(member, 1, "Vector3"))?,
                    ),
                };
                ids.push(mesh.add_normal(normal));
            }
            one(lua, id_table(lua, ids)?)
        }
        IdKind::UV => {
            let mut ids = Vec::with_capacity(values.len());
            for value in &values {
                let uv = crate::datatypes::userdata::<Vector2>(value, "Vector2")
                    .map_err(|_| invalid_argument(member, 1, "Vector2"))?;
                ids.push(mesh.add_uv(uv));
            }
            one(lua, id_table(lua, ids)?)
        }
        IdKind::Color => {
            let alphas = match optional(args, 2) {
                None => None,
                Some(Value::Table(table)) => Some(array_values(table, member, 2)?),
                Some(_) => return Err(invalid_argument(member, 2, "table")),
            };
            if let Some(alphas) = &alphas
                && alphas.len() != values.len()
            {
                return Err(mlua::Error::RuntimeError(
                    "EditableMesh:BatchAdd expects the alpha array to match the color array"
                        .to_owned(),
                ));
            }
            let mut ids = Vec::with_capacity(values.len());
            for (index, value) in values.iter().enumerate() {
                let color = crate::datatypes::userdata::<Color3>(value, "Color3")
                    .map_err(|_| invalid_argument(member, 1, "Color3"))?;
                let alpha = match &alphas {
                    Some(alphas) => crate::datatypes::number(&alphas[index])
                        .map_err(|_| invalid_argument(member, 2, "number"))?,
                    None => 1.0,
                };
                ids.push(mesh.add_color(color, alpha.clamp(0.0, 1.0)));
            }
            one(lua, id_table(lua, ids)?)
        }
        IdKind::Face => {
            let mut ids = Vec::with_capacity(values.len());
            for group in &values {
                let Value::Table(table) = group else {
                    return Err(mlua::Error::RuntimeError(
                        "EditableMesh:BatchAdd expects a 2D array of vertex IDs for MeshAttribute.Face"
                            .to_owned(),
                    ));
                };
                let vertices: Vec<i64> = array_values(table, member, 1)?
                    .iter()
                    .map(|value| array_id(value, member))
                    .collect::<mlua::Result<_>>()?;
                ids.push(mesh.add_face(&vertices, member)?);
            }
            one(lua, id_table(lua, ids)?)
        }
        _ => Err(invalid_argument(member, 0, "MeshAttribute")),
    }
}

/// Implements `BatchGetValues`.
fn batch_get_values(
    lua: &Lua,
    mesh: &MeshState,
    ids: &[i64],
    member: &str,
) -> mlua::Result<MultiValue> {
    if ids.is_empty() {
        let values = lua.create_table()?;
        return Ok(MultiValue::from_vec(vec![Value::Table(values), Value::Nil]));
    }
    let kind = id_kind(ids[0]).ok_or_else(|| invalid_argument(member, 0, "element ID"))?;
    if !matches!(
        kind,
        IdKind::Vertex | IdKind::Normal | IdKind::UV | IdKind::Color
    ) {
        return Err(invalid_argument(member, 0, "attribute ID"));
    }
    for id in ids {
        if id_kind(*id) != Some(kind) {
            return Err(mlua::Error::RuntimeError(
                "EditableMesh:BatchGetValues cannot mix ID types".to_owned(),
            ));
        }
    }
    let values = lua.create_table()?;
    let alphas = lua.create_table()?;
    for (index, id) in ids.iter().enumerate() {
        match kind {
            IdKind::Vertex => {
                mesh.require(*id, IdKind::Vertex, member)?;
                values.raw_set(
                    index + 1,
                    crate::datatypes::create_userdata(lua, mesh.vertices[id])?,
                )?;
            }
            IdKind::Normal => {
                mesh.require(*id, IdKind::Normal, member)?;
                let value = mesh.normal_value(*id).unwrap_or(Vector3::ZERO);
                values.raw_set(index + 1, crate::datatypes::create_userdata(lua, value)?)?;
            }
            IdKind::UV => {
                mesh.require(*id, IdKind::UV, member)?;
                values.raw_set(
                    index + 1,
                    crate::datatypes::create_userdata(lua, mesh.uvs[id])?,
                )?;
            }
            IdKind::Color => {
                mesh.require(*id, IdKind::Color, member)?;
                let (color, alpha) = mesh.colors[id];
                values.raw_set(index + 1, crate::datatypes::create_userdata(lua, color)?)?;
                alphas.raw_set(index + 1, alpha)?;
            }
            _ => {}
        }
    }
    let second = if kind == IdKind::Color {
        Value::Table(alphas)
    } else {
        Value::Nil
    };
    Ok(MultiValue::from_vec(vec![Value::Table(values), second]))
}

/// Implements `BatchSetValues`.
fn batch_set_values(
    mesh: &mut MeshState,
    ids: &[i64],
    args: &[Value],
    member: &str,
) -> mlua::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let kind = id_kind(ids[0]).ok_or_else(|| invalid_argument(member, 0, "element ID"))?;
    if !matches!(
        kind,
        IdKind::Vertex | IdKind::Normal | IdKind::UV | IdKind::Color
    ) {
        return Err(invalid_argument(member, 0, "attribute ID"));
    }
    for id in ids {
        if id_kind(*id) != Some(kind) {
            return Err(mlua::Error::RuntimeError(
                "EditableMesh:BatchSetValues cannot mix ID types".to_owned(),
            ));
        }
        mesh.require(*id, kind, member)?;
    }
    // `BatchSetValues(normalIds, nil)` resets each normal to automatic.
    if optional(args, 1).is_none() {
        if kind != IdKind::Normal {
            return Err(mlua::Error::RuntimeError(
                "EditableMesh:BatchSetValues accepts nil values only for normal IDs".to_owned(),
            ));
        }
        for id in ids {
            mesh.normals.insert(*id, None);
        }
        return Ok(());
    }
    let table = table_argument(args, 1, member)?.clone();
    let values = array_values(&table, member, 1)?;
    if values.len() != ids.len() {
        return Err(mlua::Error::RuntimeError(
            "EditableMesh:BatchSetValues expects ids and values of the same length".to_owned(),
        ));
    }
    match kind {
        IdKind::Vertex => {
            for (id, value) in ids.iter().zip(&values) {
                let position = crate::datatypes::userdata::<Vector3>(value, "Vector3")
                    .map_err(|_| invalid_argument(member, 1, "Vector3"))?;
                mesh.vertices.insert(*id, position);
            }
        }
        IdKind::Normal => {
            for (id, value) in ids.iter().zip(&values) {
                let normal = crate::datatypes::userdata::<Vector3>(value, "Vector3")
                    .map_err(|_| invalid_argument(member, 1, "Vector3"))?;
                mesh.normals.insert(*id, Some(normal));
            }
        }
        IdKind::UV => {
            for (id, value) in ids.iter().zip(&values) {
                let uv = crate::datatypes::userdata::<Vector2>(value, "Vector2")
                    .map_err(|_| invalid_argument(member, 1, "Vector2"))?;
                mesh.uvs.insert(*id, uv);
            }
        }
        IdKind::Color => {
            // A color array sets RGB; a number array sets alpha. Mixing them
            // is an error.
            let first = &values[0];
            let colors = matches!(first, Value::UserData(userdata) if userdata.is::<crate::datatypes::LuaType<Color3>>());
            for (id, value) in ids.iter().zip(&values) {
                let Some(entry) = mesh.colors.get_mut(id) else {
                    continue;
                };
                if colors {
                    let color = crate::datatypes::userdata::<Color3>(value, "Color3")
                        .map_err(|_| invalid_argument(member, 1, "Color3"))?;
                    entry.0 = color;
                } else {
                    let alpha = crate::datatypes::number(value)
                        .map_err(|_| invalid_argument(member, 1, "number"))?;
                    entry.1 = alpha.clamp(0.0, 1.0);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Reads an array of CFrames.
fn pose_frames(
    _lua: &Lua,
    args: &[Value],
    index: usize,
    member: &str,
) -> mlua::Result<Vec<CFrame>> {
    let table = table_argument(args, index, member)?;
    let mut frames = Vec::new();
    for value in array_values(table, member, index)? {
        frames.push(
            crate::datatypes::userdata::<CFrame>(&value, "CFrame")
                .map_err(|_| invalid_argument(member, index, "CFrame"))?,
        );
    }
    Ok(frames)
}

/// Reads the 2-or-3 action units of a corrective pose.
fn corrective_actions(
    host: &Rc<RefCell<HostState>>,
    args: &[Value],
    index: usize,
    member: &str,
    writable: bool,
) -> mlua::Result<Vec<u32>> {
    let table = table_argument(args, index, member)?.clone();
    let values = array_values(&table, member, index)?;
    if values.len() != 2 && values.len() != 3 {
        return Err(mlua::Error::RuntimeError(format!(
            "EditableMesh:{member} expects 2 or 3 action units"
        )));
    }
    let mut actions = Vec::with_capacity(values.len());
    for value in &values {
        let action = enum_value_of(value, "FacsActionUnit")
            .ok_or_else(|| invalid_argument(member, index, "FacsActionUnit"))?;
        if facs_name(host, action).is_none() {
            return Err(invalid_argument(member, index, "FacsActionUnit"));
        }
        actions.push(action);
    }
    actions.sort_unstable();
    if actions.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(mlua::Error::RuntimeError(format!(
            "EditableMesh:{member} received the same action unit twice"
        )));
    }
    let mut has_left = false;
    let mut has_right = false;
    for action in &actions {
        if let Some(name) = facs_name(host, *action) {
            has_left |= name.starts_with("Left");
            has_right |= name.starts_with("Right");
        }
    }
    // A corrective pose that mixes left and right action units cannot be
    // expressed; a lookup of such a combination simply finds no pose.
    if writable && has_left && has_right {
        return Err(mlua::Error::RuntimeError(format!(
            "EditableMesh:{member} cannot combine left and right action units"
        )));
    }
    Ok(actions)
}
/// The closest point on a triangle and its barycentric coordinates.
///
/// The Voronoi-region test follows Ericson's real-time collision detection
/// formulation; the returned weights sum to one.
fn closest_point_on_triangle(
    point: Vector3,
    a: Vector3,
    b: Vector3,
    c: Vector3,
) -> (Vector3, [f32; 3]) {
    let ab = b - a;
    let ac = c - a;
    let ap = point - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = point - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (a + ab * v, [1.0 - v, v, 0.0]);
    }
    let cp = point - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (a + ac * w, [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b) * w, [0.0, 1.0 - w, w]);
    }
    let denominator = 1.0 / (va + vb + vc);
    let v = vb * denominator;
    let w = vc * denominator;
    (
        a + ab * v + ac * w,
        [(1.0 - v - w).max(0.0), v.max(0.0), w.max(0.0)],
    )
}

/// One closest-point result: distance, face, point, barycentric weights and
/// vertex IDs.
type SurfaceHit = (f32, i64, Vector3, [f32; 3], [i64; 3]);

/// Finds the closest point on the mesh's surface.
fn closest_on_surface(
    lua: &Lua,
    mesh: &MeshState,
    point: Vector3,
    member: &str,
) -> mlua::Result<MultiValue> {
    let mut best: Option<SurfaceHit> = None;
    for (face, corners) in &mesh.faces {
        for triangle in MeshState::sub_triangles(corners) {
            let Some(a) = mesh.vertices.get(&triangle[0].vertex).copied() else {
                continue;
            };
            let Some(b) = mesh.vertices.get(&triangle[1].vertex).copied() else {
                continue;
            };
            let Some(c) = mesh.vertices.get(&triangle[2].vertex).copied() else {
                continue;
            };
            let (closest, weights) = closest_point_on_triangle(point, a, b, c);
            let distance = (closest - point).magnitude();
            if best.is_none_or(|(current, ..)| distance < current) {
                let ids = [triangle[0].vertex, triangle[1].vertex, triangle[2].vertex];
                best = Some((distance, *face, closest, weights, ids));
            }
        }
    }
    let Some((_, face, closest, weights, ids)) = best else {
        return Err(mlua::Error::RuntimeError(format!(
            "EditableMesh:{member} has no faces to search"
        )));
    };
    Ok(MultiValue::from_vec(vec![
        Value::Integer(face),
        Value::UserData(crate::datatypes::create_userdata(lua, closest)?),
        Value::UserData(crate::datatypes::create_userdata(
            lua,
            Vector3::new(weights[0], weights[1], weights[2]),
        )?),
        id_table(lua, ids)?,
    ]))
}

/// Casts a ray against the mesh's triangles (`Möller–Trumbore`).
fn raycast_local(
    lua: &Lua,
    mesh: &MeshState,
    origin: Vector3,
    direction: Vector3,
) -> mlua::Result<MultiValue> {
    let mut best: Option<(f32, i64, [f32; 3], [i64; 3])> = None;
    for (face, corners) in &mesh.faces {
        for triangle in MeshState::sub_triangles(corners) {
            let Some(a) = mesh.vertices.get(&triangle[0].vertex).copied() else {
                continue;
            };
            let Some(b) = mesh.vertices.get(&triangle[1].vertex).copied() else {
                continue;
            };
            let Some(c) = mesh.vertices.get(&triangle[2].vertex).copied() else {
                continue;
            };
            let edge1 = b - a;
            let edge2 = c - a;
            let h = direction.cross(edge2);
            let determinant = edge1.dot(h);
            if determinant.abs() < 1e-9 {
                continue;
            }
            let inverse = 1.0 / determinant;
            let s = origin - a;
            let u = inverse * s.dot(h);
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let q = s.cross(edge1);
            let v = inverse * direction.dot(q);
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let t = inverse * edge2.dot(q);
            if t < 0.0 {
                continue;
            }
            if best.is_none_or(|(current, ..)| t < current) {
                let ids = [triangle[0].vertex, triangle[1].vertex, triangle[2].vertex];
                best = Some((t, *face, [1.0 - u - v, u, v], ids));
            }
        }
    }
    let Some((distance, face, weights, ids)) = best else {
        return Ok(MultiValue::from_vec(vec![Value::Nil]));
    };
    let point = origin + direction * distance;
    Ok(MultiValue::from_vec(vec![
        Value::Integer(face),
        Value::UserData(crate::datatypes::create_userdata(lua, point)?),
        Value::UserData(crate::datatypes::create_userdata(
            lua,
            Vector3::new(weights[0], weights[1], weights[2]),
        )?),
        id_table(lua, ids)?,
    ]))
}
