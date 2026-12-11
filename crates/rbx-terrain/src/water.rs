//! Water appearance, the trilinear water field, and buoyancy helpers.

use rbx_math::{CFrame, Color3, Vector3};

use crate::error::TerrainError;
use crate::grid::world_in_extents;
use crate::terrain::Terrain;

/// Density of water in RMU per cubic stud.
pub const WATER_DENSITY: f32 = 1.0;

/// Threshold of the trilinear liquid field that counts as water.
pub const WATER_THRESHOLD: f32 = 0.5;

/// Appearance properties of terrain water and animated grass.
///
/// The defaults are the documented defaults. Every setter clamps its value
/// into the documented range on assignment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterProperties {
    color: Color3,
    transparency: f32,
    reflectance: f32,
    wave_size: f32,
    wave_speed: f32,
    decoration: bool,
    grass_length: f32,
}

impl Default for WaterProperties {
    fn default() -> Self {
        Self {
            color: Color3::new(0.05, 0.33, 0.36),
            transparency: 0.3,
            reflectance: 1.0,
            wave_size: 0.15,
            wave_speed: 10.0,
            decoration: false,
            grass_length: 0.7,
        }
    }
}

impl WaterProperties {
    /// The water tint. Default `(0.05, 0.33, 0.36)`.
    pub const fn color(self) -> Color3 {
        self.color
    }

    /// The water transparency in `0..=1`. Default `0.3`.
    pub const fn transparency(self) -> f32 {
        self.transparency
    }

    /// The water reflectance in `0..=1`. Default `1`.
    pub const fn reflectance(self) -> f32 {
        self.reflectance
    }

    /// The maximum rendered wave height in studs, in `0..=1`. Default `0.15`.
    pub const fn wave_size(self) -> f32 {
        self.wave_size
    }

    /// Rendered wave cycles per minute, in `0..=100`. Default `10`.
    pub const fn wave_speed(self) -> f32 {
        self.wave_speed
    }

    /// Whether animated grass is enabled. Default `false`.
    pub const fn decoration(self) -> bool {
        self.decoration
    }

    /// The animated grass blade length in `0.1..=1`. Default `0.7`.
    pub const fn grass_length(self) -> f32 {
        self.grass_length
    }
}

/// A convex part shape used by the buoyancy helpers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CollisionShape {
    /// An oriented box.
    Block {
        /// The box's transform.
        cframe: CFrame,
        /// The box's full size in studs.
        size: Vector3,
    },
    /// A sphere.
    Ball {
        /// The sphere's centre.
        center: Vector3,
        /// The sphere's radius in studs.
        radius: f32,
    },
    /// A cylinder whose axis is the frame's local Y axis.
    Cylinder {
        /// The cylinder's transform.
        cframe: CFrame,
        /// The full height in studs.
        height: f32,
        /// The radius in studs.
        radius: f32,
    },
}

impl CollisionShape {
    /// The shape's volume in cubic studs.
    pub fn volume(self) -> f32 {
        match self {
            Self::Block { size, .. } => size.x * size.y * size.z,
            Self::Ball { radius, .. } => {
                4.0 / 3.0 * std::f32::consts::PI * radius * radius * radius
            }
            Self::Cylinder { height, radius, .. } => {
                std::f32::consts::PI * radius * radius * height
            }
        }
    }
}

/// The buoyant force and its application point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Buoyancy {
    /// Upward force vector in engine force units.
    pub force: Vector3,
    /// World-space centroid of the submerged volume.
    pub center: Vector3,
    /// The submerged volume in cubic studs.
    pub submerged_volume: f32,
}

impl Terrain {
    /// The water appearance properties.
    pub const fn water_properties(&self) -> &WaterProperties {
        &self.water
    }

    /// Sets the water tint, clamping each component to `0..=1`.
    pub fn set_water_color(&mut self, color: Color3) -> Result<(), TerrainError> {
        if !color.r.is_finite() || !color.g.is_finite() || !color.b.is_finite() {
            return Err(TerrainError::NonFinite("WaterColor"));
        }
        self.water.color = Color3::new(
            color.r.clamp(0.0, 1.0),
            color.g.clamp(0.0, 1.0),
            color.b.clamp(0.0, 1.0),
        );
        Ok(())
    }

    /// Sets `WaterTransparency`, clamped to `0..=1`.
    pub fn set_water_transparency(&mut self, value: f32) -> Result<(), TerrainError> {
        self.water.transparency = clamped("WaterTransparency", value, 0.0, 1.0)?;
        Ok(())
    }

    /// Sets `WaterReflectance`, clamped to `0..=1`.
    pub fn set_water_reflectance(&mut self, value: f32) -> Result<(), TerrainError> {
        self.water.reflectance = clamped("WaterReflectance", value, 0.0, 1.0)?;
        Ok(())
    }

    /// Sets `WaterWaveSize`, clamped to `0..=1`.
    pub fn set_water_wave_size(&mut self, value: f32) -> Result<(), TerrainError> {
        self.water.wave_size = clamped("WaterWaveSize", value, 0.0, 1.0)?;
        Ok(())
    }

    /// Sets `WaterWaveSpeed`, clamped to `0..=100`.
    pub fn set_water_wave_speed(&mut self, value: f32) -> Result<(), TerrainError> {
        self.water.wave_speed = clamped("WaterWaveSpeed", value, 0.0, 100.0)?;
        Ok(())
    }

    /// Sets the `Decoration` flag.
    pub fn set_decoration(&mut self, enabled: bool) {
        self.water.decoration = enabled;
    }

    /// Sets `GrassLength`, clamped to `0.1..=1`.
    pub fn set_grass_length(&mut self, value: f32) -> Result<(), TerrainError> {
        self.water.grass_length = clamped("GrassLength", value, 0.1, 1.0)?;
        Ok(())
    }

    /// The trilinear liquid field at a world point.
    ///
    /// Samples are the cell centres of [`crate::voxel::Voxel::liquid_occupancy`];
    /// cells outside the stored grid contribute zero.
    pub fn liquid_at(&self, point: Vector3) -> f32 {
        self.trilinear_liquid(point)
    }

    /// Trilinear interpolation of the solid occupancy field at a world point.
    pub fn trilinear_solid(&self, point: Vector3) -> f32 {
        let sample = Vector3::new(
            point.x / 4.0 - 0.5,
            point.y / 4.0 - 0.5,
            point.z / 4.0 - 0.5,
        );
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
        let mut value = 0.0;
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let cell = [base[0] + x, base[1] + y, base[2] + z];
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
                    value += weight * self.grid.get(cell).solid_occupancy();
                }
            }
        }
        value
    }

    /// Whether `point` is inside the water body.
    ///
    /// True when the point is finite, inside `MaxExtents` and the trilinear
    /// liquid field is at least [`WATER_THRESHOLD`].
    pub fn water_at(&self, point: Vector3) -> bool {
        point.x.is_finite()
            && point.y.is_finite()
            && point.z.is_finite()
            && world_in_extents(point)
            && self.trilinear_liquid(point) >= WATER_THRESHOLD
    }

    /// The highest `y` where the water field crosses [`WATER_THRESHOLD`] in
    /// the column through `(x, z)`, or `None` when the column has no water.
    pub fn water_surface_y(&self, x: f32, z: f32) -> Option<f32> {
        if !x.is_finite() || !z.is_finite() {
            return None;
        }
        if !world_in_extents(Vector3::new(x, 0.0, z)) {
            return None;
        }
        let (minimum, maximum) = self.grid.liquid_bounds()?;
        let mut level = maximum[1];
        loop {
            let low_y = sample_y(level);
            let high_y = sample_y(level + 1);
            let low = self.liquid_at(Vector3::new(x, low_y, z));
            let high = self.liquid_at(Vector3::new(x, high_y, z));
            if let Some(crossing) = crossing_y(low_y, low, high_y, high) {
                return Some(crossing);
            }
            if level < minimum[1] {
                return None;
            }
            level -= 1;
        }
    }

    /// The water surface height through `point`'s vertical column.
    pub fn water_surface_at(&self, point: Vector3) -> Option<f32> {
        self.water_surface_y(point.x, point.z)
    }

    /// Fraction of the shape's volume inside the water body.
    ///
    /// The volume integral samples the shape on an axis grid of at most
    /// `16³` points. Each sample contributes the liquid occupancy of the
    /// cell containing it, so a shape wholly inside full water cells reports
    /// exactly `1.0` and a partly filled cell contributes its own fraction.
    /// Block shapes sample their own box; balls and cylinders sample their
    /// bounding box and keep only points inside the analytic shape.
    pub fn submerged_fraction(&self, shape: CollisionShape) -> f32 {
        let (inside, total) = self.sample_shape(shape);
        if total == 0 {
            0.0
        } else {
            inside as f32 / total as f32
        }
    }

    /// The submerged volume of the shape in cubic studs.
    pub fn submerged_volume(&self, shape: CollisionShape) -> f32 {
        self.submerged_fraction(shape) * shape.volume()
    }

    /// The centroid of the shape's submerged volume, or `None` when it is
    /// entirely dry.
    pub fn center_of_buoyancy(&self, shape: CollisionShape) -> Option<Vector3> {
        let mut sum = Vector3::ZERO;
        let mut weight = 0.0_f32;
        self.for_each_shape_sample(shape, |point, point_inside| {
            if !point_inside {
                return;
            }
            let density = self.liquid_weight(point);
            if density > 0.0 {
                sum = sum + point * density;
                weight += density;
            }
        });
        (weight > 0.0).then(|| sum / weight)
    }

    /// The liquid occupancy of the cell containing `point`.
    fn liquid_weight(&self, point: Vector3) -> f32 {
        let cell = crate::grid::world_to_cell(point);
        self.grid
            .get([i32::from(cell.x), i32::from(cell.y), i32::from(cell.z)])
            .liquid_occupancy()
    }

    /// The buoyant force on `shape`, or `None` when buoyancy does not apply.
    ///
    /// Buoyancy is suppressed when the part cannot collide or when its
    /// collision group does not interact with the terrain's group. Callers
    /// pass those two predicates explicitly; terrain does not own part state.
    pub fn buoyancy(
        &self,
        gravity: f32,
        shape: CollisionShape,
        can_collide: bool,
        collides_with_terrain: bool,
    ) -> Option<Buoyancy> {
        if !can_collide || !collides_with_terrain || !gravity.is_finite() {
            return None;
        }
        let submerged_volume = self.submerged_volume(shape);
        if submerged_volume <= 0.0 {
            return None;
        }
        let center = self.center_of_buoyancy(shape)?;
        Some(Buoyancy {
            force: Vector3::new(0.0, WATER_DENSITY * gravity * submerged_volume, 0.0),
            center,
            submerged_volume,
        })
    }

    fn sample_shape(&self, shape: CollisionShape) -> (u32, u32) {
        let mut inside = 0.0_f32;
        let mut total = 0;
        self.for_each_shape_sample(shape, |point, point_inside| {
            total += 1;
            if point_inside {
                inside += self.liquid_weight(point);
            }
        });
        (inside as u32, total)
    }

    fn for_each_shape_sample(
        &self,
        shape: CollisionShape,
        mut function: impl FnMut(Vector3, bool),
    ) {
        match shape {
            CollisionShape::Block { cframe, size } => {
                let steps = [
                    sample_steps(size.x),
                    sample_steps(size.y),
                    sample_steps(size.z),
                ];
                for index in 0..steps[0] * steps[1] * steps[2] {
                    let ix = index % steps[0];
                    let iy = (index / steps[0]) % steps[1];
                    let iz = index / (steps[0] * steps[1]);
                    let local = Vector3::new(
                        (ix as f32 + 0.5) / steps[0] as f32 - 0.5,
                        (iy as f32 + 0.5) / steps[1] as f32 - 0.5,
                        (iz as f32 + 0.5) / steps[2] as f32 - 0.5,
                    );
                    let point = cframe.point_to_world_space(Vector3::new(
                        local.x * size.x,
                        local.y * size.y,
                        local.z * size.z,
                    ));
                    function(point, true);
                }
            }
            CollisionShape::Ball { center, radius } => {
                let steps = sample_steps(radius * 2.0);
                for index in 0..steps * steps * steps {
                    let ix = index % steps;
                    let iy = (index / steps) % steps;
                    let iz = index / (steps * steps);
                    let offset = Vector3::new(
                        (ix as f32 + 0.5) / steps as f32 - 0.5,
                        (iy as f32 + 0.5) / steps as f32 - 0.5,
                        (iz as f32 + 0.5) / steps as f32 - 0.5,
                    ) * (radius * 2.0);
                    let point = center + offset;
                    if offset.magnitude() <= radius {
                        function(point, true);
                    }
                }
            }
            CollisionShape::Cylinder {
                cframe,
                height,
                radius,
            } => {
                let steps = sample_steps(radius * 2.0);
                let height_steps = sample_steps(height);
                for index in 0..steps * steps * height_steps {
                    let ix = index % steps;
                    let iz = (index / steps) % steps;
                    let iy = index / (steps * steps);
                    let local = Vector3::new(
                        ((ix as f32 + 0.5) / steps as f32 - 0.5) * radius * 2.0,
                        ((iy as f32 + 0.5) / height_steps as f32 - 0.5) * height,
                        ((iz as f32 + 0.5) / steps as f32 - 0.5) * radius * 2.0,
                    );
                    if local.x * local.x + local.z * local.z <= radius * radius {
                        function(cframe.point_to_world_space(local), true);
                    }
                }
            }
        }
    }

    /// Trilinear interpolation of the liquid channel at a world point.
    pub(crate) fn trilinear_liquid(&self, point: Vector3) -> f32 {
        let sample = Vector3::new(
            point.x / 4.0 - 0.5,
            point.y / 4.0 - 0.5,
            point.z / 4.0 - 0.5,
        );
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
        let mut value = 0.0;
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let cell = [base[0] + x, base[1] + y, base[2] + z];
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
                    value += weight * self.grid.get(cell).liquid_occupancy();
                }
            }
        }
        value
    }
}

fn clamped(name: &'static str, value: f32, low: f32, high: f32) -> Result<f32, TerrainError> {
    if !value.is_finite() {
        return Err(TerrainError::NonFinite(name));
    }
    Ok(value.clamp(low, high))
}

fn sample_steps(extent: f32) -> usize {
    (extent / 0.5).ceil().clamp(2.0, 16.0) as usize
}

fn sample_y(level: i32) -> f32 {
    level as f32 * 4.0 + 2.0
}

fn crossing_y(low_y: f32, low: f32, high_y: f32, high: f32) -> Option<f32> {
    let low_above = low >= WATER_THRESHOLD;
    let high_above = high >= WATER_THRESHOLD;
    if low_above == high_above || low == high {
        return None;
    }
    let t = (WATER_THRESHOLD - low) / (high - low);
    Some(low_y + t * (high_y - low_y))
}
