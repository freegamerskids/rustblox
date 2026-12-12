//! Animated terrain decoration: grass blades on `Grass` and `LeafyGrass`
//! terrain cells.
//!
//! The blade geometry is placed on a world-space lattice over the solid
//! terrain mesh the renderer already receives, so this module adds no terrain
//! pass and no second surface extraction. Placement follows the reference
//! grass shader family (`GrassVSUnified`, `GrassFSUnified`,
//! `GrassHQVSWindDepth`, `GrassVSDepth`, `GrassShadowVS`/`GrassShadowPS_`, seen
//! through `shaders-from-roblox`): blades on a one-stud cell lattice, a hashed
//! sub-cell offset, a per-blade height variation, distance-based density
//! reduction, and blades that sink into the ground at the fade distance. The
//! sway is evaluated in `grass.wgsl` from the wind direction, wind speed and
//! time, so a frame only uploads the static blade mesh when the camera or the
//! terrain changes.
//!
//! Observable rules, restated in `docs/spec/render.md` section 2.14:
//!
//! * blades exist only on upward-facing `Grass`/`LeafyGrass` terrain triangles;
//! * no blade is placed where the water surface covers the solid surface;
//! * blades are generated within [`GRASS_RADIUS`] + [`GRASS_GENERATION_MARGIN`]
//!   of the camera and fade to the ground by [`GRASS_RADIUS`];
//! * the placement is deterministic for a camera cell, terrain and settings.

use std::sync::Arc;

use rbx_math::{Color3, Vector3};

use crate::Material;
use crate::scene::{TerrainDraw, TerrainMeshData};

/// Horizontal distance from the camera at which blades have fully sunk into
/// the ground.
pub const GRASS_RADIUS: f32 = 40.0;

/// Extra horizontal radius generated so a small camera move does not rebuild
/// the mesh.
pub const GRASS_GENERATION_MARGIN: f32 = 8.0;

/// Width of the sink-in band at the fade radius.
pub const GRASS_FADE_STUDS: f32 = 6.0;

/// Width of one blade-placement cell. Each cell grows
/// [`GRASS_BLADES_PER_CELL`] blades.
pub const GRASS_CELL_STUDS: f32 = 1.0;

/// Blades grown per cell. Two sub-cell positions keep a field from reading as
/// isolated needles while staying far inside the blade budget.
pub const GRASS_BLADES_PER_CELL: usize = 2;

/// Sub-cell sample positions, in cell units.
const GRASS_SUB_CELLS: [(f32, f32); GRASS_BLADES_PER_CELL] = [(0.27, 0.31), (0.73, 0.69)];

/// Distance within which every cell grows a blade.
pub const GRASS_FULL_DENSITY_STUDS: f32 = 20.0;

/// Fraction of cells that keep a blade at the generation radius.
pub const GRASS_MIN_DENSITY: f32 = 0.25;

/// Nominal blade height at `GrassLength = 1`, in studs.
pub const GRASS_BLADE_HEIGHT: f32 = 1.0;

/// Largest sub-cell placement offset, in studs.
pub const GRASS_JITTER_STUDS: f32 = 0.32;

/// The default breeze direction when `Workspace.GlobalWind` is zero.
pub const DEFAULT_WIND_DIRECTION: Vector3 = Vector3::new(0.94, 0.0, -0.34);

/// The default wind speed in studs per second.
pub const DEFAULT_WIND_SPEED: f32 = 1.2;

/// The default gust amplitude, in studs of lattice travel.
pub const DEFAULT_GUST_GAIN: f32 = 0.6;

/// The default gust frequency in cycles per second.
pub const DEFAULT_GUST_FREQUENCY: f32 = 0.35;

/// The constant lean of a blade tip along the wind, in studs at
/// `GrassLength = 1`.
pub const GRASS_LEAN: f32 = 0.18;

/// The amplitude of the wind-field sway, in studs at `GrassLength = 1`.
pub const GRASS_SWAY: f32 = 0.55;

/// A safety cap on generated blades. The default radius needs well under half
/// of it; the cap keeps a pathological mesh from allocating without bound.
pub const GRASS_MAX_BLADES: usize = 48_000;

/// Water surfaces this close above a blade base suppress the blade.
const WATER_CLEARANCE: f32 = 0.05;

/// The wind vector resolved into a direction and a speed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrassWind {
    /// Unit horizontal wind direction.
    pub direction: Vector3,
    /// Wind speed in studs per second.
    pub speed: f32,
    /// Gust amplitude in studs of lattice travel.
    pub gust_gain: f32,
    /// Gust frequency in cycles per second.
    pub gust_frequency: f32,
}

impl Default for GrassWind {
    fn default() -> Self {
        Self {
            direction: DEFAULT_WIND_DIRECTION,
            speed: DEFAULT_WIND_SPEED,
            gust_gain: DEFAULT_GUST_GAIN,
            gust_frequency: DEFAULT_GUST_FREQUENCY,
        }
    }
}

impl GrassWind {
    /// Resolves `Workspace.GlobalWind` (`studs`/second) into the wind model.
    ///
    /// A zero or non-finite horizontal vector keeps the default breeze.
    pub fn from_global_wind(wind: Vector3) -> Self {
        let default = Self::default();
        let horizontal = Vector3::new(finite(wind.x, 0.0), 0.0, finite(wind.z, 0.0));
        let speed = (horizontal.x * horizontal.x + horizontal.z * horizontal.z).sqrt();
        if !(speed.is_finite() && speed > 1.0e-3) {
            return default;
        }
        Self {
            direction: horizontal / speed,
            speed,
            ..default
        }
    }
}

fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// One blade corner uploaded to the GPU.
///
/// Three consecutive vertices form one blade: base-left, base-right and tip.
/// The blade is one triangle, `0.18 × height` wide at its base with its height
/// along `params.x`; the shader adds the wind bend and the distance fade.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrassVertex {
    /// World-space position of the corner before the wind bend.
    pub position: [f32; 3],
    /// Horizontal unit vector from the base-left to the base-right corner.
    pub lateral: [f32; 2],
    /// Terrain palette colour, gamma-2 encoded like [`crate::TerrainVertex`].
    pub color: [f32; 3],
    /// `x` blade height in studs, `y` corner (`0`, `1`, `2`), `z` material
    /// atlas layer, `w` per-blade phase in `0..1`.
    pub params: [f32; 4],
}

/// The triangles of one grass mesh.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GrassMeshData {
    /// Three vertices per blade.
    pub vertices: Vec<GrassVertex>,
    /// Triangle indices, three per blade.
    pub indices: Vec<u32>,
}

impl GrassMeshData {
    /// Whether the mesh has no blades.
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// The number of blades in the mesh.
    pub fn blade_count(&self) -> usize {
        self.vertices.len() / 3
    }
}

/// One terrain cell that can grow a blade.
#[derive(Debug, Clone, Copy)]
struct Cell {
    height: f32,
    color: Color3,
    material: Material,
}

/// Builds the grass mesh for one camera position.
///
/// `terrain` must contain the frame's solid and water draws. A draw's mesh is
/// only read, never retained. Returns an empty mesh when decoration is
/// disabled, `grass_length` is zero, or no grass surface is in range.
pub fn build_grass_mesh(
    terrain: &[TerrainDraw],
    camera: Vector3,
    grass_length: f32,
) -> GrassMeshData {
    let length = finite(grass_length, 0.0).clamp(0.0, 1.0);
    if length <= 0.0 || terrain.is_empty() {
        return GrassMeshData::default();
    }
    let radius = GRASS_RADIUS + GRASS_GENERATION_MARGIN;
    let Some(grid) = Grid::new(camera, radius) else {
        return GrassMeshData::default();
    };
    let mut surface = vec![None; grid.width * grid.width];
    let mut water = vec![f32::NEG_INFINITY; grid.width * grid.width];
    for draw in terrain {
        if draw.mesh.is_empty() {
            continue;
        }
        if draw.water {
            grid.rasterize_water(&draw.mesh, &mut water);
        } else {
            grid.rasterize_surface(&draw.mesh, &mut surface);
        }
    }
    let mut mesh = GrassMeshData::default();
    let camera_x = finite(camera.x, 0.0);
    let camera_z = finite(camera.z, 0.0);
    for row in 0..grid.width {
        for column in 0..grid.width {
            let index = row * grid.width + column;
            let Some(cell) = surface[index] else {
                continue;
            };
            let x = grid.origin_x + column as f32 * GRASS_CELL_STUDS;
            let z = grid.origin_z + row as f32 * GRASS_CELL_STUDS;
            let distance = ((x - camera_x).powi(2) + (z - camera_z).powi(2)).sqrt();
            if distance > radius {
                continue;
            }
            if water[index] >= cell.height - WATER_CLEARANCE {
                continue;
            }
            let density = blade_density(distance);
            for (slot, (offset_x, offset_z)) in GRASS_SUB_CELLS.iter().enumerate() {
                let hash = hash_cell(
                    (column * GRASS_BLADES_PER_CELL + slot) as i32 + grid.cell_x,
                    (row * GRASS_BLADES_PER_CELL + slot) as i32 + grid.cell_z,
                );
                if unit(hash) > density {
                    continue;
                }
                let jitter_x = (unit(hash.rotate_left(8)) - 0.5) * GRASS_JITTER_STUDS;
                let jitter_z = (unit(hash.rotate_left(17)) - 0.5) * GRASS_JITTER_STUDS;
                let size = 0.75 + 0.5 * unit(hash.rotate_left(23));
                let height = length * GRASS_BLADE_HEIGHT * size;
                let phase = unit(hash.rotate_left(29));
                let yaw = phase * std::f32::consts::TAU;
                let lateral = [yaw.cos(), yaw.sin()];
                let base = Vector3::new(
                    x + offset_x * GRASS_CELL_STUDS + jitter_x,
                    cell.height - 0.02,
                    z + offset_z * GRASS_CELL_STUDS + jitter_z,
                );
                let base_index = mesh.vertices.len() as u32;
                for corner in 0..3 {
                    mesh.vertices.push(GrassVertex {
                        position: [base.x, base.y, base.z],
                        lateral,
                        color: [cell.color.r, cell.color.g, cell.color.b],
                        params: [
                            height,
                            corner as f32,
                            cell.material.atlas_index() as f32,
                            phase,
                        ],
                    });
                }
                mesh.indices
                    .extend_from_slice(&[base_index, base_index + 1, base_index + 2]);
                if mesh.blade_count() >= GRASS_MAX_BLADES {
                    return mesh;
                }
            }
        }
    }
    mesh
}

/// The fraction of cells that grow a blade at `distance` from the camera.
fn blade_density(distance: f32) -> f32 {
    if distance <= GRASS_FULL_DENSITY_STUDS {
        return 1.0;
    }
    let span = (GRASS_RADIUS + GRASS_GENERATION_MARGIN) - GRASS_FULL_DENSITY_STUDS;
    let t = ((distance - GRASS_FULL_DENSITY_STUDS) / span).clamp(0.0, 1.0);
    1.0 - t * (1.0 - GRASS_MIN_DENSITY)
}

/// The lattice of one-stud terrain cells around the camera.
#[derive(Debug, Clone, Copy)]
struct Grid {
    origin_x: f32,
    origin_z: f32,
    cell_x: i32,
    cell_z: i32,
    width: usize,
}

impl Grid {
    fn new(camera: Vector3, radius: f32) -> Option<Self> {
        let width = ((2.0 * radius / GRASS_CELL_STUDS).ceil() as usize) + 3;
        if width == 0 || width > 512 {
            return None;
        }
        let cell_x = (finite(camera.x, 0.0) - radius).div_euclid(GRASS_CELL_STUDS) as i32;
        let cell_z = (finite(camera.z, 0.0) - radius).div_euclid(GRASS_CELL_STUDS) as i32;
        Some(Self {
            origin_x: cell_x as f32 * GRASS_CELL_STUDS,
            origin_z: cell_z as f32 * GRASS_CELL_STUDS,
            cell_x,
            cell_z,
            width,
        })
    }

    /// The clamped cell range covered by an XZ box, or `None` when the box
    /// lies entirely outside the grid.
    fn cell_range(
        &self,
        minimum_x: f32,
        minimum_z: f32,
        maximum_x: f32,
        maximum_z: f32,
    ) -> Option<(usize, usize, usize, usize)> {
        let last = self.width as f32 - 1.0;
        let column_start = ((minimum_x - self.origin_x) / GRASS_CELL_STUDS).floor();
        let row_start = ((minimum_z - self.origin_z) / GRASS_CELL_STUDS).floor();
        let column_end = ((maximum_x - self.origin_x) / GRASS_CELL_STUDS).floor();
        let row_end = ((maximum_z - self.origin_z) / GRASS_CELL_STUDS).floor();
        if !(column_start.is_finite()
            && row_start.is_finite()
            && column_end.is_finite()
            && row_end.is_finite())
        {
            return None;
        }
        if column_end < 0.0 || row_end < 0.0 || column_start > last || row_start > last {
            return None;
        }
        Some((
            row_start.max(0.0) as usize,
            column_start.max(0.0) as usize,
            row_end.min(last) as usize,
            column_end.min(last) as usize,
        ))
    }

    /// Rasterises upward-facing grass triangles into the cell grid, keeping
    /// the highest surface per cell.
    fn rasterize_surface(&self, mesh: &Arc<TerrainMeshData>, cells: &mut [Option<Cell>]) {
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let (Some(a), Some(b), Some(c)) = (
                mesh.vertices.get(triangle[0] as usize),
                mesh.vertices.get(triangle[1] as usize),
                mesh.vertices.get(triangle[2] as usize),
            ) else {
                continue;
            };
            let material = dominant_material(a.material, b.material, c.material);
            if !is_grass(material) {
                continue;
            }
            let normal = (a.normal + b.normal + c.normal).unit();
            if !normal.y.is_finite() || normal.y < 0.5 {
                continue;
            }
            self.rasterize_triangle(
                [a.position, b.position, c.position],
                |row, column, height, weights| {
                    let vertex = [a, b, c][dominant_corner(weights)];
                    let cell = Cell {
                        height,
                        color: vertex.color,
                        material: vertex.material,
                    };
                    let index = row * self.width + column;
                    if cells[index].is_none_or(|existing| height > existing.height) {
                        cells[index] = Some(cell);
                    }
                },
            );
        }
    }

    /// Rasterises upward-facing water triangles into a per-cell maximum height.
    fn rasterize_water(&self, mesh: &Arc<TerrainMeshData>, heights: &mut [f32]) {
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let (Some(a), Some(b), Some(c)) = (
                mesh.vertices.get(triangle[0] as usize),
                mesh.vertices.get(triangle[1] as usize),
                mesh.vertices.get(triangle[2] as usize),
            ) else {
                continue;
            };
            if (a.normal + b.normal + c.normal).unit().y < 0.3 {
                continue;
            }
            self.rasterize_triangle(
                [a.position, b.position, c.position],
                |row, column, height, _| {
                    let index = row * self.width + column;
                    heights[index] = heights[index].max(height);
                },
            );
        }
    }

    /// Walks the cells whose centres fall inside the triangle's XZ footprint.
    fn rasterize_triangle(
        &self,
        positions: [Vector3; 3],
        mut visit: impl FnMut(usize, usize, f32, [f32; 3]),
    ) {
        let [a, b, c] = positions;
        let area = (b.x - a.x) * (c.z - a.z) - (b.z - a.z) * (c.x - a.x);
        if area.abs() < 1.0e-6 {
            return;
        }
        let minimum_x = a.x.min(b.x).min(c.x);
        let maximum_x = a.x.max(b.x).max(c.x);
        let minimum_z = a.z.min(b.z).min(c.z);
        let maximum_z = a.z.max(b.z).max(c.z);
        let Some((row_start, column_start, row_end, column_end)) =
            self.cell_range(minimum_x, minimum_z, maximum_x, maximum_z)
        else {
            return;
        };
        for row in row_start..=row_end {
            for column in column_start..=column_end {
                let x = self.origin_x + (column as f32 + 0.5) * GRASS_CELL_STUDS;
                let z = self.origin_z + (row as f32 + 0.5) * GRASS_CELL_STUDS;
                let Some([wa, wb, wc]) = barycentric(x, z, a, b, c) else {
                    continue;
                };
                let height = wa * a.y + wb * b.y + wc * c.y;
                visit(row, column, height, [wa, wb, wc]);
            }
        }
    }
}

fn barycentric(x: f32, z: f32, a: Vector3, b: Vector3, c: Vector3) -> Option<[f32; 3]> {
    let denominator = (b.z - c.z) * (a.x - c.x) + (c.x - b.x) * (a.z - c.z);
    if denominator.abs() < 1.0e-12 {
        return None;
    }
    let wa = ((b.z - c.z) * (x - c.x) + (c.x - b.x) * (z - c.z)) / denominator;
    let wb = ((c.z - a.z) * (x - c.x) + (a.x - c.x) * (z - c.z)) / denominator;
    let wc = 1.0 - wa - wb;
    if wa < -1.0e-4 || wb < -1.0e-4 || wc < -1.0e-4 {
        return None;
    }
    Some([wa, wb, wc])
}

/// Whether a terrain material grows decorative grass.
pub fn is_grass(material: Material) -> bool {
    matches!(material, Material::Grass | Material::LeafyGrass)
}

/// The majority material of a triangle.
fn dominant_material(a: Material, b: Material, c: Material) -> Material {
    if a == b || a == c { a } else { b }
}

/// The corner with the greatest barycentric weight at the sampled point.
///
/// Terrain vertices carry the material of the surface they belong to, so the
/// heaviest corner is also the material that shades that point.
fn dominant_corner(weights: [f32; 3]) -> usize {
    let mut best = 0;
    let mut best_weight = f32::NEG_INFINITY;
    for (corner, weight) in weights.iter().enumerate() {
        if *weight > best_weight {
            best = corner;
            best_weight = *weight;
        }
    }
    best
}

/// A deterministic 32-bit hash of a lattice cell.
fn hash_cell(x: i32, y: i32) -> u32 {
    let mut value = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    value ^= value >> 15;
    value = value.wrapping_mul(0x2545_F491);
    value ^= value >> 13;
    value = value.wrapping_mul(0x27D4_EB2F);
    value ^ (value >> 16)
}

/// A uniform value in `0..1` from a hash.
fn unit(hash: u32) -> f32 {
    (hash & 0x00FF_FFFF) as f32 / 16_777_216.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Bounds;

    const GREEN: Color3 = Color3::new(0.42, 0.5, 0.25);

    fn quad(material: Material, water: bool) -> TerrainDraw {
        let corners = [(-8.0, -8.0), (-8.0, 8.0), (8.0, 8.0), (8.0, -8.0)];
        let vertices = corners
            .iter()
            .map(|(x, z)| crate::TerrainVertex {
                position: Vector3::new(*x, 0.0, *z),
                normal: Vector3::Y_AXIS,
                color: GREEN,
                material,
            })
            .collect();
        TerrainDraw {
            key: if water { 2 } else { 1 },
            mesh: Arc::new(TerrainMeshData {
                vertices,
                indices: vec![0, 1, 2, 0, 2, 3],
            }),
            water,
            opacity: 1.0,
            bounds: Bounds::new(Vector3::new(-8.0, 0.0, -8.0), Vector3::new(8.0, 0.0, 8.0)),
        }
    }

    #[test]
    fn grass_grows_only_on_grass_material() {
        let camera = Vector3::new(0.0, 5.0, 0.0);
        let grass = build_grass_mesh(&[quad(Material::Grass, false)], camera, 0.7);
        assert!(!grass.is_empty());
        assert!(grass.blade_count() > 50);
        let brick = build_grass_mesh(&[quad(Material::Brick, false)], camera, 0.7);
        assert!(brick.is_empty());
        let leafy = build_grass_mesh(&[quad(Material::LeafyGrass, false)], camera, 0.7);
        assert!(!leafy.is_empty());
    }

    #[test]
    fn no_blade_without_a_grass_length() {
        let camera = Vector3::new(0.0, 5.0, 0.0);
        assert!(build_grass_mesh(&[quad(Material::Grass, false)], camera, 0.0).is_empty());
    }

    #[test]
    fn water_covers_the_grass() {
        let camera = Vector3::new(0.0, 5.0, 0.0);
        let grass = quad(Material::Grass, false);
        let mut water = quad(Material::Water, true);
        // The water surface sits one stud above the grass.
        let vertices = water
            .mesh
            .vertices
            .iter()
            .map(|vertex| crate::TerrainVertex {
                position: Vector3::new(vertex.position.x, 1.0, vertex.position.z),
                ..*vertex
            })
            .collect();
        water.mesh = Arc::new(TerrainMeshData {
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
        });
        assert!(build_grass_mesh(&[grass, water], camera, 0.7).is_empty());
    }

    #[test]
    fn blades_stay_inside_the_generation_radius() {
        let camera = Vector3::new(0.0, 5.0, 0.0);
        let mesh = quad(Material::Grass, false);
        // Extend the quad well past the generation radius.
        let vertices = mesh
            .mesh
            .vertices
            .iter()
            .map(|vertex| crate::TerrainVertex {
                position: Vector3::new(vertex.position.x * 8.0, 0.0, vertex.position.z * 8.0),
                ..*vertex
            })
            .collect();
        let large = TerrainDraw {
            mesh: Arc::new(TerrainMeshData {
                vertices,
                indices: vec![0, 1, 2, 0, 2, 3],
            }),
            ..mesh
        };
        let grass = build_grass_mesh(&[large], camera, 0.7);
        assert!(!grass.is_empty(), "the large quad grew no blades");
        let limit = GRASS_RADIUS + GRASS_GENERATION_MARGIN + GRASS_CELL_STUDS;
        for vertex in &grass.vertices {
            let distance = (vertex.position[0] * vertex.position[0]
                + vertex.position[2] * vertex.position[2])
                .sqrt();
            assert!(distance < limit, "blade at {distance} studs");
        }
    }

    #[test]
    fn placement_is_deterministic() {
        let camera = Vector3::new(3.0, 5.0, -2.0);
        let first = build_grass_mesh(&[quad(Material::Grass, false)], camera, 0.7);
        let second = build_grass_mesh(&[quad(Material::Grass, false)], camera, 0.7);
        assert_eq!(first, second);
        assert_eq!(first.vertices.len(), first.blade_count() * 3);
    }

    #[test]
    fn wind_defaults_when_global_wind_is_zero() {
        let wind = GrassWind::from_global_wind(Vector3::ZERO);
        assert_eq!(wind.direction, DEFAULT_WIND_DIRECTION);
        assert_eq!(wind.speed, DEFAULT_WIND_SPEED);
    }

    #[test]
    fn global_wind_sets_the_direction_and_speed() {
        let wind = GrassWind::from_global_wind(Vector3::new(3.0, 0.0, 4.0));
        assert!((wind.speed - 5.0).abs() < 1.0e-5);
        assert!((wind.direction.x - 0.6).abs() < 1.0e-5);
        assert!((wind.direction.z - 0.8).abs() < 1.0e-5);
    }
}
