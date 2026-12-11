//! glTF 2.0/GLB, Wavefront OBJ and Roblox FileMesh decoding and unit-box
//! normalisation.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use rbx_math::{Vector2, Vector3};

use crate::error::{LoadError, decode, missing, too_large, unsupported};
use crate::percent;

/// The largest accepted vertex count.
pub const MAX_MESH_VERTICES: usize = 4_000_000;
/// The largest accepted triangle count.
pub const MAX_MESH_TRIANGLES: usize = 4_000_000;

/// The axes below this extent collapse to coordinate zero.
const DEGENERATE_EXTENT: f32 = 1e-6;

/// The source bounds of a decoded mesh, after the axis conversion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshBounds {
    /// Minimum corner.
    pub min: Vector3,
    /// Maximum corner.
    pub max: Vector3,
}

/// A level-of-detail range over the shared triangle index buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshLod {
    /// Index of the first triangle in this level.
    pub first_triangle: u32,
    /// Number of triangles in this level.
    pub triangle_count: u32,
}

/// A triangle mesh normalised to the `[-0.5, 0.5]^3` unit box.
///
/// `positions` are unit coordinates; `bounds`, `center` and `extent` describe
/// the source geometry before normalisation, which `SpecialMesh` scaling
/// needs. glTF/OBJ source space is rotated into engine space; a FileMesh is
/// already in engine space and is not rotated.
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    positions: Vec<Vector3>,
    normals: Vec<Vector3>,
    uvs: Vec<Vector2>,
    indices: Vec<u32>,
    lods: Vec<MeshLod>,
    bounds: MeshBounds,
    center: Vector3,
    extent: Vector3,
}

impl Mesh {
    /// Unit-box vertex positions in `[-0.5, 0.5]^3`.
    pub fn positions(&self) -> &[Vector3] {
        &self.positions
    }

    /// Unit-length vertex normals in engine space. Degenerate triangles keep
    /// a zero normal.
    pub fn normals(&self) -> &[Vector3] {
        &self.normals
    }

    /// Texture coordinates with a top-left origin.
    pub fn uvs(&self) -> &[Vector2] {
        &self.uvs
    }

    /// Triangle indices, three per counter-clockwise outside face.
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// Source bounds before normalisation.
    pub fn bounds(&self) -> MeshBounds {
        self.bounds
    }

    /// Source centre.
    pub fn center(&self) -> Vector3 {
        self.center
    }

    /// Source extent after the rotation.
    pub fn extent(&self) -> Vector3 {
        self.extent
    }

    /// The number of vertices.
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// The number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// The level-of-detail face ranges over [`Mesh::indices`].
    ///
    /// The list is never empty. glTF, OBJ and single-LOD FileMesh meshes have
    /// one range covering every triangle; a FileMesh version 3.00 or later may
    /// carry several.
    pub fn lods(&self) -> &[MeshLod] {
        &self.lods
    }

    /// The unit position of vertex `index`.
    pub fn unit_position(&self, index: usize) -> Option<Vector3> {
        self.positions.get(index).copied()
    }

    /// The rotated normal of vertex `index`.
    pub fn normal(&self, index: usize) -> Option<Vector3> {
        self.normals.get(index).copied()
    }

    /// The texture coordinates of vertex `index`.
    pub fn uv(&self, index: usize) -> Option<Vector2> {
        self.uvs.get(index).copied()
    }

    /// The part-local position for a `MeshPart` of `size`.
    ///
    /// Each size component is clamped to at least `0.001`.
    pub fn part_local_position(&self, index: usize, size: Vector3) -> Option<Vector3> {
        let unit = self.unit_position(index)?;
        let size = clamp_scale(size);
        Some(Vector3::new(
            unit.x * size.x,
            unit.y * size.y,
            unit.z * size.z,
        ))
    }

    /// The part-local normal for a `MeshPart` of `size`, transformed by the
    /// inverse-transpose of `diag(size / extent)` and normalised.
    ///
    /// When an extent axis is degenerate the unit-normalisation transform is
    /// singular on that axis, so the normal is recomputed from the triangles
    /// in part-local space instead, as spec section 7.2 requires.
    pub fn part_local_normal(&self, index: usize, size: Vector3) -> Option<Vector3> {
        let normal = self.normal(index)?;
        let size = clamp_scale(size);
        if !self.has_degenerate_extent() {
            let scaled = Vector3::new(
                normal.x * self.extent.x / size.x,
                normal.y * self.extent.y / size.y,
                normal.z * self.extent.z / size.z,
            );
            return Some(normalise_or_zero(scaled));
        }
        Some(self.recomputed_part_normal(index, size))
    }

    /// Every part-local normal for a `MeshPart` of `size`.
    ///
    /// This is the batch form of [`Mesh::part_local_normal`]; it computes the
    /// degenerate-axis fallback once for the whole mesh.
    pub fn part_local_normals(&self, size: Vector3) -> Vec<Vector3> {
        let size = clamp_scale(size);
        if !self.has_degenerate_extent() {
            return self
                .normals
                .iter()
                .map(|normal| {
                    normalise_or_zero(Vector3::new(
                        normal.x * self.extent.x / size.x,
                        normal.y * self.extent.y / size.y,
                        normal.z * self.extent.z / size.z,
                    ))
                })
                .collect();
        }
        let mut accumulated = vec![Vector3::ZERO; self.positions.len()];
        for triangle in self.indices.as_chunks::<3>().0 {
            let a = self.part_position(triangle[0] as usize, size);
            let b = self.part_position(triangle[1] as usize, size);
            let c = self.part_position(triangle[2] as usize, size);
            let face = Vector3::new(
                (b.y - a.y) * (c.z - a.z) - (b.z - a.z) * (c.y - a.y),
                (b.z - a.z) * (c.x - a.x) - (b.x - a.x) * (c.z - a.z),
                (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x),
            );
            for index in triangle {
                accumulated[*index as usize] = Vector3::new(
                    accumulated[*index as usize].x + face.x,
                    accumulated[*index as usize].y + face.y,
                    accumulated[*index as usize].z + face.z,
                );
            }
        }
        accumulated.into_iter().map(normalise_or_zero).collect()
    }

    fn has_degenerate_extent(&self) -> bool {
        self.extent.x <= DEGENERATE_EXTENT
            || self.extent.y <= DEGENERATE_EXTENT
            || self.extent.z <= DEGENERATE_EXTENT
    }

    fn part_position(&self, index: usize, size: Vector3) -> Vector3 {
        let unit = self.positions[index];
        Vector3::new(unit.x * size.x, unit.y * size.y, unit.z * size.z)
    }

    fn recomputed_part_normal(&self, index: usize, size: Vector3) -> Vector3 {
        let mut accumulated = Vector3::ZERO;
        for triangle in self.indices.as_chunks::<3>().0 {
            if !triangle.contains(&(index as u32)) {
                continue;
            }
            let a = self.part_position(triangle[0] as usize, size);
            let b = self.part_position(triangle[1] as usize, size);
            let c = self.part_position(triangle[2] as usize, size);
            accumulated = Vector3::new(
                accumulated.x + (b.y - a.y) * (c.z - a.z) - (b.z - a.z) * (c.y - a.y),
                accumulated.y + (b.z - a.z) * (c.x - a.x) - (b.x - a.x) * (c.z - a.z),
                accumulated.z + (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x),
            );
        }
        normalise_or_zero(accumulated)
    }

    /// The part-local position for a `FileMesh` `SpecialMesh` of `scale`.
    ///
    /// Each scale component is clamped to at least `0.001`.
    pub fn special_local_position(&self, index: usize, scale: Vector3) -> Option<Vector3> {
        let unit = self.unit_position(index)?;
        let scale = clamp_scale(scale);
        Some(Vector3::new(
            unit.x * self.extent.x * scale.x,
            unit.y * self.extent.y * scale.y,
            unit.z * self.extent.z * scale.z,
        ))
    }

    /// The part-local normal for a `FileMesh` `SpecialMesh` of `scale`.
    pub fn special_local_normal(&self, index: usize, scale: Vector3) -> Option<Vector3> {
        let normal = self.normal(index)?;
        let scale = clamp_scale(scale);
        let scaled = Vector3::new(normal.x / scale.x, normal.y / scale.y, normal.z / scale.z);
        Some(normalise_or_zero(scaled))
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.positions.len() * std::mem::size_of::<Vector3>()
            + self.normals.len() * std::mem::size_of::<Vector3>()
            + self.uvs.len() * std::mem::size_of::<Vector2>()
            + self.indices.len() * std::mem::size_of::<u32>()
    }
}

fn clamp_scale(value: Vector3) -> Vector3 {
    Vector3::new(value.x.max(0.001), value.y.max(0.001), value.z.max(0.001))
}

/// Decodes a self-contained mesh payload.
///
/// The bytes are sniffed as a glTF/GLB container, a Roblox FileMesh container,
/// or Wavefront OBJ text, and the result is normalised to the unit box. A body
/// that begins with `version ` is always treated as a FileMesh, even when its
/// version line is malformed.
pub fn decode_mesh_bytes(bytes: &[u8]) -> Result<Mesh, LoadError> {
    if bytes.len() as u64 > crate::hash::MAX_ASSET_BYTES {
        return Err(too_large("asset is larger than 512 MiB"));
    }
    decode_mesh(bytes, None, None)
}

pub(crate) fn decode_mesh(
    bytes: &[u8],
    file_path: Option<&Path>,
    content_dir: Option<&Path>,
) -> Result<Mesh, LoadError> {
    if crate::mesh_roblox::starts_with_version_line(bytes) {
        return crate::mesh_roblox::decode_file_mesh(bytes);
    }
    if bytes.starts_with(b"glTF") || starts_with_json_object(bytes) {
        return decode_gltf(bytes, file_path, content_dir);
    }
    decode_obj(bytes)
}

fn starts_with_json_object(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    text.trim_start().starts_with('{')
}

#[derive(Default)]
pub(crate) struct RawMesh {
    positions: Vec<Vector3>,
    normals: Vec<Vector3>,
    uvs: Vec<Vector2>,
    indices: Vec<u32>,
}

impl RawMesh {
    pub(crate) fn with_capacity(vertices: usize, triangles: usize) -> Self {
        Self {
            positions: Vec::with_capacity(vertices),
            normals: Vec::with_capacity(vertices),
            uvs: Vec::with_capacity(vertices),
            indices: Vec::with_capacity(triangles.saturating_mul(3)),
        }
    }

    pub(crate) fn push_vertex(
        &mut self,
        position: Vector3,
        normal: Vector3,
        uv: Vector2,
    ) -> Result<u32, LoadError> {
        if self.positions.len() >= MAX_MESH_VERTICES {
            return Err(too_large("mesh has more than 4,000,000 vertices"));
        }
        let index = self.positions.len() as u32;
        self.positions.push(position);
        self.normals.push(normal);
        self.uvs.push(uv);
        Ok(index)
    }

    pub(crate) fn push_triangle(&mut self, a: u32, b: u32, c: u32) -> Result<(), LoadError> {
        if (self.indices.len() + 3) / 3 > MAX_MESH_TRIANGLES {
            return Err(too_large("mesh has more than 4,000,000 triangles"));
        }
        self.indices.extend_from_slice(&[a, b, c]);
        Ok(())
    }
}

fn finish(raw: RawMesh) -> Result<Mesh, LoadError> {
    // glTF/OBJ source space is converted to engine space with a 180 degree Y
    // rotation, and their bounds cover the referenced vertices only.
    finish_mesh(raw, true, false, None)
}

/// Finishes a FileMesh decode.
///
/// A FileMesh is already in engine space, so no axis conversion is applied.
/// Its source bounds cover every decoded vertex, including unreferenced ones,
/// and the container's LOD ranges are retained over the shared index buffer.
pub(crate) fn finish_file_mesh(raw: RawMesh, lods: Vec<MeshLod>) -> Result<Mesh, LoadError> {
    finish_mesh(raw, false, true, Some(lods))
}

fn finish_mesh(
    raw: RawMesh,
    rotate_axes: bool,
    bounds_over_all_vertices: bool,
    lods: Option<Vec<MeshLod>>,
) -> Result<Mesh, LoadError> {
    if !raw.indices.len().is_multiple_of(3) {
        return Err(decode("index count is not a multiple of three"));
    }
    if raw.indices.is_empty() {
        return Err(decode("mesh has no triangles"));
    }
    if raw.positions.len() != raw.normals.len() || raw.positions.len() != raw.uvs.len() {
        return Err(decode("vertex attribute counts differ"));
    }
    let mut positions = raw.positions;
    let mut normals = raw.normals;
    let uvs = raw.uvs;
    let indices = raw.indices;
    for &index in &indices {
        if positions.get(index as usize).is_none() {
            return Err(decode("index is outside the vertex array"));
        }
    }
    if rotate_axes {
        for position in &mut positions {
            *position = Vector3::new(-position.x, position.y, -position.z);
        }
        for normal in &mut normals {
            *normal = Vector3::new(-normal.x, normal.y, -normal.z);
        }
    }
    for position in &positions {
        if !finite(*position) {
            return Err(decode("vertex position is not finite"));
        }
    }
    let mut bounds_min = Vector3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut bounds_max = Vector3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut accumulate = |position: Vector3| {
        bounds_min = Vector3::new(
            bounds_min.x.min(position.x),
            bounds_min.y.min(position.y),
            bounds_min.z.min(position.z),
        );
        bounds_max = Vector3::new(
            bounds_max.x.max(position.x),
            bounds_max.y.max(position.y),
            bounds_max.z.max(position.z),
        );
    };
    if bounds_over_all_vertices {
        for &position in &positions {
            accumulate(position);
        }
    } else {
        for &index in &indices {
            accumulate(positions[index as usize]);
        }
    }
    for normal in &mut normals {
        if !finite(*normal) {
            *normal = Vector3::ZERO;
        }
    }
    let (triangles, _) = indices.as_chunks::<3>();
    for triangle in triangles {
        let a = positions[triangle[0] as usize];
        let b = positions[triangle[1] as usize];
        let c = positions[triangle[2] as usize];
        let face = normalise_or_zero(Vector3::new(
            (b.y - a.y) * (c.z - a.z) - (b.z - a.z) * (c.y - a.y),
            (b.z - a.z) * (c.x - a.x) - (b.x - a.x) * (c.z - a.z),
            (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x),
        ));
        for &index in triangle {
            let normal = &mut normals[index as usize];
            if *normal == Vector3::ZERO {
                *normal = face;
            }
        }
    }
    for normal in &mut normals {
        *normal = normalise_or_zero(*normal);
    }
    let triangle_count = indices.len() / 3;
    let lods = match lods {
        Some(lods) => {
            let mut next = 0usize;
            for lod in &lods {
                if lod.first_triangle as usize != next {
                    return Err(decode("LOD ranges are not contiguous"));
                }
                next = next
                    .checked_add(lod.triangle_count as usize)
                    .ok_or_else(|| decode("LOD range overflows"))?;
                if next > triangle_count {
                    return Err(decode("LOD range exceeds the triangle count"));
                }
            }
            if next != triangle_count {
                return Err(decode("LOD ranges do not cover every triangle"));
            }
            lods
        }
        None => vec![MeshLod {
            first_triangle: 0,
            triangle_count: triangle_count as u32,
        }],
    };
    let center = Vector3::new(
        (bounds_min.x + bounds_max.x) * 0.5,
        (bounds_min.y + bounds_max.y) * 0.5,
        (bounds_min.z + bounds_max.z) * 0.5,
    );
    let extent = Vector3::new(
        bounds_max.x - bounds_min.x,
        bounds_max.y - bounds_min.y,
        bounds_max.z - bounds_min.z,
    );
    let positions = positions
        .into_iter()
        .map(|position| unit_position(position, center, extent))
        .collect();
    Ok(Mesh {
        positions,
        normals,
        uvs,
        indices,
        lods,
        bounds: MeshBounds {
            min: bounds_min,
            max: bounds_max,
        },
        center,
        extent,
    })
}

fn unit_position(position: Vector3, center: Vector3, extent: Vector3) -> Vector3 {
    let axis = |value: f32, centre: f32, extent: f32| {
        if extent > DEGENERATE_EXTENT {
            (value - centre) / extent
        } else {
            0.0
        }
    };
    Vector3::new(
        axis(position.x, center.x, extent.x),
        axis(position.y, center.y, extent.y),
        axis(position.z, center.z, extent.z),
    )
}

fn normalise_or_zero(value: Vector3) -> Vector3 {
    let length = value.x * value.x + value.y * value.y + value.z * value.z;
    if !length.is_finite() || length <= f32::EPSILON {
        return Vector3::ZERO;
    }
    let length = length.sqrt();
    Vector3::new(value.x / length, value.y / length, value.z / length)
}

fn finite(value: Vector3) -> bool {
    value.x.is_finite() && value.y.is_finite() && value.z.is_finite()
}

fn identity() -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn multiply(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut result = [[0.0f32; 4]; 4];
    for (column, result_column) in result.iter_mut().enumerate() {
        for (row, value) in result_column.iter_mut().enumerate() {
            *value = (0..4).map(|k| a[k][row] * b[column][k]).sum();
        }
    }
    result
}

fn transform_point(matrix: &[[f32; 4]; 4], point: Vector3) -> Vector3 {
    Vector3::new(
        matrix[0][0] * point.x + matrix[1][0] * point.y + matrix[2][0] * point.z + matrix[3][0],
        matrix[0][1] * point.x + matrix[1][1] * point.y + matrix[2][1] * point.z + matrix[3][1],
        matrix[0][2] * point.x + matrix[1][2] * point.y + matrix[2][2] * point.z + matrix[3][2],
    )
}

fn normal_matrix(matrix: &[[f32; 4]; 4]) -> Option<[[f32; 3]; 3]> {
    let a = [
        [matrix[0][0], matrix[1][0], matrix[2][0]],
        [matrix[0][1], matrix[1][1], matrix[2][1]],
        [matrix[0][2], matrix[1][2], matrix[2][2]],
    ];
    let c00 = a[1][1] * a[2][2] - a[1][2] * a[2][1];
    let c01 = -(a[1][0] * a[2][2] - a[1][2] * a[2][0]);
    let c02 = a[1][0] * a[2][1] - a[1][1] * a[2][0];
    let c10 = -(a[0][1] * a[2][2] - a[0][2] * a[2][1]);
    let c11 = a[0][0] * a[2][2] - a[0][2] * a[2][0];
    let c12 = -(a[0][0] * a[2][1] - a[0][1] * a[2][0]);
    let c20 = a[0][1] * a[1][2] - a[0][2] * a[1][1];
    let c21 = -(a[0][0] * a[1][2] - a[0][2] * a[1][0]);
    let c22 = a[0][0] * a[1][1] - a[0][1] * a[1][0];
    let determinant = a[0][0] * c00 + a[0][1] * c01 + a[0][2] * c02;
    if !determinant.is_finite() || determinant.abs() < 1e-12 {
        return None;
    }
    let inverse = 1.0 / determinant;
    Some([
        [c00 * inverse, c01 * inverse, c02 * inverse],
        [c10 * inverse, c11 * inverse, c12 * inverse],
        [c20 * inverse, c21 * inverse, c22 * inverse],
    ])
}

fn transform_normal(matrix: &[[f32; 3]; 3], normal: Vector3) -> Vector3 {
    Vector3::new(
        matrix[0][0] * normal.x + matrix[0][1] * normal.y + matrix[0][2] * normal.z,
        matrix[1][0] * normal.x + matrix[1][1] * normal.y + matrix[1][2] * normal.z,
        matrix[2][0] * normal.x + matrix[2][1] * normal.y + matrix[2][2] * normal.z,
    )
}

fn decode_gltf(
    bytes: &[u8],
    file_path: Option<&Path>,
    content_dir: Option<&Path>,
) -> Result<Mesh, LoadError> {
    let gltf = gltf::Gltf::from_slice(bytes)
        .map_err(|error| decode(format!("glTF container: {error}")))?;
    let asset = &gltf.document.as_json().asset;
    if asset.version != "2.0" {
        return Err(unsupported(format!(
            "glTF version {} is not 2.0",
            asset.version
        )));
    }
    if let Some(minimum) = &asset.min_version
        && minimum != "2.0"
    {
        return Err(unsupported(format!(
            "glTF minVersion {minimum} is newer than 2.0"
        )));
    }
    if gltf.document.extensions_required().next().is_some() {
        return Err(unsupported(
            "glTF requires an extension that could change the geometry",
        ));
    }
    let buffers = load_buffers(&gltf, file_path, content_dir)?;
    let mut raw = RawMesh::default();
    let mut visited = HashSet::new();
    let roots = scene_roots(&gltf.document);
    for root in roots {
        visit_node(&root, &identity(), &buffers, &mut raw, &mut visited)?;
    }
    finish(raw)
}

fn scene_roots(document: &gltf::Document) -> Vec<gltf::Node<'_>> {
    if let Some(scene) = document.default_scene() {
        return scene.nodes().collect();
    }
    let mut scenes = document.scenes();
    if scenes.next().is_some() {
        return document.scenes().flat_map(|scene| scene.nodes()).collect();
    }
    let mut children = HashSet::new();
    for node in document.nodes() {
        for child in node.children() {
            children.insert(child.index());
        }
    }
    document
        .nodes()
        .filter(|node| !children.contains(&node.index()))
        .collect()
}

fn visit_node<'a>(
    node: &gltf::Node<'a>,
    parent: &[[f32; 4]; 4],
    buffers: &[Vec<u8>],
    raw: &mut RawMesh,
    visited: &mut HashSet<usize>,
) -> Result<(), LoadError> {
    if !visited.insert(node.index()) {
        return Err(decode("glTF node hierarchy contains a cycle"));
    }
    let world = multiply(parent, &node.transform().matrix());
    if let Some(mesh) = node.mesh() {
        for primitive in mesh.primitives() {
            push_primitive(&primitive, &world, buffers, raw)?;
        }
    }
    for child in node.children() {
        visit_node(&child, &world, buffers, raw, visited)?;
    }
    Ok(())
}

fn push_primitive(
    primitive: &gltf::Primitive<'_>,
    transform: &[[f32; 4]; 4],
    buffers: &[Vec<u8>],
    raw: &mut RawMesh,
) -> Result<(), LoadError> {
    if primitive.mode() != gltf::mesh::Mode::Triangles {
        return Ok(());
    }
    if primitive.get(&gltf::Semantic::Positions).is_none() {
        return Err(decode("glTF primitive has no POSITION attribute"));
    }
    let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
    let positions: Vec<[f32; 3]> = reader
        .read_positions()
        .ok_or_else(|| decode("unsupported glTF POSITION component type"))?
        .collect();
    let count = positions.len();
    if count == 0 {
        return Ok(());
    }
    if raw.positions.len() + count > MAX_MESH_VERTICES {
        return Err(too_large("mesh has more than 4,000,000 vertices"));
    }
    let normals: Vec<[f32; 3]> = if primitive.get(&gltf::Semantic::Normals).is_some() {
        let values: Vec<[f32; 3]> = reader
            .read_normals()
            .ok_or_else(|| decode("unsupported glTF NORMAL component type"))?
            .collect();
        if values.len() != count {
            return Err(decode("glTF NORMAL count differs from POSITION"));
        }
        values
    } else {
        vec![[0.0; 3]; count]
    };
    let uvs: Vec<[f32; 2]> = if primitive.get(&gltf::Semantic::TexCoords(0)).is_some() {
        let values: Vec<[f32; 2]> = reader
            .read_tex_coords(0)
            .ok_or_else(|| decode("unsupported glTF TEXCOORD_0 component type"))?
            .into_f32()
            .collect();
        if values.len() != count {
            return Err(decode("glTF TEXCOORD_0 count differs from POSITION"));
        }
        values
    } else {
        vec![[0.0; 2]; count]
    };
    let normal_matrix = normal_matrix(transform);
    let base = raw.positions.len() as u32;
    for index in 0..count {
        let position = transform_point(
            transform,
            Vector3::new(
                positions[index][0],
                positions[index][1],
                positions[index][2],
            ),
        );
        if !finite(position) {
            return Err(decode("glTF vertex position is not finite"));
        }
        let raw_normal = Vector3::new(normals[index][0], normals[index][1], normals[index][2]);
        let normal = match &normal_matrix {
            Some(matrix) => {
                let transformed = transform_normal(matrix, raw_normal);
                if finite(transformed) {
                    transformed
                } else {
                    Vector3::ZERO
                }
            }
            None => Vector3::ZERO,
        };
        let uv = if uvs[index][0].is_finite() && uvs[index][1].is_finite() {
            Vector2::new(uvs[index][0], uvs[index][1])
        } else {
            Vector2::ZERO
        };
        raw.push_vertex(position, normal, uv)?;
    }
    let indices: Vec<u32> = if primitive.indices().is_some() {
        reader
            .read_indices()
            .ok_or_else(|| decode("unsupported glTF index component type"))?
            .into_u32()
            .collect()
    } else {
        (0..count as u32).collect()
    };
    if !indices.len().is_multiple_of(3) {
        return Err(decode(
            "glTF triangle index count is not a multiple of three",
        ));
    }
    if indices.iter().any(|index| *index as usize >= count) {
        return Err(decode("glTF index is outside POSITION"));
    }
    if (raw.indices.len() + indices.len()) / 3 > MAX_MESH_TRIANGLES {
        return Err(too_large("mesh has more than 4,000,000 triangles"));
    }
    raw.indices
        .extend(indices.into_iter().map(|index| index + base));
    Ok(())
}

fn load_buffers(
    gltf: &gltf::Gltf,
    file_path: Option<&Path>,
    content_dir: Option<&Path>,
) -> Result<Vec<Vec<u8>>, LoadError> {
    let mut buffers = Vec::new();
    for buffer in gltf.document.buffers() {
        let bytes = match buffer.source() {
            gltf::buffer::Source::Bin => gltf
                .blob
                .clone()
                .ok_or_else(|| decode("GLB has no BIN chunk"))?,
            gltf::buffer::Source::Uri(uri) => load_buffer_uri(uri, file_path, content_dir)?,
        };
        if bytes.len() < buffer.length() {
            return Err(decode("glTF buffer is shorter than its declared length"));
        }
        buffers.push(bytes);
    }
    Ok(buffers)
}

fn load_buffer_uri(
    uri: &str,
    file_path: Option<&Path>,
    content_dir: Option<&Path>,
) -> Result<Vec<u8>, LoadError> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let Some((metadata, data)) = rest.split_once(',') else {
            return Err(decode("glTF data URI has no comma"));
        };
        let is_base64 = metadata
            .split(';')
            .any(|part| part.eq_ignore_ascii_case("base64"));
        return if is_base64 {
            base64_decode(data)
        } else {
            percent::decode_bytes(data).map_err(|_| decode("invalid glTF data URI escape"))
        };
    }
    let decoded = percent::decode(uri).map_err(|_| decode("invalid glTF buffer URI"))?;
    let candidate = Path::new(&decoded);
    let path = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        let Some(file_path) = file_path else {
            return Err(decode("external glTF buffer has no base file"));
        };
        file_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(candidate)
    };
    let canonical = path
        .canonicalize()
        .map_err(|_| missing(format!("glTF buffer {} does not exist", path.display())))?;
    let mut allowed = Vec::new();
    if let Some(file_path) = file_path
        && let Some(parent) = file_path.parent()
        && let Ok(root) = parent.canonicalize()
    {
        allowed.push(root);
    }
    if let Some(content_dir) = content_dir
        && let Ok(root) = content_dir.canonicalize()
    {
        allowed.push(root);
    }
    if !allowed.iter().any(|root| canonical.starts_with(root)) {
        return Err(decode("glTF buffer escapes the mesh directory"));
    }
    fs::read(&canonical).map_err(|error| {
        LoadError::new(
            crate::LoadErrorKind::Io,
            format!(
                "could not read glTF buffer {}: {error}",
                canonical.display()
            ),
        )
    })
}

fn base64_decode(input: &str) -> Result<Vec<u8>, LoadError> {
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut accumulator: u32 = 0;
    let mut bits = 0;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(decode("invalid base64 in glTF data URI")),
        };
        accumulator = (accumulator << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((accumulator >> bits) as u8);
            accumulator &= (1 << bits) - 1;
        }
    }
    Ok(output)
}

fn decode_obj(bytes: &[u8]) -> Result<Mesh, LoadError> {
    let text = std::str::from_utf8(bytes).map_err(|_| decode("OBJ is not UTF-8 text"))?;
    let mut positions: Vec<Vector3> = Vec::new();
    let mut uvs: Vec<Vector2> = Vec::new();
    let mut normals: Vec<Vector3> = Vec::new();
    let mut raw = RawMesh::default();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        match parts.next().unwrap_or_default() {
            "v" => {
                let values = parse_floats(&mut parts, 3, "vertex")?;
                positions.push(Vector3::new(values[0], values[1], values[2]));
            }
            "vt" => {
                let values = parse_floats(&mut parts, 2, "texture coordinate")?;
                uvs.push(Vector2::new(values[0], values[1]));
            }
            "vn" => {
                let values = parse_floats(&mut parts, 3, "normal")?;
                normals.push(Vector3::new(values[0], values[1], values[2]));
            }
            "f" => {
                let corners: Vec<ObjCorner> = parts
                    .map(|corner| {
                        parse_obj_corner(corner, positions.len(), uvs.len(), normals.len())
                    })
                    .collect::<Result<_, _>>()?;
                if corners.len() < 3 {
                    return Err(decode("OBJ face has fewer than three corners"));
                }
                if corners.len() > MAX_MESH_VERTICES {
                    return Err(too_large("OBJ face has too many corners"));
                }
                let base = raw.positions.len() as u32;
                for corner in &corners {
                    let position = positions[corner.position];
                    if !finite(position) {
                        return Err(decode("OBJ vertex position is not finite"));
                    }
                    let normal = corner
                        .normal
                        .map(|index| normals[index])
                        .unwrap_or(Vector3::ZERO);
                    let uv = corner
                        .uv
                        .map(|index| uvs[index])
                        .map(|uv| {
                            if uv.x.is_finite() && uv.y.is_finite() {
                                Vector2::new(uv.x, 1.0 - uv.y)
                            } else {
                                Vector2::ZERO
                            }
                        })
                        .unwrap_or(Vector2::ZERO);
                    raw.push_vertex(position, normal, uv)?;
                }
                for index in 1..corners.len() - 1 {
                    raw.push_triangle(base, base + index as u32, base + index as u32 + 1)?;
                }
            }
            _ => {}
        }
    }
    finish(raw)
}

fn parse_floats<'a>(
    parts: &mut impl Iterator<Item = &'a str>,
    count: usize,
    what: &str,
) -> Result<Vec<f32>, LoadError> {
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        let Some(text) = parts.next() else {
            return Err(decode(format!("OBJ {what} record is short")));
        };
        let value: f32 = text
            .parse()
            .map_err(|_| decode(format!("OBJ {what} value {text:?} is not a number")))?;
        values.push(value);
    }
    Ok(values)
}

struct ObjCorner {
    position: usize,
    uv: Option<usize>,
    normal: Option<usize>,
}

fn parse_obj_corner(
    text: &str,
    positions: usize,
    uvs: usize,
    normals: usize,
) -> Result<ObjCorner, LoadError> {
    let mut fields = text.split('/');
    let position_text = fields
        .next()
        .ok_or_else(|| decode("OBJ face corner has no position"))?;
    let position = parse_obj_index(position_text, positions, "position")?;
    let uv = match fields.next() {
        Some("") | None => None,
        Some(value) => Some(parse_obj_index(value, uvs, "texture coordinate")?),
    };
    let normal = match fields.next() {
        Some("") | None => None,
        Some(value) => Some(parse_obj_index(value, normals, "normal")?),
    };
    Ok(ObjCorner {
        position,
        uv,
        normal,
    })
}

fn parse_obj_index(text: &str, length: usize, what: &str) -> Result<usize, LoadError> {
    let value: i64 = text
        .parse()
        .map_err(|_| decode(format!("OBJ {what} index {text:?} is not an integer")))?;
    if value == 0 {
        return Err(decode(format!("OBJ {what} index zero is invalid")));
    }
    let resolved = if value > 0 {
        value - 1
    } else {
        length as i64 + value
    };
    if resolved < 0 || resolved as usize >= length {
        return Err(decode(format!("OBJ {what} index {value} is out of range")));
    }
    Ok(resolved as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: Vector3, expected: Vector3) -> bool {
        (actual.x - expected.x).abs() < 1e-4
            && (actual.y - expected.y).abs() < 1e-4
            && (actual.z - expected.z).abs() < 1e-4
    }

    const QUAD_OBJ: &str = "v 0 0 0\nv 2 0 0\nv 0 4 0\nv 0 0 6\nf 1 2 3 4\n";

    #[test]
    fn obj_quad_bounds_and_unit_positions() {
        let mesh = decode_mesh(QUAD_OBJ.as_bytes(), None, None).unwrap();
        let bounds = mesh.bounds();
        assert!(approx(bounds.min, Vector3::new(-2.0, 0.0, -6.0)));
        assert!(approx(bounds.max, Vector3::new(0.0, 4.0, 0.0)));
        assert!(approx(mesh.center(), Vector3::new(-1.0, 2.0, -3.0)));
        assert!(approx(mesh.extent(), Vector3::new(2.0, 4.0, 6.0)));
        assert_eq!(mesh.triangle_count(), 2);
        assert_eq!(mesh.vertex_count(), 4);
        // The second fan corner is source vertex B.
        let unit = mesh.unit_position(1).unwrap();
        assert!(approx(unit, Vector3::new(-0.5, -0.5, 0.5)));
        let part = mesh
            .part_local_position(1, Vector3::new(10.0, 8.0, 4.0))
            .unwrap();
        assert!(approx(part, Vector3::new(-5.0, -4.0, 2.0)));
        let special = mesh
            .special_local_position(1, Vector3::new(2.0, 0.5, 1.0))
            .unwrap();
        assert!(approx(special, Vector3::new(-2.0, -1.0, 3.0)));
        for (index, position) in mesh.positions().iter().enumerate() {
            let part = mesh
                .part_local_position(index, Vector3::new(10.0, 8.0, 4.0))
                .unwrap();
            assert!(part.x >= -5.0 && part.x <= 5.0);
            assert!(part.y >= -4.0 && part.y <= 4.0);
            assert!(part.z >= -2.0 && part.z <= 2.0);
            let _ = position;
        }
    }

    #[test]
    fn obj_flat_normals_and_uv_conversion() {
        let obj = "v 0 0 0\nv 2 0 0\nv 0 4 0\nvt 0.25 0.75\nf 1/1 2/1 3/1\n";
        let mesh = decode_mesh(obj.as_bytes(), None, None).unwrap();
        assert_eq!(mesh.uvs()[0], Vector2::new(0.25, 0.25));
        let normal = mesh.normal(0).unwrap();
        assert!(approx(normal, Vector3::new(0.0, 0.0, -1.0)));
    }

    #[test]
    fn obj_supplied_normals_are_rotated_and_scaled() {
        let obj =
            "v 0 0 0\nv 2 0 0\nv 0 4 0\nv 0 0 6\nvn 0 0 1\nf 1//1 2//1 3//1\nf 1//1 3//1 4//1\n";
        let mesh = decode_mesh(obj.as_bytes(), None, None).unwrap();
        let normal = mesh.normal(1).unwrap();
        assert!(approx(normal, Vector3::new(0.0, 0.0, -1.0)));
        let scaled = mesh
            .part_local_normal(1, Vector3::new(10.0, 8.0, 4.0))
            .unwrap();
        assert!(approx(scaled, Vector3::new(0.0, 0.0, -1.0)));
    }

    #[test]
    fn degenerate_y_axis_flattens() {
        let obj = "v 0 2 0\nv 2 2 0\nv 0 2 2\nf 1 2 3\n";
        let mesh = decode_mesh(obj.as_bytes(), None, None).unwrap();
        assert_eq!(mesh.center().y, 2.0);
        assert_eq!(mesh.extent().y, 0.0);
        for index in 0..mesh.vertex_count() {
            assert_eq!(mesh.unit_position(index).unwrap().y, 0.0);
            let part = mesh
                .part_local_position(index, Vector3::new(2.0, 8.0, 2.0))
                .unwrap();
            assert_eq!(part.y, 0.0);
        }
    }

    #[test]
    fn flat_mesh_part_normals_are_recomputed_from_triangles() {
        let obj = "v 0 2 0\nv 2 2 0\nv 0 2 2\nf 1 2 3\n";
        let mesh = decode_mesh(obj.as_bytes(), None, None).unwrap();
        let size = Vector3::new(2.0, 8.0, 2.0);
        let batch = mesh.part_local_normals(size);
        for (index, batched) in batch.iter().enumerate() {
            let normal = mesh.part_local_normal(index, size).unwrap();
            assert!(approx(normal, Vector3::new(0.0, -1.0, 0.0)));
            assert_eq!(batched, &normal);
        }
    }

    #[test]
    fn fully_degenerate_bounds_collapse_to_zero() {
        let obj = "v -5 5 -5\nf 1 1 1\n";
        let mesh = decode_mesh(obj.as_bytes(), None, None).unwrap();
        assert!(approx(mesh.center(), Vector3::new(5.0, 5.0, 5.0)));
        assert!(approx(mesh.extent(), Vector3::ZERO));
        for position in mesh.positions() {
            assert!(approx(*position, Vector3::ZERO));
        }
    }

    #[test]
    fn negative_indices_resolve_relative_to_the_end() {
        let obj = "v 0 0 0\nv 2 0 0\nv 0 4 0\nf -3 -2 -1\n";
        let mesh = decode_mesh(obj.as_bytes(), None, None).unwrap();
        assert_eq!(mesh.triangle_count(), 1);
        assert_eq!(mesh.vertex_count(), 3);
    }

    #[test]
    fn malformed_obj_fails() {
        for text in ["v 0 0\nf 1 2 3\n", "v 0 0 0\nf 1 2 3\n", "not an obj\n"] {
            assert!(decode_mesh(text.as_bytes(), None, None).is_err(), "{text}");
        }
    }

    fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut json_chunk = json.as_bytes().to_vec();
        while !json_chunk.len().is_multiple_of(4) {
            json_chunk.push(b' ');
        }
        let mut bin_chunk = bin.to_vec();
        while !bin_chunk.len().is_multiple_of(4) {
            bin_chunk.push(0);
        }
        let total = 12 + 8 + json_chunk.len() + 8 + bin_chunk.len();
        let mut output = Vec::with_capacity(total);
        output.extend_from_slice(b"glTF");
        output.extend_from_slice(&2u32.to_le_bytes());
        output.extend_from_slice(&(total as u32).to_le_bytes());
        output.extend_from_slice(&(json_chunk.len() as u32).to_le_bytes());
        output.extend_from_slice(b"JSON");
        output.extend_from_slice(&json_chunk);
        output.extend_from_slice(&(bin_chunk.len() as u32).to_le_bytes());
        output.extend_from_slice(b"BIN\0");
        output.extend_from_slice(&bin_chunk);
        output
    }

    fn triangle_glb(positions: &[[f32; 3]], nodes: &str, scenes: &str) -> Vec<u8> {
        let mut bin = Vec::new();
        for position in positions {
            for component in position {
                bin.extend_from_slice(&component.to_le_bytes());
            }
        }
        let mut minimum = [f32::INFINITY; 3];
        let mut maximum = [f32::NEG_INFINITY; 3];
        for position in positions {
            for (axis, value) in position.iter().enumerate() {
                minimum[axis] = minimum[axis].min(*value);
                maximum[axis] = maximum[axis].max(*value);
            }
        }
        let json = format!(
            "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\"scenes\":[{scenes}],\"nodes\":{nodes},\"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0}}}}]}}],\"accessors\":[{{\"bufferView\":0,\"componentType\":5126,\"count\":{},\"type\":\"VEC3\",\"min\":[{},{},{}],\"max\":[{},{},{}]}}],\"bufferViews\":[{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":{}}}],\"buffers\":[{{\"byteLength\":{}}}]}}",
            positions.len(),
            minimum[0],
            minimum[1],
            minimum[2],
            maximum[0],
            maximum[1],
            maximum[2],
            bin.len(),
            bin.len()
        );
        glb(&json, &bin)
    }

    #[test]
    fn gltf_node_translation_then_axis_rotation() {
        let positions = [[1.0, 0.0, -1.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let nodes = "[{\"translation\":[1,2,3],\"children\":[1]},{\"mesh\":0}]";
        let scenes = "{\"nodes\":[0]}";
        let bytes = triangle_glb(&positions, nodes, scenes);
        let mesh = decode_mesh(&bytes, None, None).unwrap();
        let world = mesh.center();
        let extent = mesh.extent();
        let unit = mesh.unit_position(0).unwrap();
        let reconstructed = Vector3::new(
            world.x + unit.x * extent.x,
            world.y + unit.y * extent.y,
            world.z + unit.z * extent.z,
        );
        assert!(approx(reconstructed, Vector3::new(-2.0, 2.0, -2.0)));
    }

    #[test]
    fn gltf_flat_normals_are_generated() {
        let positions = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 4.0, 0.0]];
        let nodes = "[{\"mesh\":0}]";
        let scenes = "{\"nodes\":[0]}";
        let bytes = triangle_glb(&positions, nodes, scenes);
        let mesh = decode_mesh(&bytes, None, None).unwrap();
        for normal in mesh.normals() {
            assert!(approx(*normal, Vector3::new(0.0, 0.0, -1.0)));
        }
    }

    fn base64_encode(bytes: &[u8]) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut output = String::new();
        for chunk in bytes.chunks(3) {
            let first = u32::from(chunk[0]);
            let second = u32::from(chunk.get(1).copied().unwrap_or(0));
            let third = u32::from(chunk.get(2).copied().unwrap_or(0));
            let value = (first << 16) | (second << 8) | third;
            output.push(ALPHABET[((value >> 18) & 63) as usize] as char);
            output.push(ALPHABET[((value >> 12) & 63) as usize] as char);
            output.push(if chunk.len() > 1 {
                ALPHABET[((value >> 6) & 63) as usize] as char
            } else {
                '='
            });
            output.push(if chunk.len() > 2 {
                ALPHABET[(value & 63) as usize] as char
            } else {
                '='
            });
        }
        output
    }

    fn position_bytes(positions: &[[f32; 3]]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for position in positions {
            for component in position {
                bytes.extend_from_slice(&component.to_le_bytes());
            }
        }
        bytes
    }

    fn triangle_json(buffer: &str) -> String {
        format!(
            "{{\"asset\":{{\"version\":\"2.0\"}},\"nodes\":[{{\"mesh\":0}}],\"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0}}}}]}}],\"accessors\":[{{\"bufferView\":0,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\",\"min\":[0,0,0],\"max\":[2,4,0]}}],\"bufferViews\":[{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":36}}],\"buffers\":[{buffer}]}}"
        )
    }

    #[test]
    fn gltf_data_uri_and_missing_scenes_are_accepted() {
        let positions = [[0.0f32, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 4.0, 0.0]];
        let encoded = base64_encode(&position_bytes(&positions));
        let buffer = format!(
            "{{\"byteLength\":36,\"uri\":\"data:application/octet-stream;base64,{encoded}\"}}"
        );
        let json = triangle_json(&buffer);
        let mesh = decode_mesh(json.as_bytes(), None, None).unwrap();
        assert_eq!(mesh.triangle_count(), 1);
        assert!(approx(mesh.extent(), Vector3::new(2.0, 4.0, 0.0)));
    }

    #[test]
    fn gltf_external_buffers_resolve_inside_the_allowed_roots() {
        use crate::test_support::TempDir;

        let directory = TempDir::new("mesh-external");
        let positions = [[0.0f32, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 4.0, 0.0]];
        directory.write("models/data.bin", &position_bytes(&positions));
        let buffer = "{\"byteLength\":36,\"uri\":\"data.bin\"}";
        let json = triangle_json(buffer);
        let mesh_path = directory.path().join("models/mesh.gltf");
        let mesh = decode_mesh(json.as_bytes(), Some(&mesh_path), None).unwrap();
        assert_eq!(mesh.triangle_count(), 1);

        // A buffer outside the mesh directory is rejected when there is no
        // content directory to widen the allowed roots.
        directory.write("outside.bin", &position_bytes(&positions));
        let buffer = "{\"byteLength\":36,\"uri\":\"../outside.bin\"}";
        let json = triangle_json(buffer);
        let error = decode_mesh(json.as_bytes(), Some(&mesh_path), None).unwrap_err();
        assert_eq!(error.kind(), crate::LoadErrorKind::Decode);
    }

    #[test]
    fn gltf_rejects_unsupported_required_extensions() {
        let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let mut bin = Vec::new();
        for position in positions {
            for component in position {
                bin.extend_from_slice(&component.to_le_bytes());
            }
        }
        let json = "{\"asset\":{\"version\":\"2.0\"},\"extensionsRequired\":[\"KHR_draco_mesh_compression\"],\"scene\":0,\"scenes\":[{\"nodes\":[0]}],\"nodes\":[{\"mesh\":0}],\"meshes\":[{\"primitives\":[{\"attributes\":{\"POSITION\":0}}]}],\"accessors\":[{\"bufferView\":0,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\",\"min\":[0,0,0],\"max\":[1,1,0]}],\"bufferViews\":[{\"buffer\":0,\"byteOffset\":0,\"byteLength\":36}],\"buffers\":[{\"byteLength\":36}]}";
        let bytes = glb(json, &bin);
        assert!(decode_mesh(&bytes, None, None).is_err());
    }
}
