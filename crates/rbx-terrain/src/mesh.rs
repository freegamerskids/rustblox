//! Surface Nets meshing of the solid and liquid fields.

use std::collections::HashMap;

use rbx_math::{Vector3, Vector3int16};

use crate::material::Material;
use crate::terrain::Terrain;

/// Number of voxel cells along one render chunk edge.
pub const RENDER_CHUNK_SIZE: i32 = 16;

/// The isovalue of both fields.
const ISOVALUE: f32 = 0.5;

/// One mesh vertex with its outward normal and material blend.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshVertex {
    /// World-space position.
    pub position: Vector3,
    /// Outward unit normal.
    pub normal: Vector3,
    /// Dominant material of the nearby solid samples, or `Water`.
    pub material: Material,
    /// Normalised `(material, weight)` list available for blending.
    pub material_weights: Vec<(Material, f32)>,
}

/// One triangle of a terrain mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshTriangle {
    /// Vertex indices, wound so the geometric normal points out of the
    /// solid (or outward from the water body).
    pub indices: [u32; 3],
    /// Dominant material of the first vertex.
    pub material: Material,
    /// Unit geometric normal.
    pub normal: Vector3,
}

/// A triangle mesh for one render chunk or for the whole terrain.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    /// The vertices.
    pub vertices: Vec<MeshVertex>,
    /// The triangles.
    pub triangles: Vec<MeshTriangle>,
}

impl Mesh {
    /// Whether the mesh has no triangles.
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// The three world-space positions of a triangle.
    pub fn triangle_positions(&self, triangle: usize) -> Option<[Vector3; 3]> {
        let triangle = self.triangles.get(triangle)?;
        Some(
            triangle
                .indices
                .map(|index| self.vertices[index as usize].position),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Solid,
    Liquid,
}

impl Terrain {
    /// The solid surface mesh of the whole terrain.
    pub fn solid_mesh(&self) -> Mesh {
        build_mesh(self, Field::Solid, None)
    }

    /// The water surface mesh of the whole terrain.
    pub fn water_mesh(&self) -> Mesh {
        build_mesh(self, Field::Liquid, None)
    }

    /// The solid surface mesh of one 16³ render chunk.
    pub fn solid_chunk_mesh(&self, chunk: Vector3int16) -> Mesh {
        build_mesh(
            self,
            Field::Solid,
            Some([chunk.x as i32, chunk.y as i32, chunk.z as i32]),
        )
    }

    /// The water surface mesh of one 16³ render chunk.
    pub fn water_chunk_mesh(&self, chunk: Vector3int16) -> Mesh {
        build_mesh(
            self,
            Field::Liquid,
            Some([chunk.x as i32, chunk.y as i32, chunk.z as i32]),
        )
    }

    fn field_value(&self, cell: [i32; 3], field: Field) -> f32 {
        let voxel = self.grid.get(cell);
        match field {
            Field::Solid => voxel.solid_occupancy(),
            Field::Liquid => voxel.liquid_occupancy(),
        }
    }

    fn sample_field(&self, point: Vector3, field: Field) -> f32 {
        let sample = point / 4.0 - Vector3::new(0.5, 0.5, 0.5);
        let base = [
            sample.x.floor() as i32,
            sample.y.floor() as i32,
            sample.z.floor() as i32,
        ];
        let fraction = [
            sample.x - base[0] as f32,
            sample.y - base[1] as f32,
            sample.z - base[2] as f32,
        ];
        let mut values = [0.0_f32; 8];
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let cell = [base[0] + x, base[1] + y, base[2] + z];
                    values[x as usize + 2 * y as usize + 4 * z as usize] =
                        self.field_value(cell, field);
                }
            }
        }
        trilinear(&values, fraction)
    }

    fn gradient_field(&self, point: Vector3, field: Field) -> Vector3 {
        let sample = point / 4.0 - Vector3::new(0.5, 0.5, 0.5);
        let base = [
            sample.x.floor() as i32,
            sample.y.floor() as i32,
            sample.z.floor() as i32,
        ];
        let fraction = [
            sample.x - base[0] as f32,
            sample.y - base[1] as f32,
            sample.z - base[2] as f32,
        ];
        let mut values = [0.0_f32; 8];
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let cell = [base[0] + x, base[1] + y, base[2] + z];
                    values[x as usize + 2 * y as usize + 4 * z as usize] =
                        self.field_value(cell, field);
                }
            }
        }
        let [u, v, w] = fraction;
        let gradient = Vector3::new(
            (1.0 - v) * (1.0 - w) * (values[1] - values[0])
                + v * (1.0 - w) * (values[3] - values[2])
                + (1.0 - v) * w * (values[5] - values[4])
                + v * w * (values[7] - values[6]),
            (1.0 - u) * (1.0 - w) * (values[2] - values[0])
                + u * (1.0 - w) * (values[3] - values[1])
                + (1.0 - u) * w * (values[6] - values[4])
                + u * w * (values[7] - values[5]),
            (1.0 - u) * (1.0 - v) * (values[4] - values[0])
                + u * (1.0 - v) * (values[5] - values[1])
                + (1.0 - u) * v * (values[6] - values[2])
                + u * v * (values[7] - values[3]),
        );
        gradient / 4.0
    }
}

fn trilinear(values: &[f32; 8], fraction: [f32; 3]) -> f32 {
    let [u, v, w] = fraction;
    let x00 = values[0] * (1.0 - u) + values[1] * u;
    let x10 = values[2] * (1.0 - u) + values[3] * u;
    let x01 = values[4] * (1.0 - u) + values[5] * u;
    let x11 = values[6] * (1.0 - u) + values[7] * u;
    let y0 = x00 * (1.0 - v) + x10 * v;
    let y1 = x01 * (1.0 - v) + x11 * v;
    y0 * (1.0 - w) + y1 * w
}

fn build_mesh(terrain: &Terrain, field: Field, chunk: Option<[i32; 3]>) -> Mesh {
    let mut builder = MeshBuilder {
        terrain,
        field,
        mesh: Mesh::default(),
        cache: HashMap::new(),
    };
    match chunk {
        Some(chunk) => {
            let base = [
                chunk[0] * RENDER_CHUNK_SIZE,
                chunk[1] * RENDER_CHUNK_SIZE,
                chunk[2] * RENDER_CHUNK_SIZE,
            ];
            for x in 0..RENDER_CHUNK_SIZE {
                for y in 0..RENDER_CHUNK_SIZE {
                    for z in 0..RENDER_CHUNK_SIZE {
                        let cell = [base[0] + x, base[1] + y, base[2] + z];
                        if !terrain.grid.get(cell).is_empty() {
                            builder.mesh_cell(cell);
                        }
                    }
                }
            }
        }
        None => {
            terrain
                .grid
                .for_each_cell(|cell, _| builder.mesh_cell(cell));
        }
    }
    builder.finish_normals();
    builder.mesh
}

struct MeshBuilder<'a> {
    terrain: &'a Terrain,
    field: Field,
    mesh: Mesh,
    cache: HashMap<[i32; 3], u32>,
}

impl MeshBuilder<'_> {
    fn mesh_cell(&mut self, cell: [i32; 3]) {
        for axis in 0..3 {
            for direction in [-1_i32, 1] {
                let mut neighbor = cell;
                neighbor[axis] += direction;
                let low_value = self.terrain.field_value(cell, self.field);
                let high_value = self.terrain.field_value(neighbor, self.field);
                if (low_value >= ISOVALUE) == (high_value >= ISOVALUE) {
                    continue;
                }
                let neighbor_stored = !self.terrain.grid.get(neighbor).is_empty();
                if neighbor_stored && cell >= neighbor {
                    continue;
                }
                let lower = if direction > 0 { cell } else { neighbor };
                self.emit_quad(lower, axis);
            }
        }
    }

    fn emit_quad(&mut self, lower: [i32; 3], axis: usize) {
        let other = [(axis + 1) % 3, (axis + 2) % 3];
        let offsets = [(-1_i32, -1_i32), (0, -1), (0, 0), (-1, 0)];
        let mut vertices = [0_u32; 4];
        for (slot, (first, second)) in offsets.into_iter().enumerate() {
            let mut dual = lower;
            dual[other[0]] += first;
            dual[other[1]] += second;
            match self.vertex(dual) {
                Some(index) => vertices[slot] = index,
                None => return,
            }
        }
        let low_value = self.terrain.field_value(lower, self.field);
        let mut high = lower;
        high[axis] += 1;
        let high_value = self.terrain.field_value(high, self.field);
        let mut order = vertices;
        if high_value > low_value {
            order.reverse();
        }
        let [a, b, c, d] = order;
        let pa = self.mesh.vertices[a as usize].position;
        let pb = self.mesh.vertices[b as usize].position;
        let pc = self.mesh.vertices[c as usize].position;
        let pd = self.mesh.vertices[d as usize].position;
        let first_diagonal = (pc - pa).dot(pc - pa);
        let second_diagonal = (pd - pb).dot(pd - pb);
        if first_diagonal <= second_diagonal {
            self.push_triangle(a, b, c);
            self.push_triangle(a, c, d);
        } else {
            self.push_triangle(a, b, d);
            self.push_triangle(b, c, d);
        }
    }

    fn push_triangle(&mut self, a: u32, b: u32, c: u32) {
        let pa = self.mesh.vertices[a as usize].position;
        let pb = self.mesh.vertices[b as usize].position;
        let pc = self.mesh.vertices[c as usize].position;
        let cross = (pb - pa).cross(pc - pa);
        let area = cross.magnitude() * 0.5;
        if area < 1e-6 {
            return;
        }
        let normal = cross.unit();
        let material = self.mesh.vertices[a as usize].material;
        self.mesh.triangles.push(MeshTriangle {
            indices: [a, b, c],
            material,
            normal,
        });
    }

    fn vertex(&mut self, dual: [i32; 3]) -> Option<u32> {
        if let Some(index) = self.cache.get(&dual) {
            return Some(*index);
        }
        let (position, normal, material, weights) = self.build_vertex(dual)?;
        let index = self.mesh.vertices.len() as u32;
        self.mesh.vertices.push(MeshVertex {
            position,
            normal,
            material,
            material_weights: weights,
        });
        self.cache.insert(dual, index);
        Some(index)
    }

    #[allow(clippy::type_complexity)]
    fn build_vertex(
        &self,
        dual: [i32; 3],
    ) -> Option<(Vector3, Vector3, Material, Vec<(Material, f32)>)> {
        let mut values = [0.0_f32; 8];
        let mut corners = [Vector3::ZERO; 8];
        let mut coordinates = [[0_i32; 3]; 8];
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let index = x as usize + 2 * y as usize + 4 * z as usize;
                    let cell = [dual[0] + x, dual[1] + y, dual[2] + z];
                    coordinates[index] = cell;
                    values[index] = self.terrain.field_value(cell, self.field);
                    corners[index] = Vector3::new(
                        cell[0] as f32 * 4.0 + 2.0,
                        cell[1] as f32 * 4.0 + 2.0,
                        cell[2] as f32 * 4.0 + 2.0,
                    );
                }
            }
        }
        let mut sum = Vector3::ZERO;
        let mut crossings = 0_u32;
        for axis in 0..3 {
            for first in 0..4 {
                let (a, b) = edge_corners(axis, first);
                let (value_a, value_b) = (values[a], values[b]);
                if (value_a >= ISOVALUE) == (value_b >= ISOVALUE) || value_a == value_b {
                    continue;
                }
                let t = (ISOVALUE - value_a) / (value_b - value_a);
                sum = sum + corners[a] + (corners[b] - corners[a]) * t;
                crossings += 1;
            }
        }
        if crossings == 0 {
            return None;
        }
        let mut position = sum / crossings as f32;
        let field_at = self.terrain.sample_field(position, self.field);
        let gradient = self.terrain.gradient_field(position, self.field);
        let gradient_squared = gradient.dot(gradient);
        if gradient_squared > 1.0e-12 {
            position = position - gradient * ((field_at - ISOVALUE) / gradient_squared);
        }
        let low = Vector3::new(
            dual[0] as f32 * 4.0 + 1.0,
            dual[1] as f32 * 4.0 + 1.0,
            dual[2] as f32 * 4.0 + 1.0,
        );
        let high = Vector3::new(
            dual[0] as f32 * 4.0 + 7.0,
            dual[1] as f32 * 4.0 + 7.0,
            dual[2] as f32 * 4.0 + 7.0,
        );
        position = position.max(low).min(high);
        let gradient = self.terrain.gradient_field(position, self.field);
        let normal = if gradient.dot(gradient) > 1.0e-24 {
            -gradient.unit()
        } else {
            Vector3::ZERO
        };
        let (material, weights) = self.vertex_material(&values, &coordinates);
        Some((position, normal, material, weights))
    }

    fn vertex_material(
        &self,
        values: &[f32; 8],
        coordinates: &[[i32; 3]; 8],
    ) -> (Material, Vec<(Material, f32)>) {
        if self.field == Field::Liquid {
            return (Material::Water, vec![(Material::Water, 1.0)]);
        }
        let mut weights: Vec<(Material, f32)> = Vec::new();
        for (index, value) in values.iter().enumerate() {
            if *value < ISOVALUE {
                continue;
            }
            let material = self.terrain.grid.get(coordinates[index]).solid_material();
            if material == Material::Air {
                continue;
            }
            let weight = value - ISOVALUE;
            if let Some(entry) = weights
                .iter_mut()
                .find(|(existing, _)| *existing == material)
            {
                entry.1 += weight;
            } else {
                weights.push((material, weight));
            }
        }
        let total: f32 = weights.iter().map(|(_, weight)| *weight).sum();
        if total > 0.0 {
            for (_, weight) in &mut weights {
                *weight /= total;
            }
        }
        let mut dominant = Material::Air;
        let mut dominant_weight = -1.0_f32;
        let mut dominant_corner = [i32::MAX; 3];
        for (material, weight) in &weights {
            let mut coordinate = [i32::MAX; 3];
            for (index, value) in values.iter().enumerate() {
                if *value >= ISOVALUE
                    && self.terrain.grid.get(coordinates[index]).solid_material() == *material
                    && coordinates[index] < coordinate
                {
                    coordinate = coordinates[index];
                }
            }
            let better = *weight > dominant_weight
                || (*weight == dominant_weight
                    && (material.enum_value() < dominant.enum_value()
                        || (material.enum_value() == dominant.enum_value()
                            && coordinate < dominant_corner)));
            if better {
                dominant = *material;
                dominant_weight = *weight;
                dominant_corner = coordinate;
            }
        }
        (dominant, weights)
    }

    fn finish_normals(&mut self) {
        let mut accumulated = vec![Vector3::ZERO; self.mesh.vertices.len()];
        for triangle in &self.mesh.triangles {
            let positions = triangle
                .indices
                .map(|index| self.mesh.vertices[index as usize].position);
            let cross = (positions[1] - positions[0]).cross(positions[2] - positions[0]);
            for index in triangle.indices {
                accumulated[index as usize] = accumulated[index as usize] + cross;
            }
        }
        for (vertex, accumulated) in self.mesh.vertices.iter_mut().zip(accumulated) {
            if vertex.normal.dot(vertex.normal) <= 1.0e-24 {
                vertex.normal = if accumulated.dot(accumulated) > 1.0e-24 {
                    accumulated.unit()
                } else {
                    Vector3::Y_AXIS
                };
            }
        }
    }
}

/// The two corner indices of the `first`-th edge along `axis`.
fn edge_corners(axis: usize, first: usize) -> (usize, usize) {
    let (first_bit, second_bit) = (first % 2, first / 2);
    match axis {
        0 => (
            2 * first_bit + 4 * second_bit,
            1 + 2 * first_bit + 4 * second_bit,
        ),
        1 => (first_bit + 4 * second_bit, first_bit + 2 + 4 * second_bit),
        _ => (first_bit + 2 * second_bit, first_bit + 2 * second_bit + 4),
    }
}
