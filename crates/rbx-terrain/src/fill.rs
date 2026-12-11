//! The five fill primitives and their cell-centre membership predicates.

use rbx_math::{CFrame, Region3, Vector3};

use crate::error::TerrainError;
use crate::grid::{CELL_SIZE, SparseGrid};
use crate::material::Material;
use crate::range::fill_cell_range;
use crate::terrain::Terrain;
use crate::voxel::Voxel;

impl Terrain {
    /// Fills every cell whose centre lies in the oriented box.
    ///
    /// The membership test is `-size/2 <= q < size/2` on every local axis,
    /// where `q` is the cell centre in `cframe`'s object space.
    pub fn fill_block(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        material: Material,
    ) -> Result<(), TerrainError> {
        validate_cframe(cframe)?;
        validate_size(size)?;
        let half = size * 0.5;
        let origin = cframe.position();
        let mut minimum = Vector3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut maximum = Vector3::new(f32::MIN, f32::MIN, f32::MIN);
        for x in [-half.x, half.x] {
            for y in [-half.y, half.y] {
                for z in [-half.z, half.z] {
                    let point = origin + cframe.vector_to_world_space(Vector3::new(x, y, z));
                    minimum = minimum.min(point);
                    maximum = maximum.max(point);
                }
            }
        }
        self.fill_shape(minimum, maximum, material, |point| {
            let q = cframe.point_to_object_space(point);
            q.x >= -half.x
                && q.x < half.x
                && q.y >= -half.y
                && q.y < half.y
                && q.z >= -half.z
                && q.z < half.z
        })
    }

    /// Fills every cell whose centre is strictly closer than `radius` to
    /// `center`.
    pub fn fill_ball(
        &mut self,
        center: Vector3,
        radius: f32,
        material: Material,
    ) -> Result<(), TerrainError> {
        validate_point(center, "center")?;
        if !radius.is_finite() {
            return Err(TerrainError::NonFinite("radius"));
        }
        if radius <= 0.0 {
            return Err(TerrainError::NonPositive("radius"));
        }
        let extent = Vector3::new(radius, radius, radius);
        let radius_squared = radius * radius;
        self.fill_shape(center - extent, center + extent, material, |point| {
            let offset = point - center;
            offset.dot(offset) < radius_squared
        })
    }

    /// Fills every cell whose centre lies in the cylinder.
    ///
    /// The axis is `cframe`'s local Y axis; the membership test is
    /// `-height/2 <= q.Y < height/2` and `q.X² + q.Z² < radius²`.
    pub fn fill_cylinder(
        &mut self,
        cframe: CFrame,
        height: f32,
        radius: f32,
        material: Material,
    ) -> Result<(), TerrainError> {
        validate_cframe(cframe)?;
        validate_positive(height, "height")?;
        validate_positive(radius, "radius")?;
        let origin = cframe.position();
        let axis = cframe.up_vector();
        let half_height = height * 0.5;
        let radius_squared = radius * radius;
        let origin = [origin.x, origin.y, origin.z];
        let axis = [axis.x, axis.y, axis.z];
        let mut low = [0.0_f32; 3];
        let mut high = [0.0_f32; 3];
        for component in 0..3 {
            let direction = axis[component];
            let half_extent = half_height * direction.abs()
                + radius * (1.0 - direction * direction).max(0.0).sqrt();
            low[component] = origin[component] - half_extent;
            high[component] = origin[component] + half_extent;
        }
        let minimum = Vector3::new(low[0], low[1], low[2]);
        let maximum = Vector3::new(high[0], high[1], high[2]);
        self.fill_shape(minimum, maximum, material, |point| {
            let q = cframe.point_to_object_space(point);
            q.y >= -half_height && q.y < half_height && q.x * q.x + q.z * q.z < radius_squared
        })
    }

    /// Fills the canonical wedge: a box whose top runs from local `-Z` up to
    /// the sloped face at local `+Z`.
    ///
    /// The membership test is the box interval on X and Z, plus the Y
    /// interval `-size.Y/2 <= q.Y < size.Y * q.Z / size.Z`.
    pub fn fill_wedge(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        material: Material,
    ) -> Result<(), TerrainError> {
        validate_cframe(cframe)?;
        validate_size(size)?;
        let half = size * 0.5;
        let origin = cframe.position();
        let mut minimum = Vector3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut maximum = Vector3::new(f32::MIN, f32::MIN, f32::MIN);
        let vertices = [
            (-half.x, -half.y, -half.z),
            (half.x, -half.y, -half.z),
            (-half.x, -half.y, half.z),
            (half.x, -half.y, half.z),
            (-half.x, half.y, half.z),
            (half.x, half.y, half.z),
        ];
        for (x, y, z) in vertices {
            let point = origin + cframe.vector_to_world_space(Vector3::new(x, y, z));
            minimum = minimum.min(point);
            maximum = maximum.max(point);
        }
        let half_x = half.x;
        let half_y = half.y;
        let half_z = half.z;
        self.fill_shape(minimum, maximum, material, |point| {
            let q = cframe.point_to_object_space(point);
            let upper = size.y * q.z / size.z;
            q.x >= -half_x
                && q.x < half_x
                && q.z >= -half_z
                && q.z < half_z
                && q.y >= -half_y
                && q.y < upper
        })
    }

    /// Fills an aligned axis-aligned region with full occupancy.
    ///
    /// `resolution` must be exactly four and both corners must be exact
    /// multiples of four studs.
    pub fn fill_region(
        &mut self,
        region: Region3,
        resolution: f32,
        material: Material,
    ) -> Result<(), TerrainError> {
        if !resolution.is_finite() {
            return Err(TerrainError::NonFinite("resolution"));
        }
        if resolution != CELL_SIZE {
            return Err(TerrainError::ResolutionNotFour);
        }
        let minimum = [region.min.x, region.min.y, region.min.z];
        let maximum = [region.max.x, region.max.y, region.max.z];
        if minimum
            .iter()
            .chain(maximum.iter())
            .any(|value| !value.is_finite())
        {
            return Err(TerrainError::NonFinite("region"));
        }
        for value in minimum.iter().chain(maximum.iter()) {
            if (value / CELL_SIZE).fract() != 0.0 {
                return Err(TerrainError::UnalignedRegion);
            }
        }
        for axis in 0..3 {
            if minimum[axis] >= maximum[axis] {
                return Err(TerrainError::EmptyExtents);
            }
        }
        self.fill_shape(region.min, region.max, material, |_| true)
    }

    fn fill_shape(
        &mut self,
        minimum: Vector3,
        maximum: Vector3,
        material: Material,
        inside: impl Fn(Vector3) -> bool,
    ) -> Result<(), TerrainError> {
        let range = fill_cell_range(minimum, maximum)?;
        let Some((range, clipped)) = range.clip_to_extents() else {
            return Err(TerrainError::OutsideMaxExtents);
        };
        self.editable_grid()?;
        if clipped {
            self.diagnostics
                .push(crate::error::Diagnostic::ClippedToMaxExtents);
        }
        let grid = &mut self.grid;
        let range = &range;
        for x in range.lo[0]..=range.hi[0] {
            for y in range.lo[1]..=range.hi[1] {
                for z in range.lo[2]..=range.hi[2] {
                    let cell = [x as i32, y as i32, z as i32];
                    let center = cell_center(cell);
                    if inside(center) {
                        apply_fill_material(grid, cell, material);
                    }
                }
            }
        }
        Ok(())
    }
}

fn cell_center(cell: [i32; 3]) -> Vector3 {
    Vector3::new(
        cell[0] as f32 * CELL_SIZE + 2.0,
        cell[1] as f32 * CELL_SIZE + 2.0,
        cell[2] as f32 * CELL_SIZE + 2.0,
    )
}

fn apply_fill_material(grid: &mut SparseGrid, cell: [i32; 3], material: Material) {
    match material {
        Material::Air => grid.set(cell, Voxel::EMPTY),
        Material::Water => {
            let mut voxel = grid.get(cell);
            voxel.set_liquid_full();
            grid.set(cell, voxel);
        }
        solid => grid.set(cell, Voxel::full_solid(solid)),
    }
}

fn validate_point(point: Vector3, name: &'static str) -> Result<(), TerrainError> {
    if point.x.is_finite() && point.y.is_finite() && point.z.is_finite() {
        Ok(())
    } else {
        Err(TerrainError::NonFinite(name))
    }
}

fn validate_size(size: Vector3) -> Result<(), TerrainError> {
    validate_point(size, "size")?;
    validate_positive(size.x, "size.X")?;
    validate_positive(size.y, "size.Y")?;
    validate_positive(size.z, "size.Z")
}

fn validate_positive(value: f32, name: &'static str) -> Result<(), TerrainError> {
    if !value.is_finite() {
        return Err(TerrainError::NonFinite(name));
    }
    if value <= 0.0 {
        return Err(TerrainError::NonPositive(name));
    }
    Ok(())
}

fn validate_cframe(cframe: CFrame) -> Result<(), TerrainError> {
    let components = cframe.get_components();
    if components.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(TerrainError::NonFinite("cframe"))
    }
}

/// Exposed for the candidate-limit test vectors without evaluating the
/// sphere.
#[cfg(test)]
pub(crate) fn ball_candidate_range(
    center: Vector3,
    radius: f32,
) -> Result<crate::range::CellRange, TerrainError> {
    let extent = Vector3::new(radius, radius, radius);
    fill_cell_range(center - extent, center + extent)
}

#[cfg(test)]
mod tests {
    use rbx_math::Vector3;

    use super::ball_candidate_range;

    #[test]
    fn fill_ball_candidate_limit_matches_the_spec() {
        let accepted = ball_candidate_range(Vector3::ZERO, 812.0).expect("812 is accepted");
        assert!((accepted.count() - 66_923_416.0).abs() < 0.5);
        assert!(ball_candidate_range(Vector3::ZERO, 813.0).is_err());
    }
}
