//! CPU light grid and froxel light clusters.
//!
//! The reference renderer samples two 3D volumes at shading time: a local
//! light map and a skylight volume, and it culls local lights per view cluster
//! (see `docs/spec/render.md` §2.15 for the reference shader evidence). This
//! module builds comparable CPU data:
//!
//! - [`LightGrid`] is a world-space voxel volume. Each cell stores the local
//!   light radiance arriving at the cell centre and a scalar skylight
//!   visibility. The skylight pass sweeps six axis directions through an
//!   occupancy grid and diffuses the result through empty cells, which gives
//!   a smooth gradient from an opening into a room.
//! - [`FroxelClusters`] partitions the view into screen tiles and radial
//!   distance slices and lists the local lights that can reach each one.
//!
//! Both are optional. A snapshot without them keeps the flat-ambient path and
//! the capped global light list, so a render with the feature disabled is
//! unchanged.

use std::sync::Arc;

use rbx_math::{Color3, Vector2, Vector3};

use crate::camera::{Camera, Projection};
use crate::lighting::LightAttenuationMode;
use crate::local_light::LocalLight;
use crate::mesh::Bounds;
use crate::{color_add, color_scale};

/// World size of one light-grid voxel, in studs.
///
/// The light grid has no observable resolution in the shader pack; four studs
/// matches the `Voxel` lighting tier's 4×4×4-stud voxel map. The value is a
/// rustblox choice and a quality knob: doubling it quarters the build cost.
pub const LIGHT_GRID_VOXEL_SIZE: f32 = 4.0;

/// Largest number of cells along one light-grid axis.
pub const LIGHT_GRID_MAX_CELLS_PER_AXIS: u32 = 40;

/// The default distance along the surface normal at which the grid is
/// sampled, in studs.
///
/// The reference vertex shaders sample the light grid at
/// `world + normal * 6.0`; the same offset avoids self-occlusion and picks up
/// the light that actually arrives at the surface.
pub const LIGHT_GRID_SAMPLE_OFFSET: f32 = 6.0;

/// The default fraction of splatted radiance added as indirect fill.
///
/// The reference light map is added to the diffuse sum directly. rustblox
/// already shades every light per pixel, so the grid carries the directionless
/// bounce that the direct loop cannot express; the default keeps that fill
/// visible without doubling the direct contribution.
pub const LIGHT_GRID_DEFAULT_BOUNCE: f32 = 0.5;

/// Maximum number of local lights a grid-enabled snapshot carries.
///
/// The froxel index buffer can reference every one of them; the old fallback
/// path still caps its global list separately.
pub const LIGHT_GRID_MAX_LIGHTS: usize = 256;

/// Maximum number of cells one build visits while splatting local lights.
///
/// The grid is sized by the scene, but a light's splat volume grows with the
/// cube of its range. The budget keeps a place with many long-range lights
/// from turning the build into a frame hitch: lights are visited nearest to
/// the camera first and the remaining ones only fill the direct per-pixel
/// list. At the measured 4-stud resolution a million visits cost about 2.6 ms
/// in release; `voxel_size` quarters that.
pub const LIGHT_GRID_SPLAT_BUDGET: usize = 1_000_000;

/// Number of axis directions in the skylight sweep, one pair per axis.
const SKY_DIRECTIONS: usize = 6;

/// Diffuse blur passes over the skylight volume.
const SKY_DIFFUSION_PASSES: usize = 3;

/// Screen tiles along x in the froxel partition.
pub const FROXEL_TILES_X: u32 = 16;

/// Screen tiles along y in the froxel partition.
pub const FROXEL_TILES_Y: u32 = 16;

/// Radial depth slices in the froxel partition.
pub const FROXEL_SLICES: u32 = 16;

/// Near distance of the froxel partition, in studs.
pub const FROXEL_NEAR: f32 = 0.1;

/// Far distance of the froxel partition, in studs.
///
/// The longest local-light reach is 120 studs, so four times that bounds the
/// partition without making the far slices unusably coarse.
pub const FROXEL_FAR: f32 = 512.0;

/// Maximum number of lights listed in one froxel.
pub const FROXEL_MAX_LIGHTS_PER_TILE: u32 = 64;

/// Capacity of the froxel light-index buffer.
pub const FROXEL_MAX_INDICES: usize = 65_536;

/// The number of froxels in a full partition.
pub const FROXEL_COUNT: usize =
    (FROXEL_TILES_X as usize) * (FROXEL_TILES_Y as usize) * (FROXEL_SLICES as usize);

/// How the light grid and froxel clusters are built for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightGridSettings {
    /// Whether the grid and froxel clusters replace the flat path.
    pub enabled: bool,
    /// Voxel size in studs.
    pub voxel_size: f32,
    /// Maximum covered extent per axis in studs.
    pub max_extent: f32,
    /// Fraction of splatted radiance added as indirect fill.
    pub local_light_bounce: f32,
    /// Whether the skylight volume is computed; otherwise skylight is 1.
    pub skylight: bool,
}

impl Default for LightGridSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            voxel_size: LIGHT_GRID_VOXEL_SIZE,
            max_extent: 160.0,
            local_light_bounce: LIGHT_GRID_DEFAULT_BOUNCE,
            skylight: true,
        }
    }
}

impl LightGridSettings {
    /// The values with the documented ranges applied.
    pub fn clamped(self) -> Self {
        let voxel_size = crate::finite_clamp(self.voxel_size, 0.5, 32.0, LIGHT_GRID_VOXEL_SIZE);
        // A window larger than the cell cap could not be covered by the grid,
        // so clamp the extent to what the cap can represent.
        let coverable = LIGHT_GRID_MAX_CELLS_PER_AXIS as f32 * voxel_size;
        Self {
            enabled: self.enabled,
            voxel_size,
            max_extent: crate::finite_clamp(
                self.max_extent,
                voxel_size,
                coverable,
                160.0_f32.clamp(voxel_size, coverable),
            ),
            local_light_bounce: crate::finite_clamp(
                self.local_light_bounce,
                0.0,
                4.0,
                LIGHT_GRID_DEFAULT_BOUNCE,
            ),
            skylight: self.skylight,
        }
    }
}

/// The grid value at a world position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightGridSample {
    /// Directionless local-light radiance splatted at the position.
    pub local_light: Color3,
    /// Sky visibility in `[0, 1]`; `1` is open to the sky.
    pub skylight: f32,
}

impl LightGridSample {
    /// The value outside the grid: no local light and open sky, matching the
    /// reference shaders' out-of-bounds fallback.
    pub const OUTSIDE: Self = Self {
        local_light: Color3::new(0.0, 0.0, 0.0),
        skylight: 1.0,
    };
}

/// A CPU light grid over an axis-aligned world region.
#[derive(Debug, Clone, PartialEq)]
pub struct LightGrid {
    /// World-space minimum corner of cell `(0, 0, 0)`.
    pub origin: Vector3,
    /// Edge length of one cell in studs.
    pub cell_size: f32,
    /// Cell counts along x, y and z.
    pub dimensions: [u32; 3],
    /// Cell values in `x + dimensions.x * (y + dimensions.y * z)` order.
    pub cells: Vec<LightGridSample>,
    /// Fraction of splatted radiance the shader adds as indirect fill.
    pub local_light_bounce: f32,
    /// Distance along the surface normal at which the shader samples.
    pub sample_offset: f32,
}

impl LightGrid {
    /// The total number of cells.
    pub fn cell_count(&self) -> usize {
        self.dimensions[0] as usize * self.dimensions[1] as usize * self.dimensions[2] as usize
    }

    /// The world-space extent of the covered region.
    pub fn extent(&self) -> Vector3 {
        Vector3::new(
            self.dimensions[0] as f32 * self.cell_size,
            self.dimensions[1] as f32 * self.cell_size,
            self.dimensions[2] as f32 * self.cell_size,
        )
    }

    /// The world-space centre of cell `(x, y, z)`.
    pub fn cell_center(&self, x: u32, y: u32, z: u32) -> Vector3 {
        self.origin
            + Vector3::new(
                (x as f32 + 0.5) * self.cell_size,
                (y as f32 + 0.5) * self.cell_size,
                (z as f32 + 0.5) * self.cell_size,
            )
    }

    /// The linear index of cell `(x, y, z)`, or `None` when out of range.
    pub fn index(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        let [dx, dy, dz] = self.dimensions;
        if x < 0 || y < 0 || z < 0 || x as u32 >= dx || y as u32 >= dy || z as u32 >= dz {
            return None;
        }
        Some(x as usize + dx as usize * (y as usize + dy as usize * z as usize))
    }

    /// Trilinearly samples the grid at a world position.
    ///
    /// A position outside the covered region returns [`LightGridSample::OUTSIDE`].
    /// The interpolation is the same trilinear filter the GPU applies to the
    /// uploaded texture, including its clamp at the volume edge.
    pub fn sample(&self, point: Vector3) -> LightGridSample {
        let [dx, dy, dz] = self.dimensions;
        if dx == 0 || dy == 0 || dz == 0 {
            return LightGridSample::OUTSIDE;
        }
        let local = (point - self.origin) / self.cell_size;
        let dims = Vector3::new(dx as f32, dy as f32, dz as f32);
        if !local.x.is_finite() || !local.y.is_finite() || !local.z.is_finite() {
            return LightGridSample::OUTSIDE;
        }
        if local.x < 0.0
            || local.y < 0.0
            || local.z < 0.0
            || local.x > dims.x
            || local.y > dims.y
            || local.z > dims.z
        {
            return LightGridSample::OUTSIDE;
        }
        // Texel centres sit at half-cell offsets; the hardware filter clamps
        // the coordinate at the volume edge.
        let coord = local - Vector3::new(0.5, 0.5, 0.5);
        let base = [
            coord.x.floor() as i32,
            coord.y.floor() as i32,
            coord.z.floor() as i32,
        ];
        let fraction = [
            (coord.x - base[0] as f32).clamp(0.0, 1.0),
            (coord.y - base[1] as f32).clamp(0.0, 1.0),
            (coord.z - base[2] as f32).clamp(0.0, 1.0),
        ];
        let mut local_light = Color3::new(0.0, 0.0, 0.0);
        let mut skylight = 0.0_f32;
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let cx = (base[0] + x).clamp(0, dx as i32 - 1) as u32;
                    let cy = (base[1] + y).clamp(0, dy as i32 - 1) as u32;
                    let cz = (base[2] + z).clamp(0, dz as i32 - 1) as u32;
                    let cell = self.cells
                        [cx as usize + dx as usize * (cy as usize + dy as usize * cz as usize)];
                    let weight = (if x == 0 {
                        1.0 - fraction[0]
                    } else {
                        fraction[0]
                    }) * (if y == 0 {
                        1.0 - fraction[1]
                    } else {
                        fraction[1]
                    }) * (if z == 0 {
                        1.0 - fraction[2]
                    } else {
                        fraction[2]
                    });
                    local_light = Color3::new(
                        local_light.r + cell.local_light.r * weight,
                        local_light.g + cell.local_light.g * weight,
                        local_light.b + cell.local_light.b * weight,
                    );
                    skylight += cell.skylight * weight;
                }
            }
        }
        LightGridSample {
            local_light,
            skylight: skylight.clamp(0.0, 1.0),
        }
    }
}

/// The inputs to one light-grid build.
#[derive(Debug, Clone, Copy)]
pub struct LightGridInput<'a> {
    /// Solid world-space bounds that block sky rays.
    pub occluders: &'a [Bounds],
    /// The region the grid must cover, before the camera window is applied.
    pub region: Option<Bounds>,
    /// Enabled local lights to splat.
    pub lights: &'a [LocalLight],
    /// Attenuation model used for the splat.
    pub attenuation: LightAttenuationMode,
    /// Camera position used to window an oversized region.
    pub camera_position: Vector3,
}

/// Builds the light grid, or `None` when there is nothing to cover.
pub fn build_light_grid(
    settings: LightGridSettings,
    input: LightGridInput<'_>,
) -> Option<LightGrid> {
    let settings = settings.clamped();
    let mut region = input.region;
    for light in input.lights {
        let point = light.position();
        let point = Bounds::new(point, point);
        region = Some(match region {
            Some(bounds) => union(bounds, point),
            None => point,
        });
    }
    let region = region?;
    if !region.min.x.is_finite()
        || !region.min.y.is_finite()
        || !region.min.z.is_finite()
        || !region.max.x.is_finite()
        || !region.max.y.is_finite()
        || !region.max.z.is_finite()
    {
        return None;
    }
    let cell = settings.voxel_size;
    let margin = cell;
    let mut min = region.min - Vector3::new(margin, margin, margin);
    let mut max = region.max + Vector3::new(margin, margin, margin);
    let max_extent = settings.max_extent.max(cell);
    for axis in 0..3 {
        let mut lo = axis_value(min, axis);
        let mut hi = axis_value(max, axis);
        if hi - lo > max_extent {
            let center = axis_value(input.camera_position, axis).clamp(lo, hi);
            lo = (center - max_extent * 0.5).clamp(lo, hi - max_extent);
            hi = lo + max_extent;
            if hi > axis_value(max, axis) {
                hi = axis_value(max, axis);
                lo = hi - max_extent;
            }
        }
        min = with_axis(min, axis, lo);
        max = with_axis(max, axis, hi);
    }
    let size = max - min;
    let dimensions = [
        ((size.x / cell).ceil() as u32).clamp(1, LIGHT_GRID_MAX_CELLS_PER_AXIS),
        ((size.y / cell).ceil() as u32).clamp(1, LIGHT_GRID_MAX_CELLS_PER_AXIS),
        ((size.z / cell).ceil() as u32).clamp(1, LIGHT_GRID_MAX_CELLS_PER_AXIS),
    ];
    let count = dimensions[0] as usize * dimensions[1] as usize * dimensions[2] as usize;
    let mut solid = vec![false; count];
    mark_occluders(&mut solid, dimensions, min, cell, input.occluders);

    let skylight = if settings.skylight {
        compute_skylight(&solid, dimensions)
    } else {
        vec![1.0_f32; count]
    };
    let mut cells = vec![
        LightGridSample {
            local_light: Color3::new(0.0, 0.0, 0.0),
            skylight: 0.0,
        };
        count
    ];
    for (cell_value, sky) in cells.iter_mut().zip(&skylight) {
        cell_value.skylight = if settings.skylight { *sky } else { 1.0 };
    }
    let mut order: Vec<usize> = (0..input.lights.len()).collect();
    order.sort_by(|left, right| {
        let left_distance = (input.lights[*left].position() - input.camera_position).magnitude();
        let right_distance = (input.lights[*right].position() - input.camera_position).magnitude();
        left_distance
            .total_cmp(&right_distance)
            .then_with(|| left.cmp(right))
    });
    splat_lights(
        &mut cells,
        dimensions,
        min,
        cell,
        input.lights,
        &order,
        input.attenuation,
        LIGHT_GRID_SPLAT_BUDGET,
    );
    Some(LightGrid {
        origin: min,
        cell_size: cell,
        dimensions,
        cells,
        local_light_bounce: settings.local_light_bounce,
        sample_offset: LIGHT_GRID_SAMPLE_OFFSET,
    })
}

/// One froxel's slice of the light-index buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FroxelRange {
    /// First index in [`FroxelClusters::indices`].
    pub start: u32,
    /// Number of listed lights.
    pub count: u32,
}

/// Per-view froxel light lists.
#[derive(Debug, Clone, PartialEq)]
pub struct FroxelClusters {
    /// Screen tiles along x.
    pub tiles_x: u32,
    /// Screen tiles along y.
    pub tiles_y: u32,
    /// Radial depth slices.
    pub slices: u32,
    /// Near distance in studs.
    pub near: f32,
    /// Far distance in studs.
    pub far: f32,
    /// Per-froxel starts and counts, in `x + tiles_x * (y + tiles_y * slice)` order.
    pub ranges: Vec<FroxelRange>,
    /// Light indices into the frame's light list.
    pub indices: Vec<u32>,
}

impl FroxelClusters {
    /// The number of froxels.
    pub fn froxel_count(&self) -> usize {
        self.tiles_x as usize * self.tiles_y as usize * self.slices as usize
    }

    /// The froxel a fragment at `pixel` and `world` selects.
    pub fn froxel_index(
        &self,
        pixel: Vector2,
        viewport: Vector2,
        camera_position: Vector3,
        world: Vector3,
    ) -> usize {
        froxel_index(
            pixel,
            viewport,
            camera_position,
            world,
            self.tiles_x,
            self.tiles_y,
            self.slices,
            self.near,
            self.far,
        )
    }

    /// The lights listed for one froxel.
    pub fn lights(&self, froxel: usize) -> &[u32] {
        let Some(range) = self.ranges.get(froxel) else {
            return &[];
        };
        let start = range.start as usize;
        let end = start
            .saturating_add(range.count as usize)
            .min(self.indices.len());
        self.indices.get(start..end).unwrap_or(&[])
    }
}

/// The froxel index selected by one fragment, mirroring the shader.
#[allow(clippy::too_many_arguments)]
pub fn froxel_index(
    pixel: Vector2,
    viewport: Vector2,
    camera_position: Vector3,
    world: Vector3,
    tiles_x: u32,
    tiles_y: u32,
    slices: u32,
    near: f32,
    far: f32,
) -> usize {
    let tiles_x = tiles_x.max(1);
    let tiles_y = tiles_y.max(1);
    let slices = slices.max(1);
    let width = viewport.x.max(1.0);
    let height = viewport.y.max(1.0);
    let tile_x = ((pixel.x / width) * tiles_x as f32).floor() as i32;
    let tile_y = ((pixel.y / height) * tiles_y as f32).floor() as i32;
    let tile_x = tile_x.clamp(0, tiles_x as i32 - 1) as u32;
    let tile_y = tile_y.clamp(0, tiles_y as i32 - 1) as u32;
    let distance = (world - camera_position).magnitude().max(near);
    let ratio = (far / near).max(1.0 + 1.0e-6);
    let slice = ((distance / near).ln() / ratio.ln() * slices as f32).floor() as i32;
    let slice = slice.clamp(0, slices as i32 - 1) as u32;
    (tile_x + tiles_x * (tile_y + tiles_y * slice)) as usize
}

/// Builds the per-froxel light lists for one camera and light set.
pub fn build_froxel_clusters(camera: &Camera, lights: &[LocalLight]) -> FroxelClusters {
    let projection = camera.projection();
    let position = camera.render_cframe().position();
    struct Candidate {
        light: u32,
        tile_min: (u32, u32),
        tile_max: (u32, u32),
        slice_min: u32,
        slice_max: u32,
    }
    let mut candidates = Vec::new();
    for (light_index, light) in lights.iter().enumerate() {
        if !light.enabled || light.brightness_value() <= 0.0 || light.range_value() <= 0.0 {
            continue;
        }
        let radius = light_reach(light);
        let center = light.position();
        let mut bounds = Bounds::from_center_size(
            center,
            Vector3::new(radius * 2.0, radius * 2.0, radius * 2.0),
        );
        bounds.min = bounds.min - Vector3::new(0.001, 0.001, 0.001);
        bounds.max = bounds.max + Vector3::new(0.001, 0.001, 0.001);
        let (tile_min, tile_max) = projected_tile_range(camera, projection, bounds);
        let distance = (center - position).magnitude();
        let low = (distance - radius).max(0.0);
        let high = (distance + radius).min(FROXEL_FAR);
        if low > FROXEL_FAR || high < 0.0 {
            continue;
        }
        candidates.push(Candidate {
            light: light_index as u32,
            tile_min,
            tile_max,
            slice_min: radial_slice(low),
            slice_max: radial_slice(high),
        });
    }
    // Count first: indices are appended per candidate, so a froxel's slice of
    // the buffer is only contiguous after the counts are known.
    let mut counts = vec![0_u32; FROXEL_COUNT];
    let mut total = 0_usize;
    for candidate in &candidates {
        for slice in candidate.slice_min..=candidate.slice_max {
            for tile_y in candidate.tile_min.1..=candidate.tile_max.1 {
                for tile_x in candidate.tile_min.0..=candidate.tile_max.0 {
                    let froxel =
                        (tile_x + FROXEL_TILES_X * (tile_y + FROXEL_TILES_Y * slice)) as usize;
                    if counts[froxel] >= FROXEL_MAX_LIGHTS_PER_TILE || total >= FROXEL_MAX_INDICES {
                        continue;
                    }
                    counts[froxel] += 1;
                    total += 1;
                }
            }
        }
    }
    let mut ranges = vec![FroxelRange::default(); FROXEL_COUNT];
    let mut cursor = 0_u32;
    for (range, count) in ranges.iter_mut().zip(&counts) {
        range.start = cursor;
        range.count = *count;
        cursor += count;
    }
    let mut indices = vec![0_u32; total];
    let mut filled = vec![0_u32; FROXEL_COUNT];
    for candidate in &candidates {
        for slice in candidate.slice_min..=candidate.slice_max {
            for tile_y in candidate.tile_min.1..=candidate.tile_max.1 {
                for tile_x in candidate.tile_min.0..=candidate.tile_max.0 {
                    let froxel =
                        (tile_x + FROXEL_TILES_X * (tile_y + FROXEL_TILES_Y * slice)) as usize;
                    if filled[froxel] >= counts[froxel] {
                        continue;
                    }
                    let slot = ranges[froxel].start as usize + filled[froxel] as usize;
                    if let Some(index) = indices.get_mut(slot) {
                        *index = candidate.light;
                    }
                    filled[froxel] += 1;
                }
            }
        }
    }
    FroxelClusters {
        tiles_x: FROXEL_TILES_X,
        tiles_y: FROXEL_TILES_Y,
        slices: FROXEL_SLICES,
        near: FROXEL_NEAR,
        far: FROXEL_FAR,
        ranges,
        indices,
    }
}

/// The maximum world radius a light can influence, in studs.
fn light_reach(light: &LocalLight) -> f32 {
    let mut radius = light.range_value();
    if light.kind == crate::local_light::LocalLightKind::SurfacePart {
        let size = light.parent_size;
        radius += size.x.max(size.y).max(size.z).max(0.0) * 0.5;
    }
    radius.max(0.001)
}

/// The tile rectangle a world-space box covers, clamped to the froxel grid.
fn projected_tile_range(
    camera: &Camera,
    projection: Projection,
    bounds: Bounds,
) -> ((u32, u32), (u32, u32)) {
    let mut minimum = (f32::INFINITY, f32::INFINITY);
    let mut maximum = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut full = false;
    for corner in bounds.corners() {
        let view = camera.world_to_view_space(corner);
        let depth = view.z;
        if !depth.is_finite() || depth <= FROXEL_NEAR {
            full = true;
            break;
        }
        let (ndc_x, ndc_y) = if projection.perspective {
            let tan_v = (projection.tan_v as f32).max(1.0e-6);
            let tan_h = (projection.tan_h as f32).max(1.0e-6);
            (view.x / (depth * tan_h), view.y / (depth * tan_v))
        } else {
            let half_w = (projection.half_w as f32).max(1.0e-6);
            let half_h = (projection.half_h as f32).max(1.0e-6);
            (view.x / half_w, view.y / half_h)
        };
        if !ndc_x.is_finite() || !ndc_y.is_finite() {
            full = true;
            break;
        }
        let screen_x = ndc_x * 0.5 + 0.5;
        let screen_y = 0.5 - ndc_y * 0.5;
        minimum.0 = minimum.0.min(screen_x);
        minimum.1 = minimum.1.min(screen_y);
        maximum.0 = maximum.0.max(screen_x);
        maximum.1 = maximum.1.max(screen_y);
    }
    if full {
        return ((0, 0), (FROXEL_TILES_X - 1, FROXEL_TILES_Y - 1));
    }
    let tile = |value: f32, tiles: u32, extend_min: bool| -> u32 {
        let scaled = value * tiles as f32;
        let index = if extend_min {
            scaled.floor()
        } else {
            scaled.ceil() - 1.0
        };
        (index as i32).clamp(0, tiles as i32 - 1) as u32
    };
    (
        (
            tile(minimum.0, FROXEL_TILES_X, true),
            tile(minimum.1, FROXEL_TILES_Y, true),
        ),
        (
            tile(maximum.0, FROXEL_TILES_X, false),
            tile(maximum.1, FROXEL_TILES_Y, false),
        ),
    )
}

/// The radial froxel slice containing `distance`.
fn radial_slice(distance: f32) -> u32 {
    let distance = distance.max(FROXEL_NEAR);
    let ratio = (FROXEL_FAR / FROXEL_NEAR).ln();
    let slice = (distance / FROXEL_NEAR).ln() / ratio * FROXEL_SLICES as f32;
    (slice.floor() as i32).clamp(0, FROXEL_SLICES as i32 - 1) as u32
}

fn union(left: Bounds, right: Bounds) -> Bounds {
    Bounds::new(left.min.min(right.min), left.max.max(right.max))
}

fn axis_value(vector: Vector3, axis: usize) -> f32 {
    match axis {
        0 => vector.x,
        1 => vector.y,
        _ => vector.z,
    }
}

fn with_axis(vector: Vector3, axis: usize, value: f32) -> Vector3 {
    match axis {
        0 => Vector3::new(value, vector.y, vector.z),
        1 => Vector3::new(vector.x, value, vector.z),
        _ => Vector3::new(vector.x, vector.y, value),
    }
}

/// Marks every cell whose box overlaps an occluder.
fn mark_occluders(
    solid: &mut [bool],
    dimensions: [u32; 3],
    origin: Vector3,
    cell: f32,
    occluders: &[Bounds],
) {
    for bounds in occluders {
        if !bounds.min.x.is_finite()
            || !bounds.min.y.is_finite()
            || !bounds.min.z.is_finite()
            || !bounds.max.x.is_finite()
            || !bounds.max.y.is_finite()
            || !bounds.max.z.is_finite()
        {
            continue;
        }
        let low = (bounds.min - origin) / cell;
        let high = (bounds.max - origin) / cell;
        let lo = [
            low.x.floor() as i64,
            low.y.floor() as i64,
            low.z.floor() as i64,
        ];
        let hi = [
            high.x.ceil() as i64 - 1,
            high.y.ceil() as i64 - 1,
            high.z.ceil() as i64 - 1,
        ];
        for z in lo[2].max(0)..=hi[2].min(dimensions[2] as i64 - 1) {
            for y in lo[1].max(0)..=hi[1].min(dimensions[1] as i64 - 1) {
                for x in lo[0].max(0)..=hi[0].min(dimensions[0] as i64 - 1) {
                    let index = x as usize
                        + dimensions[0] as usize
                            * (y as usize + dimensions[1] as usize * z as usize);
                    solid[index] = true;
                }
            }
        }
    }
}

fn cell_index(dimensions: [u32; 3], x: usize, y: usize, z: usize) -> usize {
    x + dimensions[0] as usize * (y + dimensions[1] as usize * z)
}

/// Computes the skylight volume: six axis sweeps plus diffuse passes.
fn compute_skylight(solid: &[bool], dimensions: [u32; 3]) -> Vec<f32> {
    let [dx, dy, dz] = dimensions.map(|value| value as usize);
    let count = dx * dy * dz;
    let mut directions = vec![[1.0_f32; SKY_DIRECTIONS]; count];
    // Each direction is one axis and one sign. The sweep starts at the grid
    // boundary, which is treated as open sky, and follows each axis through
    // empty cells; a solid cell resets the visibility to zero.
    for (axis, pair) in [[0_usize, 1_usize], [2, 3], [4, 5]].into_iter().enumerate() {
        for (sign, direction) in pair.into_iter().enumerate() {
            sweep_axis(
                solid,
                &mut directions,
                dimensions,
                axis,
                sign == 0,
                direction,
            );
        }
    }
    let mut sky = vec![0.0_f32; count];
    for (x, y, z) in cells(dimensions) {
        let index = cell_index(dimensions, x, y, z);
        // The six axis sweeps sample the hemisphere very coarsely. Taking the
        // strongest open axis approximates the largest open solid angle; a
        // mean would dilute a single window by the five blocked axes and make
        // an indoor opening almost invisible.
        let value = directions[index].iter().copied().fold(0.0_f32, f32::max);
        sky[index] = if solid[index] { 0.0 } else { value };
    }
    let mut scratch = sky.clone();
    for _ in 0..SKY_DIFFUSION_PASSES {
        for (x, y, z) in cells(dimensions) {
            let index = cell_index(dimensions, x, y, z);
            if solid[index] {
                scratch[index] = 0.0;
                continue;
            }
            let mut sum = sky[index] * 2.0;
            let mut weight = 2.0;
            for (axis, offset) in [(0_usize, -1_i32), (0, 1), (1, -1), (1, 1), (2, -1), (2, 1)] {
                weight += 1.0;
                let coordinates = [x as i32, y as i32, z as i32];
                let mut next = coordinates;
                next[axis] += offset;
                if next[0] < 0
                    || next[1] < 0
                    || next[2] < 0
                    || next[0] >= dx as i32
                    || next[1] >= dy as i32
                    || next[2] >= dz as i32
                {
                    // Beyond the grid is open sky.
                    sum += 1.0;
                } else {
                    let next_index = cell_index(
                        dimensions,
                        next[0] as usize,
                        next[1] as usize,
                        next[2] as usize,
                    );
                    if !solid[next_index] {
                        sum += sky[next_index];
                    }
                }
            }
            scratch[index] = sum / weight;
        }
        std::mem::swap(&mut sky, &mut scratch);
    }
    for value in &mut sky {
        *value = value.clamp(0.0, 1.0);
    }
    sky
}

#[allow(clippy::too_many_arguments)]
fn sweep_axis(
    solid: &[bool],
    directions: &mut [[f32; SKY_DIRECTIONS]],
    dimensions: [u32; 3],
    axis: usize,
    positive: bool,
    direction: usize,
) {
    let [dx, dy, dz] = dimensions.map(|value| value as usize);
    let length = [dx, dy, dz][axis];
    for outer in 0..[dy, dx, dx][axis] {
        for inner in 0..[dz, dz, dy][axis] {
            let (fixed_a, fixed_b) = (outer, inner);
            let mut next = 1.0_f32;
            for step in 0..length {
                // Start at the boundary the direction points away from, so
                // `next` is always the value of the cell further along.
                let along = if positive { length - 1 - step } else { step };
                let index = match axis {
                    0 => (along, fixed_a, fixed_b),
                    1 => (fixed_a, along, fixed_b),
                    _ => (fixed_a, fixed_b, along),
                };
                let linear = cell_index(dimensions, index.0, index.1, index.2);
                let value = if solid[linear] { 0.0 } else { next };
                directions[linear][direction] = value;
                next = value;
            }
        }
    }
}

/// Calls `callback` for every cell in `x`-fastest order.
fn cells(dimensions: [u32; 3]) -> impl Iterator<Item = (usize, usize, usize)> {
    let [dx, dy, dz] = dimensions.map(|value| value as usize);
    (0..dz).flat_map(move |z| (0..dy).flat_map(move |y| (0..dx).map(move |x| (x, y, z))))
}

/// Adds every light's contribution to the cells it reaches.
///
/// The splat is the hot path of the build. It evaluates the same attenuation
/// and cone formulas as [`LocalLight::contribution`] from squared distances,
/// without constructing a `LightContribution` or re-deriving the light axis
/// per cell. `SurfaceLight` uses the face-centre approximation at this
/// resolution.
#[allow(clippy::too_many_arguments)]
fn splat_lights(
    cells: &mut [LightGridSample],
    dimensions: [u32; 3],
    origin: Vector3,
    cell_size: f32,
    lights: &[LocalLight],
    order: &[usize],
    attenuation: LightAttenuationMode,
    budget: usize,
) {
    let [dx, dy, dz] = dimensions;
    let mut visited = 0_usize;
    for &light_index in order {
        let Some(light) = lights.get(light_index) else {
            continue;
        };
        if !light.enabled || light.brightness_value() <= 0.0 || light.range_value() <= 0.0 {
            continue;
        }
        let position = light.position();
        let axis = light.axis();
        let color = color_scale(light.color, light.brightness_value());
        let range = light.range_value();
        let range2 = range * range;
        let angle = clamp_cone_angle(light.angle_value());
        let (cos_alpha, cos_beta) = cone_cosines(angle);
        let uses_cone = light.kind != crate::local_light::LocalLightKind::Point;
        let radius = light_reach(light);
        let low = (position - Vector3::new(radius, radius, radius) - origin) / cell_size;
        let high = (position + Vector3::new(radius, radius, radius) - origin) / cell_size;
        let lo = [
            low.x.floor() as i64,
            low.y.floor() as i64,
            low.z.floor() as i64,
        ];
        let hi = [
            high.x.ceil() as i64,
            high.y.ceil() as i64,
            high.z.ceil() as i64,
        ];
        let cells_x = (hi[0].min(dx as i64 - 1) - lo[0].max(0) + 1).max(0) as usize;
        let cells_y = (hi[1].min(dy as i64 - 1) - lo[1].max(0) + 1).max(0) as usize;
        let cells_z = (hi[2].min(dz as i64 - 1) - lo[2].max(0) + 1).max(0) as usize;
        let volume = cells_x.saturating_mul(cells_y).saturating_mul(cells_z);
        if visited > 0 && visited.saturating_add(volume) > budget {
            break;
        }
        visited = visited.saturating_add(volume);
        for z in lo[2].max(0)..=hi[2].min(dz as i64 - 1) {
            for y in lo[1].max(0)..=hi[1].min(dy as i64 - 1) {
                for x in lo[0].max(0)..=hi[0].min(dx as i64 - 1) {
                    let index = x as usize + dx as usize * (y as usize + dy as usize * z as usize);
                    let point = origin
                        + Vector3::new(
                            (x as f32 + 0.5) * cell_size,
                            (y as f32 + 0.5) * cell_size,
                            (z as f32 + 0.5) * cell_size,
                        );
                    let offset = point - position;
                    let distance2 = offset.dot(offset);
                    if distance2 >= range2 {
                        continue;
                    }
                    let falloff = match attenuation {
                        LightAttenuationMode::Legacy => {
                            let value = 1.0 - distance2 / range2;
                            value * value
                        }
                        LightAttenuationMode::Realistic => {
                            if distance2 <= 0.0 {
                                1.0
                            } else {
                                let ratio = distance2 / range2;
                                let value = 1.0 - ratio * ratio;
                                value * value / distance2.max(1.0)
                            }
                        }
                    };
                    let mut factor = falloff;
                    if uses_cone && distance2 > 0.0 {
                        factor *=
                            cone_cos(offset.dot(axis) / distance2.sqrt(), cos_alpha, cos_beta);
                    }
                    if factor <= 0.0 {
                        continue;
                    }
                    // The grid stores the raw radiance; the shader applies the
                    // indirect bounce gain so the knob stays a uniform.
                    cells[index].local_light =
                        color_add(cells[index].local_light, color_scale(color, factor));
                }
            }
        }
    }
}

/// The clamped cone angle, matching [`crate::local_light::spot_cone`].
fn clamp_cone_angle(angle: f32) -> f32 {
    crate::finite_clamp(angle, 0.0, 180.0, 0.0).max(1.0)
}

/// The smoothstep cone factor from a precomputed cosine.
fn cone_cos(cos_theta: f32, cos_alpha: f32, cos_beta: f32) -> f32 {
    let denominator = cos_beta - cos_alpha;
    if denominator <= f32::EPSILON {
        return if cos_theta >= cos_alpha { 1.0 } else { 0.0 };
    }
    let t = ((cos_theta - cos_alpha) / denominator).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The `(cos alpha, cos beta)` pair for a full cone angle in degrees.
fn cone_cosines(angle_degrees: f32) -> (f32, f32) {
    let alpha = (angle_degrees * 0.5).to_radians();
    let beta = (alpha - 5.0_f32.to_radians()).max(0.0);
    (alpha.cos(), beta.cos())
}

/// Convenience wrapper: build both the grid and the clusters for a snapshot.
///
/// Returns the grid only when it could be built; the clusters follow the
/// camera independently of scene geometry.
pub fn build_lighting_volumes(
    settings: LightGridSettings,
    camera: &Camera,
    occluders: &[Bounds],
    region: Option<Bounds>,
    lights: &[LocalLight],
    attenuation: LightAttenuationMode,
) -> (Option<Arc<LightGrid>>, Option<Arc<FroxelClusters>>) {
    let settings = settings.clamped();
    if !settings.enabled {
        return (None, None);
    }
    let grid = build_light_grid(
        settings,
        LightGridInput {
            occluders,
            region,
            lights,
            attenuation,
            camera_position: camera.render_cframe().position(),
        },
    )
    .map(Arc::new);
    let clusters = Arc::new(build_froxel_clusters(camera, lights));
    (grid, Some(clusters))
}

#[cfg(test)]
mod tests {
    use super::{
        FROXEL_FAR, FROXEL_NEAR, FROXEL_SLICES, FROXEL_TILES_X, FROXEL_TILES_Y, LightGridInput,
        LightGridSample, LightGridSettings, build_froxel_clusters, build_light_grid, froxel_index,
    };
    use crate::camera::Camera;
    use crate::lighting::LightAttenuationMode;
    use crate::local_light::{LocalLight, LocalLightKind};
    use crate::mesh::Bounds;
    use rbx_math::{CFrame, Color3, Vector2, Vector3};

    fn point_light(position: Vector3, color: Color3, range: f32) -> LocalLight {
        LocalLight {
            kind: LocalLightKind::Point,
            enabled: true,
            brightness: 1.0,
            color,
            range,
            shadows: false,
            cframe: CFrame::from_position(position),
            ..LocalLight::default()
        }
    }

    fn room() -> Vec<Bounds> {
        // A 48 × 24 × 48-stud room centred on the origin with a 12-stud gap
        // in the +X wall and a ceiling.
        let half = Vector3::new(24.0, 12.0, 24.0);
        let thickness = 1.0;
        let walls = vec![
            // Floor and ceiling.
            Bounds::new(
                Vector3::new(-half.x, -half.y - thickness, -half.z),
                Vector3::new(half.x, -half.y, half.z),
            ),
            Bounds::new(
                Vector3::new(-half.x, half.y, -half.z),
                Vector3::new(half.x, half.y + thickness, half.z),
            ),
            // -X wall.
            Bounds::new(
                Vector3::new(-half.x - thickness, -half.y, -half.z),
                Vector3::new(-half.x, half.y, half.z),
            ),
            // +Z and -Z walls.
            Bounds::new(
                Vector3::new(-half.x - thickness, -half.y, -half.z - thickness),
                Vector3::new(half.x + thickness, half.y, -half.z),
            ),
            Bounds::new(
                Vector3::new(-half.x - thickness, -half.y, half.z),
                Vector3::new(half.x + thickness, half.y, half.z + thickness),
            ),
            // +X wall with a window opening between y = -2 and y = 4 and
            // z = -6 and z = 6: a lower band, an upper band and two side posts.
            Bounds::new(
                Vector3::new(half.x, -half.y, -half.z),
                Vector3::new(half.x + thickness, -2.0, half.z),
            ),
            Bounds::new(
                Vector3::new(half.x, 4.0, -half.z),
                Vector3::new(half.x + thickness, half.y, half.z),
            ),
            Bounds::new(
                Vector3::new(half.x, -2.0, -half.z),
                Vector3::new(half.x + thickness, 4.0, -6.0),
            ),
            Bounds::new(
                Vector3::new(half.x, -2.0, 6.0),
                Vector3::new(half.x + thickness, 4.0, half.z),
            ),
        ];
        walls
    }

    fn room_region() -> Bounds {
        Bounds::new(
            Vector3::new(-25.0, -13.0, -25.0),
            Vector3::new(25.0, 13.0, 25.0),
        )
    }

    fn settings() -> LightGridSettings {
        LightGridSettings {
            enabled: true,
            voxel_size: 4.0,
            max_extent: 160.0,
            local_light_bounce: 1.0,
            skylight: true,
        }
    }

    #[test]
    fn point_light_splat_bleeds_colour() {
        let light = point_light(
            Vector3::new(0.0, 0.0, 0.0),
            Color3::new(1.0, 0.0, 0.0),
            24.0,
        );
        let grid = build_light_grid(
            settings(),
            LightGridInput {
                occluders: &room(),
                region: Some(room_region()),
                lights: &[light],
                attenuation: LightAttenuationMode::Legacy,
                camera_position: Vector3::ZERO,
            },
        )
        .expect("the room covers a grid");
        // A ceiling sample one cell below the ceiling gets red fill.
        let sample = grid.sample(Vector3::new(0.0, 10.0, 0.0));
        assert!(
            sample.local_light.r > sample.local_light.g + 0.1,
            "red light must dominate the ceiling fill: {sample:?}"
        );
        assert!(
            sample.local_light.r > 0.3,
            "the fill must be visible: {sample:?}"
        );
        // Far outside the light range there is no fill.
        let dark = grid.sample(Vector3::new(20.0, 10.0, 20.0));
        assert!(dark.local_light.r < 0.05, "outside the range: {dark:?}");
    }

    #[test]
    fn splat_matches_the_light_contribution() {
        use crate::local_light::LocalLightKind;
        let point = point_light(
            Vector3::new(3.0, 4.0, -5.0),
            Color3::new(0.8, 0.3, 0.1),
            22.0,
        );
        let spot = LocalLight {
            kind: LocalLightKind::Spot,
            brightness: 2.0,
            angle: 60.0,
            cframe: CFrame::angles(0.0, 0.4, 0.0),
            range: 18.0,
            ..point_light(
                Vector3::new(-4.0, 2.0, 3.0),
                Color3::new(0.2, 0.9, 0.4),
                18.0,
            )
        };
        let grid = build_light_grid(
            settings(),
            LightGridInput {
                occluders: &[],
                region: Some(Bounds::new(
                    Vector3::new(-20.0, -20.0, -20.0),
                    Vector3::new(20.0, 20.0, 20.0),
                )),
                lights: &[point, spot],
                attenuation: LightAttenuationMode::Legacy,
                camera_position: Vector3::ZERO,
            },
        )
        .expect("a region builds a grid");
        let mut compared = 0;
        for z in 0..grid.dimensions[2] {
            for y in 0..grid.dimensions[1] {
                for x in 0..grid.dimensions[0] {
                    let point_position = grid.cell_center(x, y, z);
                    let expected = point
                        .contribution(LightAttenuationMode::Legacy, point_position, 0)
                        .radiance;
                    let expected = crate::color_add(
                        expected,
                        spot.contribution(LightAttenuationMode::Legacy, point_position, 0)
                            .radiance,
                    );
                    let actual = grid.sample(point_position).local_light;
                    for (left, right) in [
                        (expected.r, actual.r),
                        (expected.g, actual.g),
                        (expected.b, actual.b),
                    ] {
                        assert!(
                            (left - right).abs() <= 1.0e-5,
                            "cell ({x},{y},{z}) expected {expected:?} got {actual:?}"
                        );
                    }
                    compared += 1;
                }
            }
        }
        assert!(compared > 0);
    }

    #[test]
    fn splat_budget_splats_the_nearest_light_only() {
        use super::{LightGridSample, splat_lights};
        let near = point_light(Vector3::new(4.0, 0.0, 4.0), Color3::new(1.0, 0.0, 0.0), 8.0);
        let far = point_light(
            Vector3::new(28.0, 0.0, 28.0),
            Color3::new(0.0, 1.0, 0.0),
            8.0,
        );
        let dimensions = [8, 1, 8];
        let mut cells = vec![
            LightGridSample {
                local_light: Color3::new(0.0, 0.0, 0.0),
                skylight: 1.0,
            };
            (dimensions[0] * dimensions[1] * dimensions[2]) as usize
        ];
        splat_lights(
            &mut cells,
            dimensions,
            Vector3::ZERO,
            4.0,
            &[near, far],
            &[0, 1],
            LightAttenuationMode::Legacy,
            1,
        );
        let stride = dimensions[0] as usize;
        let near_cell = cells[stride + 1];
        let far_cell = cells[stride * 7 + 7];
        assert!(near_cell.local_light.r > 0.0, "nearest light is splatted");
        assert_eq!(far_cell.local_light, Color3::new(0.0, 0.0, 0.0));
    }

    #[test]
    fn skylight_gradient_follows_the_window() {
        let grid = build_light_grid(
            settings(),
            LightGridInput {
                occluders: &room(),
                region: Some(room_region()),
                lights: &[],
                attenuation: LightAttenuationMode::Legacy,
                camera_position: Vector3::ZERO,
            },
        )
        .expect("the room covers a grid");
        let near = grid.sample(Vector3::new(20.0, 1.0, 0.0));
        let far = grid.sample(Vector3::new(20.0, 1.0, 20.0));
        let corner = grid.sample(Vector3::new(-18.0, 1.0, 20.0));
        assert!(
            near.skylight > far.skylight + 0.05,
            "the window column must be brighter: near {near:?} far {far:?}"
        );
        assert!(
            near.skylight > corner.skylight + 0.05,
            "the deep corner must be darker: near {near:?} corner {corner:?}"
        );
        assert!(near.skylight > 0.3, "the opening must admit sky: {near:?}");
    }

    #[test]
    fn open_air_is_fully_sky_lit() {
        let grid = build_light_grid(
            settings(),
            LightGridInput {
                occluders: &[],
                region: Some(Bounds::new(
                    Vector3::new(-20.0, -20.0, -20.0),
                    Vector3::new(20.0, 20.0, 20.0),
                )),
                lights: &[],
                attenuation: LightAttenuationMode::Legacy,
                camera_position: Vector3::ZERO,
            },
        )
        .expect("a region builds a grid");
        let sample = grid.sample(Vector3::ZERO);
        assert!(sample.skylight > 0.99, "open air sees the sky: {sample:?}");
        assert_eq!(sample.local_light, Color3::new(0.0, 0.0, 0.0));
    }

    #[test]
    fn outside_the_grid_is_the_documented_fallback() {
        let grid = build_light_grid(
            settings(),
            LightGridInput {
                occluders: &[],
                region: Some(Bounds::new(
                    Vector3::new(-4.0, -4.0, -4.0),
                    Vector3::new(4.0, 4.0, 4.0),
                )),
                lights: &[],
                attenuation: LightAttenuationMode::Legacy,
                camera_position: Vector3::ZERO,
            },
        )
        .expect("a region builds a grid");
        assert_eq!(
            grid.sample(Vector3::new(100.0, 0.0, 0.0)),
            LightGridSample::OUTSIDE
        );
    }

    #[test]
    fn froxel_lists_keep_every_reachable_light() {
        let camera = Camera {
            cframe: CFrame::look_at(Vector3::ZERO, -Vector3::Z_AXIS),
            ..Camera::with_viewport(Vector2::new(640.0, 480.0))
        };
        let lights: Vec<LocalLight> = (0..9)
            .map(|index| {
                let angle = index as f32 / 9.0 * std::f32::consts::TAU;
                let offset = Vector3::new(angle.cos() * 6.0, angle.sin() * 3.0, 0.0);
                point_light(
                    Vector3::new(0.0, 0.0, -20.0) + offset,
                    Color3::new(1.0, 1.0, 1.0),
                    12.0,
                )
            })
            .collect();
        let clusters = build_froxel_clusters(&camera, &lights);
        // A fragment at the centre of the view, 20 studs out, must list every
        // light whose reach covers it. All nine lights are within 9 studs of
        // that point.
        let world = Vector3::new(0.0, 0.0, -20.0);
        let index = clusters.froxel_index(
            Vector2::new(320.0, 240.0),
            Vector2::new(640.0, 480.0),
            Vector3::ZERO,
            world,
        );
        let listed = clusters.lights(index);
        for light_index in 0..9_u32 {
            assert!(
                listed.contains(&light_index),
                "light {light_index} missing from the froxel list: {listed:?}"
            );
        }
    }

    #[test]
    fn froxel_index_matches_the_expected_tiles_and_slices() {
        assert_eq!(
            froxel_index(
                Vector2::new(0.0, 0.0),
                Vector2::new(640.0, 480.0),
                Vector3::ZERO,
                Vector3::new(0.0, 0.0, -0.05),
                FROXEL_TILES_X,
                FROXEL_TILES_Y,
                FROXEL_SLICES,
                FROXEL_NEAR,
                FROXEL_FAR,
            ),
            0
        );
        assert_eq!(
            froxel_index(
                Vector2::new(639.0, 479.0),
                Vector2::new(640.0, 480.0),
                Vector3::ZERO,
                Vector3::new(0.0, 0.0, -FROXEL_FAR * 2.0),
                FROXEL_TILES_X,
                FROXEL_TILES_Y,
                FROXEL_SLICES,
                FROXEL_NEAR,
                FROXEL_FAR,
            ),
            (FROXEL_TILES_X * FROXEL_TILES_Y * FROXEL_SLICES - 1) as usize
        );
    }
}
