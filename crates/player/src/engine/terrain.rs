//! The `Workspace.Terrain` engine wiring.
//!
//! This module owns the live [`rbx_terrain::Terrain`] value for one instance
//! tree. It imports the serialised `SmoothGrid`, `PhysicsGrid`,
//! `MaterialColors`, `VoxelGridAssetContentMap` and water properties from the
//! `Terrain` instance, exposes the script API through
//! [`rbx_script::TerrainProvider`], writes edits back into the instance tree so
//! `.rbxl`/`.rbxlx` saves round-trip, and derives the physics collider and the
//! render chunk meshes.
//!
//! The value model, fills, region rules, meshing and water field live in
//! `rbx-terrain`. `rbx-script` owns the Luau 3-D array conversion. This module
//! is the only place that knows all three.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use rbx_dom::{Dom, Instance};
use rbx_math::{CFrame, Color3, Region3, Region3int16, Vector3, Vector3int16};
use rbx_physics::{PartShape, TerrainCollider, TerrainTriangle};
use rbx_render::{Bounds, TerrainDraw, TerrainMeshData, TerrainVertex};
use rbx_script::{
    TerrainApiError, TerrainChannel, TerrainChannelRead, TerrainChannelWrite, TerrainProvider,
    TerrainRegionSnapshot, TerrainVoxels,
};
use rbx_terrain::{
    ChannelData, ChannelWrite, CollisionShape, MaterialColors, Terrain, TerrainError,
    TerrainSerialized, VoxelChannel, VoxelData,
};
use rbx_variant::{AssetContentMap, Variant};

use super::EngineError;

/// The number of studs along one render chunk edge.
const RENDER_CHUNK_STUDS: f32 = 64.0;

/// The neutral colour of a non-palette terrain material.
///
/// `docs/spec/terrain.md` 3.4.1 says materials outside the 21-entry palette
/// render with their ordinary part base colour. rustblox has no part-material
/// colour table, so it uses the documented `Plastic` grey until one exists.
const FALLBACK_MATERIAL_COLOR: Color3 = Color3::new(0.639, 0.635, 0.647);

/// Placeholder bytes handed to `rbx-terrain` to mark a non-empty opaque
/// Expanded-Terrain map.
///
/// The live map stays on the `Terrain` instance and is never replaced with
/// these bytes; `rbx-terrain` only needs a non-empty blob to make the terrain
/// opaque, preserve its storage and refuse edits.
const EXPANDED_TERRAIN_MARKER: &[u8] = b"expanded-terrain";

/// The query eligibility values the physics provider reads each frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainEligibility {
    /// `Terrain.CanQuery`.
    pub can_query: bool,
    /// `Terrain.CanCollide`.
    pub can_collide: bool,
    /// `Terrain.CanTouch`.
    pub can_touch: bool,
    /// `Terrain.CollisionGroup`.
    pub collision_group: String,
}

/// One configured Expanded-Terrain material slot.
#[derive(Debug, Clone)]
struct MaterialSlot {
    /// The base material the slot uses for physical behaviour.
    base: rbx_terrain::Material,
    /// The `MaterialVariant` name, empty when the slot only tints the base.
    variant: String,
    /// The slot's colour tint.
    color: Color3,
}

/// One live terrain value and its derived products.
pub struct TerrainEngine {
    dom: Rc<Dom>,
    instance: Instance,
    terrain: Terrain,
    world: u64,
    revision: u64,
    render: RenderCache,
    collider: Option<Rc<TerrainCollider>>,
    regions: HashMap<u64, rbx_terrain::TerrainRegion>,
    next_region: u64,
    diagnostics: Vec<String>,
    /// The Expanded-Terrain material slots. Slots 0 and 1 are reserved.
    slots: [Option<MaterialSlot>; 64],
}

impl std::fmt::Debug for TerrainEngine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerrainEngine")
            .field("revision", &self.revision)
            .field("cells", &self.terrain.count_cells())
            .field("editable", &self.terrain.is_editable())
            .finish_non_exhaustive()
    }
}

fn binary_property(instance: &Instance, name: &str) -> Vec<u8> {
    match instance.get_property_for_load(name) {
        Some(Variant::BinaryString(bytes)) => bytes,
        _ => Vec::new(),
    }
}

fn asset_content_map_property(instance: &Instance, name: &str) -> Option<AssetContentMap> {
    match instance.get_property_for_load(name) {
        Some(Variant::AssetContentMap(map)) => Some(map),
        _ => None,
    }
}

fn color_property(instance: &Instance, name: &str) -> Option<Color3> {
    match instance.get_property(name) {
        Some(Variant::Color3(color)) => Some(color),
        _ => None,
    }
}

fn float_property(instance: &Instance, name: &str) -> Option<f32> {
    match instance.get_property(name) {
        Some(Variant::Float32(value)) => Some(value),
        Some(Variant::Float64(value)) => Some(value as f32),
        Some(Variant::Int32(value)) => Some(value as f32),
        _ => None,
    }
}

fn bool_property(instance: &Instance, name: &str) -> Option<bool> {
    match instance.get_property(name) {
        Some(Variant::Bool(value)) => Some(value),
        _ => None,
    }
}

fn string_property(instance: &Instance, name: &str) -> Option<String> {
    match instance.get_property(name) {
        Some(Variant::String(value)) => Some(value),
        _ => None,
    }
}

impl TerrainEngine {
    /// Materialises the workspace terrain, creating an empty singleton when
    /// the place has no `Terrain` item.
    pub fn install(dom: Rc<Dom>) -> Result<Rc<RefCell<Self>>, EngineError> {
        let workspace = dom
            .root()
            .get_service("Workspace")
            .map_err(EngineError::Dom)?
            .ok_or_else(|| EngineError::Terrain("the tree has no Workspace".to_owned()))?;
        let existing = workspace
            .children()
            .into_iter()
            .find(|child| child.class_name() == "Terrain");
        let (instance, created) = match existing {
            Some(instance) => (instance, false),
            None => {
                let instance = dom.create_for_load("Terrain").map_err(EngineError::Dom)?;
                instance.set_name("Terrain").map_err(EngineError::Dom)?;
                instance
                    .set_parent(Some(&workspace))
                    .map_err(EngineError::Dom)?;
                (instance, true)
            }
        };
        // A non-empty Expanded-Terrain map makes the terrain opaque. Its
        // entries stay on the instance untouched, so a save re-emits them.
        let voxel_grid_asset_content_map =
            asset_content_map_property(&instance, "VoxelGridAssetContentMap");
        let has_expanded_terrain = voxel_grid_asset_content_map
            .as_ref()
            .is_some_and(|map| !map.is_empty());
        let serialized = TerrainSerialized {
            smooth_grid: binary_property(&instance, "SmoothGrid"),
            physics_grid: binary_property(&instance, "PhysicsGrid"),
            material_colors: binary_property(&instance, "MaterialColors"),
            voxel_grid_asset_content_map: if has_expanded_terrain {
                EXPANDED_TERRAIN_MARKER.to_vec()
            } else {
                Vec::new()
            },
        };
        let terrain = Terrain::from_serialized(&serialized);
        let mut engine = Self {
            dom,
            instance,
            terrain,
            world: 0,
            revision: 0,
            render: RenderCache::default(),
            collider: None,
            regions: HashMap::new(),
            next_region: 1,
            diagnostics: Vec::new(),
            slots: std::array::from_fn(|_| None),
        };
        engine.world = engine.dom.identity();
        engine.collect_diagnostics();
        if created {
            engine.write_blobs()?;
        }
        // Loading a serialized terrain happens without an edit, so a fresh
        // render cache would look up to date and stay empty. Start at a new
        // revision so the first `render_draws` builds the meshes.
        engine.revision = 1;
        Ok(Rc::new(RefCell::new(engine)))
    }

    /// The `Terrain` instance.
    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    /// The instance's referent.
    pub fn instance_ref(&self) -> rbx_variant::Ref {
        self.instance.referent()
    }

    /// The world identity used by `TerrainRegion`.
    pub fn world_id(&self) -> u64 {
        self.world
    }

    /// A monotonic edit counter. Derived caches compare it.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Diagnostics accumulated by the terrain codec.
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }

    /// The current query eligibility values.
    pub fn eligibility(&self) -> TerrainEligibility {
        TerrainEligibility {
            can_query: bool_property(&self.instance, "CanQuery").unwrap_or(true),
            can_collide: bool_property(&self.instance, "CanCollide").unwrap_or(true),
            can_touch: bool_property(&self.instance, "CanTouch").unwrap_or(true),
            collision_group: string_property(&self.instance, "CollisionGroup")
                .filter(|group| !group.is_empty())
                .unwrap_or_else(|| "Default".to_owned()),
        }
    }

    /// `WaterAt(point)` from `docs/spec/terrain.md` 3.8.2.
    pub fn water_at(&mut self, point: Vector3) -> bool {
        self.sync_water();
        self.terrain.water_at(point)
    }

    /// `WaterSurfaceY(x, z)` from `docs/spec/terrain.md` 3.8.2.
    pub fn water_surface_y(&mut self, x: f32, z: f32) -> Option<f32> {
        self.sync_water();
        self.terrain.water_surface_y(x, z)
    }

    /// The buoyant force on a part shape at a gravity magnitude.
    ///
    /// The caller supplies the two eligibility predicates of 3.8.3.
    pub fn buoyancy(
        &mut self,
        gravity: f32,
        cframe: CFrame,
        size: Vector3,
        shape: PartShape,
        can_collide: bool,
        collides_with_terrain: bool,
    ) -> Option<rbx_terrain::Buoyancy> {
        self.sync_water();
        let shape = terrain_shape(cframe, size, shape);
        self.terrain
            .buoyancy(gravity, shape, can_collide, collides_with_terrain)
    }

    /// The fraction of a part shape inside the water body.
    pub fn submerged_fraction(&mut self, cframe: CFrame, size: Vector3, shape: PartShape) -> f32 {
        self.sync_water();
        let shape = terrain_shape(cframe, size, shape);
        self.terrain.submerged_fraction(shape)
    }

    /// The static physics collider derived from the solid mesh.
    ///
    /// The geometry is rebuilt after an edit; the returned handle shares the
    /// cached allocation, so a caller that only reads its geometry does not
    /// copy it.
    pub fn collider(&mut self) -> Rc<TerrainCollider> {
        if let Some(collider) = &self.collider {
            return Rc::clone(collider);
        }
        let solid = self.terrain.solid_mesh();
        let water = self.terrain.water_mesh();
        let mut triangles = Vec::with_capacity(solid.triangles.len() + water.triangles.len());
        append_collider_mesh(&mut triangles, &solid, false);
        append_collider_mesh(&mut triangles, &water, true);
        let mut collider = TerrainCollider::with_triangles(triangles);
        let eligibility = self.eligibility();
        collider.can_query = eligibility.can_query;
        collider.can_collide = eligibility.can_collide;
        collider.can_touch = eligibility.can_touch;
        collider.collision_group = eligibility.collision_group;
        let collider = Rc::new(collider);
        self.collider = Some(Rc::clone(&collider));
        collider
    }

    /// The terrain render chunk meshes, rebuilt after an edit.
    pub fn render_draws(&mut self) -> &[TerrainDraw] {
        self.sync_water();
        if self.render.revision != self.revision {
            let draws = build_render_draws(&self.terrain);
            self.render = RenderCache {
                revision: self.revision,
                draws,
            };
        }
        &self.render.draws
    }

    /// Removes every non-water voxel whose centre lies within `radius` of
    /// `center`.
    ///
    /// This is the row-5 `Explosion` crater request of `docs/spec/effects.md`
    /// §3.10.5. Liquid voxels are preserved; the edit is written back into the
    /// `Terrain` instance and invalidates the derived meshes and collider.
    pub fn crater_sphere(&mut self, center: Vector3, radius: f32) -> Result<(), TerrainApiError> {
        if !center.x.is_finite() || !center.y.is_finite() || !center.z.is_finite() {
            return Err(TerrainApiError::new("crater centre must be finite"));
        }
        if !radius.is_finite() {
            return Err(TerrainApiError::new("crater radius must be finite"));
        }
        let radius = radius.clamp(0.0, 100.0);
        if radius <= 0.0 {
            return Ok(());
        }
        let extent = Vector3::new(radius, radius, radius);
        let region =
            Region3::new(center - extent, center + extent).expand_to_grid(rbx_terrain::CELL_SIZE);
        let read = self
            .terrain
            .read_voxel_channels(
                region,
                rbx_terrain::CELL_SIZE,
                &[VoxelChannel::SolidOccupancy],
            )
            .map_err(Self::terrain_error)?;
        let Some(ChannelData::Occupancies(occupancies)) = read.get(VoxelChannel::SolidOccupancy)
        else {
            return Ok(());
        };
        let mut occupancies = occupancies.clone();
        let [nx, ny, nz] = read.size();
        let origin = rbx_terrain::world_to_cell(region.min);
        let radius_squared = radius * radius;
        let mut changed = false;
        for x in 0..nx {
            for y in 0..ny {
                for z in 0..nz {
                    let index = (x * ny + y) * nz + z;
                    if occupancies.get(index).copied().unwrap_or(0.0) <= 0.0 {
                        continue;
                    }
                    let cell = rbx_math::Vector3int16::new(
                        origin.x.saturating_add(x as i16),
                        origin.y.saturating_add(y as i16),
                        origin.z.saturating_add(z as i16),
                    );
                    let offset = rbx_terrain::cell_center_to_world(cell) - center;
                    if offset.dot(offset) <= radius_squared {
                        occupancies[index] = 0.0;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            return Ok(());
        }
        let write = ChannelWrite {
            solid_occupancy: Some(occupancies),
            ..ChannelWrite::default()
        };
        self.terrain
            .write_voxel_channels(region, rbx_terrain::CELL_SIZE, &write)
            .map_err(Self::terrain_error)?;
        self.after_edit()?;
        Ok(())
    }

    /// The current water appearance values.
    pub fn water_properties(&mut self) -> rbx_terrain::WaterProperties {
        self.sync_water();
        *self.terrain.water_properties()
    }

    fn sync_water(&mut self) {
        if let Some(color) = color_property(&self.instance, "WaterColor") {
            let _ = self.terrain.set_water_color(color);
        }
        if let Some(value) = float_property(&self.instance, "WaterTransparency") {
            let _ = self.terrain.set_water_transparency(value);
        }
        if let Some(value) = float_property(&self.instance, "WaterReflectance") {
            let _ = self.terrain.set_water_reflectance(value);
        }
        if let Some(value) = float_property(&self.instance, "WaterWaveSize") {
            let _ = self.terrain.set_water_wave_size(value);
        }
        if let Some(value) = float_property(&self.instance, "WaterWaveSpeed") {
            let _ = self.terrain.set_water_wave_speed(value);
        }
        if let Some(value) = bool_property(&self.instance, "Decoration") {
            self.terrain.set_decoration(value);
        }
        if let Some(value) = float_property(&self.instance, "GrassLength") {
            let _ = self.terrain.set_grass_length(value);
        }
    }

    fn collect_diagnostics(&mut self) {
        if !self.terrain.is_editable() {
            self.diagnostics.push(
                "terrain: the place uses an unrecognised terrain format; edits are refused"
                    .to_owned(),
            );
        }
        for diagnostic in self.terrain.diagnostics() {
            self.diagnostics.push(format!("terrain: {diagnostic:?}"));
        }
        self.terrain.clear_diagnostics();
    }

    fn write_blobs(&mut self) -> Result<(), TerrainApiError> {
        let serialized = self.terrain.to_serialized();
        // `VoxelGridAssetContentMap` is deliberately not rewritten: the live
        // instance value is the authoritative copy, and an opaque terrain
        // never reaches here with edits to persist.
        self.set_binary("SmoothGrid", serialized.smooth_grid)?;
        self.set_binary("PhysicsGrid", serialized.physics_grid)?;
        self.set_binary("MaterialColors", serialized.material_colors)?;
        Ok(())
    }

    fn set_binary(&self, name: &str, bytes: Vec<u8>) -> Result<(), TerrainApiError> {
        if binary_property(&self.instance, name) == bytes {
            return Ok(());
        }
        self.instance
            .load_property(name, Variant::BinaryString(bytes))
            .map_err(|error| TerrainApiError::new(error.to_string()))
    }

    fn after_edit(&mut self) -> Result<(), TerrainApiError> {
        self.write_blobs()?;
        self.revision = self.revision.wrapping_add(1);
        self.render = RenderCache::default();
        self.collider = None;
        self.collect_diagnostics();
        Ok(())
    }

    fn material(value: u32) -> Result<rbx_terrain::Material, TerrainApiError> {
        rbx_terrain::Material::ALL
            .into_iter()
            .find(|material| u32::from(material.enum_value()) == value)
            .ok_or_else(|| TerrainApiError::new(format!("unknown terrain material {value}")))
    }

    fn material_value(material: rbx_terrain::Material) -> u32 {
        u32::from(material.enum_value())
    }

    fn terrain_error(error: TerrainError) -> TerrainApiError {
        TerrainApiError::new(error.to_string())
    }

    fn size_vector(size: [usize; 3]) -> Vector3int16 {
        Vector3int16::new(size[0] as i16, size[1] as i16, size[2] as i16)
    }
}

/// Cached render chunks for one revision.
#[derive(Debug, Default)]
struct RenderCache {
    revision: u64,
    draws: Vec<TerrainDraw>,
}

/// One chunk under construction while the meshes are split.
#[derive(Default)]
struct ChunkBuilder {
    vertices: Vec<TerrainVertex>,
    indices: Vec<u32>,
    minimum: Option<Vector3>,
    maximum: Option<Vector3>,
}

impl ChunkBuilder {
    fn push_triangle(
        &mut self,
        positions: [Vector3; 3],
        normals: [Vector3; 3],
        color: Color3,
        material: rbx_render::Material,
    ) {
        let base = self.vertices.len() as u32;
        for index in 0..3 {
            self.vertices.push(TerrainVertex {
                position: positions[index],
                normal: normals[index],
                color,
                material,
            });
            self.minimum = Some(match self.minimum {
                Some(minimum) => minimum.min(positions[index]),
                None => positions[index],
            });
            self.maximum = Some(match self.maximum {
                Some(maximum) => maximum.max(positions[index]),
                None => positions[index],
            });
        }
        self.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    fn finish(self, key: u64, water: bool, opacity: f32) -> Option<TerrainDraw> {
        let (Some(minimum), Some(maximum)) = (self.minimum, self.maximum) else {
            return None;
        };
        let mesh = TerrainMeshData {
            vertices: self.vertices,
            indices: self.indices,
        };
        Some(TerrainDraw {
            key,
            mesh: Arc::new(mesh),
            water,
            opacity,
            bounds: Bounds::new(minimum, maximum),
        })
    }
}

fn build_render_draws(terrain: &Terrain) -> Vec<TerrainDraw> {
    let palette = *terrain.material_colors();
    let water = *terrain.water_properties();
    let solid = terrain.solid_mesh();
    let liquid = terrain.water_mesh();
    let mut solid_chunks: BTreeMap<[i32; 3], ChunkBuilder> = BTreeMap::new();
    let mut water_chunks: BTreeMap<[i32; 3], ChunkBuilder> = BTreeMap::new();
    append_chunk_mesh(&mut solid_chunks, &solid, |material| {
        material_color(palette, material)
    });
    append_chunk_mesh(&mut water_chunks, &liquid, |_| water.color());
    let opacity = (1.0_f32 - water.transparency()).clamp(0.0, 1.0);
    solid_chunks
        .into_iter()
        .filter_map(|(chunk, builder)| builder.finish(chunk_key(chunk), false, 1.0))
        .chain(
            water_chunks
                .into_iter()
                .filter_map(|(chunk, builder)| builder.finish(chunk_key(chunk), true, opacity)),
        )
        .collect()
}

fn append_chunk_mesh(
    chunks: &mut BTreeMap<[i32; 3], ChunkBuilder>,
    mesh: &rbx_terrain::Mesh,
    mut color: impl FnMut(rbx_terrain::Material) -> Color3,
) {
    for index in 0..mesh.triangles.len() {
        let triangle = &mesh.triangles[index];
        let Some(positions) = mesh.triangle_positions(index) else {
            continue;
        };
        let mut normals = [Vector3::Y_AXIS; 3];
        for (corner, vertex_index) in triangle.indices.iter().enumerate() {
            if let Some(vertex) = mesh.vertices.get(*vertex_index as usize) {
                normals[corner] = vertex.normal;
            }
        }
        let centroid = (positions[0] + positions[1] + positions[2]) / 3.0;
        let chunk = [
            (centroid.x / RENDER_CHUNK_STUDS).floor() as i32,
            (centroid.y / RENDER_CHUNK_STUDS).floor() as i32,
            (centroid.z / RENDER_CHUNK_STUDS).floor() as i32,
        ];
        chunks.entry(chunk).or_default().push_triangle(
            positions,
            normals,
            color(triangle.material),
            render_material(triangle.material),
        );
    }
}

/// Appends one terrain mesh to the physics triangle list.
fn append_collider_mesh(
    triangles: &mut Vec<TerrainTriangle>,
    mesh: &rbx_terrain::Mesh,
    water: bool,
) {
    for index in 0..mesh.triangles.len() {
        let Some(positions) = mesh.triangle_positions(index) else {
            continue;
        };
        let material = mesh.triangles[index].material;
        let physics_material = if water {
            rbx_physics::Material::Water
        } else {
            rbx_physics::Material::from_name(material.name()).unwrap_or_default()
        };
        if let Some(triangle) = TerrainTriangle::new(positions, physics_material, water) {
            triangles.push(triangle);
        }
    }
}

/// Maps a terrain material to the render material whose atlas tile shades it.
fn render_material(material: rbx_terrain::Material) -> rbx_render::Material {
    rbx_render::Material::from_enum_value(material.enum_value())
        .unwrap_or(rbx_render::Material::Grass)
}

fn material_color(palette: MaterialColors, material: rbx_terrain::Material) -> Color3 {
    palette.color(material).unwrap_or(FALLBACK_MATERIAL_COLOR)
}

fn chunk_key(chunk: [i32; 3]) -> u64 {
    let x = u64::from(chunk[0] as u32) & 0x1F_FFFF;
    let y = u64::from(chunk[1] as u32) & 0x1F_FFFF;
    let z = u64::from(chunk[2] as u32) & 0x1F_FFFF;
    x | (y << 21) | (z << 42)
}

fn terrain_shape(cframe: CFrame, size: Vector3, shape: PartShape) -> CollisionShape {
    match shape {
        PartShape::Ball => CollisionShape::Ball {
            center: cframe.position(),
            radius: size.x.min(size.y).min(size.z) * 0.5,
        },
        PartShape::Cylinder => CollisionShape::Cylinder {
            cframe: cframe * CFrame::angles(0.0, 0.0, -std::f32::consts::FRAC_PI_2),
            height: size.x,
            radius: size.y.min(size.z) * 0.5,
        },
        PartShape::Block | PartShape::Wedge | PartShape::CornerWedge | PartShape::Capsule => {
            CollisionShape::Block { cframe, size }
        }
    }
}

impl TerrainProvider for TerrainEngine {
    fn world_id(&self) -> u64 {
        self.world
    }

    fn max_extents(&mut self) -> Region3int16 {
        self.terrain.max_extents()
    }

    fn fill_block(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        material: u32,
    ) -> Result<(), TerrainApiError> {
        let material = Self::material(material)?;
        self.terrain
            .fill_block(cframe, size, material)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn fill_ball(
        &mut self,
        center: Vector3,
        radius: f32,
        material: u32,
    ) -> Result<(), TerrainApiError> {
        let material = Self::material(material)?;
        self.terrain
            .fill_ball(center, radius, material)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn fill_cylinder(
        &mut self,
        cframe: CFrame,
        height: f32,
        radius: f32,
        material: u32,
    ) -> Result<(), TerrainApiError> {
        let material = Self::material(material)?;
        self.terrain
            .fill_cylinder(cframe, height, radius, material)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn fill_wedge(
        &mut self,
        cframe: CFrame,
        size: Vector3,
        material: u32,
    ) -> Result<(), TerrainApiError> {
        let material = Self::material(material)?;
        self.terrain
            .fill_wedge(cframe, size, material)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn fill_region(
        &mut self,
        region: Region3,
        resolution: f32,
        material: u32,
    ) -> Result<(), TerrainApiError> {
        let material = Self::material(material)?;
        self.terrain
            .fill_region(region, resolution, material)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn clear(&mut self) -> Result<(), TerrainApiError> {
        self.terrain.clear().map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn count_cells(&mut self) -> u64 {
        self.terrain.count_cells()
    }

    fn replace_material(
        &mut self,
        region: Region3,
        resolution: f32,
        source: u32,
        target: u32,
    ) -> Result<(), TerrainApiError> {
        let source = Self::material(source)?;
        let target = Self::material(target)?;
        self.terrain
            .replace_material(region, resolution, source, target)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn read_voxels(
        &mut self,
        region: Region3,
        resolution: f32,
    ) -> Result<TerrainVoxels, TerrainApiError> {
        let data = self
            .terrain
            .read_voxels(region, resolution)
            .map_err(Self::terrain_error)?;
        voxel_data(&data)
    }

    fn write_voxels(
        &mut self,
        region: Region3,
        resolution: f32,
        materials: &[u32],
        occupancies: &[f32],
    ) -> Result<(), TerrainApiError> {
        let mut converted = Vec::with_capacity(materials.len());
        for material in materials {
            converted.push(Self::material(*material)?);
        }
        let size = region_size(region, resolution)?;
        let data =
            VoxelData::new(size, converted, occupancies.to_vec()).map_err(Self::terrain_error)?;
        self.terrain
            .write_voxels(region, resolution, &data)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn read_voxel_channels(
        &mut self,
        region: Region3,
        resolution: f32,
        channels: &[TerrainChannel],
    ) -> Result<TerrainChannelRead, TerrainApiError> {
        let channels: Vec<VoxelChannel> = channels
            .iter()
            .map(|channel| match channel {
                TerrainChannel::SolidMaterial => VoxelChannel::SolidMaterial,
                TerrainChannel::SolidMaterialIndex => VoxelChannel::SolidMaterialIndex,
                TerrainChannel::SolidOccupancy => VoxelChannel::SolidOccupancy,
                TerrainChannel::LiquidOccupancy => VoxelChannel::LiquidOccupancy,
            })
            .collect();
        let read = self
            .terrain
            .read_voxel_channels(region, resolution, &channels)
            .map_err(Self::terrain_error)?;
        let mut result = TerrainChannelRead {
            size: Self::size_vector(read.size()),
            ..TerrainChannelRead::default()
        };
        for (channel, data) in read.channels() {
            match (channel, data) {
                (VoxelChannel::SolidMaterial, ChannelData::Materials(values)) => {
                    result.solid_material = Some(
                        values
                            .iter()
                            .map(|value| Self::material_value(*value))
                            .collect(),
                    );
                }
                (VoxelChannel::SolidMaterialIndex, ChannelData::Indices(values)) => {
                    result.solid_material_index =
                        Some(values.iter().map(|value| u32::from(*value)).collect());
                }
                (VoxelChannel::SolidOccupancy, ChannelData::Occupancies(values)) => {
                    result.solid_occupancy = Some(values.clone());
                }
                (VoxelChannel::LiquidOccupancy, ChannelData::Occupancies(values)) => {
                    result.liquid_occupancy = Some(values.clone());
                }
                _ => {}
            }
        }
        Ok(result)
    }

    fn write_voxel_channels(
        &mut self,
        region: Region3,
        resolution: f32,
        channels: &TerrainChannelWrite,
    ) -> Result<(), TerrainApiError> {
        let mut write = ChannelWrite::default();
        if let Some(values) = &channels.solid_material {
            let mut materials = Vec::with_capacity(values.len());
            for value in values {
                materials.push(Self::material(*value)?);
            }
            write.solid_material = Some(materials);
        }
        if let Some(values) = &channels.solid_material_index {
            write.solid_material_index =
                Some(values.iter().map(|value| (*value).min(63) as u8).collect());
        }
        write.solid_occupancy = channels.solid_occupancy.clone();
        write.liquid_occupancy = channels.liquid_occupancy.clone();
        self.terrain
            .write_voxel_channels(region, resolution, &write)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn copy_region(
        &mut self,
        region: Region3int16,
    ) -> Result<TerrainRegionSnapshot, TerrainApiError> {
        let snapshot = self
            .terrain
            .copy_region(region)
            .map_err(Self::terrain_error)?;
        let handle = self.next_region;
        self.next_region = self.next_region.wrapping_add(1);
        let extents_min = snapshot.extents_min();
        let extents_max = snapshot.extents_max();
        self.regions.insert(handle, snapshot);
        Ok(TerrainRegionSnapshot {
            extents_min,
            extents_max,
            cells: Vec::new(),
            smooth_grid: Vec::new(),
            world: self.world,
            handle,
        })
    }

    fn paste_region(
        &mut self,
        region: &TerrainRegionSnapshot,
        corner: Vector3int16,
        paste_empty_cells: bool,
    ) -> Result<(), TerrainApiError> {
        if region.world != self.world {
            return Err(TerrainApiError::new(
                "PasteRegion received a TerrainRegion from another world",
            ));
        }
        let Some(snapshot) = self.regions.get(&region.handle).cloned() else {
            return Err(TerrainApiError::new(
                "PasteRegion received an unknown TerrainRegion",
            ));
        };
        self.terrain
            .paste_region(&snapshot, corner, paste_empty_cells)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn cell_corner_to_world(&mut self, cell: Vector3int16) -> Vector3 {
        self.terrain.cell_corner_to_world(cell)
    }

    fn cell_center_to_world(&mut self, cell: Vector3int16) -> Vector3 {
        self.terrain.cell_center_to_world(cell)
    }

    fn world_to_cell(&mut self, position: Vector3) -> Vector3 {
        self.terrain.world_to_cell_vector(position)
    }

    fn world_to_cell_prefer_solid(&mut self, position: Vector3) -> Vector3 {
        cell_vector(self.terrain.world_to_cell_prefer_solid(position))
    }

    fn world_to_cell_prefer_empty(&mut self, position: Vector3) -> Vector3 {
        cell_vector(self.terrain.world_to_cell_prefer_empty(position))
    }

    fn get_cell(&mut self, cell: Vector3int16) -> Result<(u32, u32, u32), TerrainApiError> {
        let voxel = self.terrain.voxel_at(cell);
        let material = if voxel.is_solid() {
            legacy_material_value(voxel.solid_material())
        } else {
            // `Empty` for an empty or water-only cell.
            0
        };
        // The legacy block and orientation have no smooth-terrain analogue;
        // the documented compatibility value is `Solid`/`NegZ`.
        Ok((material, 0, 0))
    }

    fn set_cell(&mut self, cell: Vector3int16, material: u32) -> Result<(), TerrainApiError> {
        let material = legacy_material(material)?;
        let region = cell_region(cell)?;
        self.write_legacy_region(region, material, [1, 1, 1])?;
        self.after_edit()
    }

    fn set_cells(&mut self, region: Region3int16, material: u32) -> Result<(), TerrainApiError> {
        let material = legacy_material(material)?;
        let size = [
            i32::from(region.max.x) - i32::from(region.min.x),
            i32::from(region.max.y) - i32::from(region.min.y),
            i32::from(region.max.z) - i32::from(region.min.z),
        ];
        if size.iter().any(|value| *value <= 0) {
            return Err(TerrainApiError::new(
                "SetCells expects a region ordered on every axis",
            ));
        }
        let size = [size[0] as usize, size[1] as usize, size[2] as usize];
        let volume = size[0]
            .checked_mul(size[1])
            .and_then(|value| value.checked_mul(size[2]))
            .ok_or_else(|| TerrainApiError::new("the cell region is too large"))?;
        if volume > 4_194_304 {
            return Err(TerrainApiError::new(
                "SetCells exceeds the 4,194,304-cell region limit",
            ));
        }
        let studs = Region3::new(
            Vector3::new(
                f32::from(region.min.x) * 4.0,
                f32::from(region.min.y) * 4.0,
                f32::from(region.min.z) * 4.0,
            ),
            Vector3::new(
                f32::from(region.max.x) * 4.0,
                f32::from(region.max.y) * 4.0,
                f32::from(region.max.z) * 4.0,
            ),
        );
        self.write_legacy_region(studs, material, size)?;
        self.after_edit()
    }

    fn get_water_cell(&mut self, cell: Vector3int16) -> Result<(bool, u32, u32), TerrainApiError> {
        let voxel = self.terrain.voxel_at(cell);
        // `WaterForce.None` and `WaterDirection.NegX` are the compatibility
        // values; the force fields have no smooth-terrain analogue.
        Ok((voxel.liquid_occupancy() > 0.0, 0, 0))
    }

    fn set_water_cell(&mut self, cell: Vector3int16) -> Result<(), TerrainApiError> {
        let region = cell_region(cell)?;
        let channels = ChannelWrite {
            liquid_occupancy: Some(vec![1.0]),
            ..ChannelWrite::default()
        };
        self.terrain
            .write_voxel_channels(region, 4.0, &channels)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }

    fn get_material_slot(
        &mut self,
        slot: u32,
    ) -> Result<Option<(u32, String, Color3)>, TerrainApiError> {
        let Some(index) = slot_read_index(slot)? else {
            return Ok(None);
        };
        let Some(entry) = self.slots[index].as_ref() else {
            return Ok(None);
        };
        Ok(Some((
            Self::material_value(entry.base),
            entry.variant.clone(),
            entry.color,
        )))
    }

    fn set_material_slot(
        &mut self,
        slot: u32,
        base_material: u32,
        variant: &str,
        color: Color3,
    ) -> Result<(), TerrainApiError> {
        let index = slot_index(slot)?;
        let base = Self::material(base_material)?;
        if matches!(
            base,
            rbx_terrain::Material::Air | rbx_terrain::Material::Water
        ) {
            return Err(TerrainApiError::new(
                "a material slot's base material cannot be Air or Water",
            ));
        }
        if !color.r.is_finite() || !color.g.is_finite() || !color.b.is_finite() {
            return Err(TerrainApiError::new("the slot colour must be finite"));
        }
        if !variant.is_empty() && !self.find_material_variant(base, variant) {
            return Err(TerrainApiError::new(format!(
                "no MaterialVariant named {variant:?} exists for this base material"
            )));
        }
        self.slots[index] = Some(MaterialSlot {
            base,
            variant: variant.to_owned(),
            color,
        });
        Ok(())
    }

    fn reset_material_slot(&mut self, slot: u32) -> Result<(), TerrainApiError> {
        let index = slot_index(slot)?;
        self.slots[index] = None;
        Ok(())
    }

    fn get_material_color(&mut self, material: u32) -> Result<Color3, TerrainApiError> {
        let material = Self::material(material)?;
        self.terrain
            .get_material_color(material)
            .map_err(Self::terrain_error)
    }

    fn set_material_color(&mut self, material: u32, color: Color3) -> Result<(), TerrainApiError> {
        let material = Self::material(material)?;
        self.terrain
            .set_material_color(material, color)
            .map_err(Self::terrain_error)?;
        self.after_edit()
    }
}

impl TerrainEngine {
    /// Writes a legacy whole-cell region at full occupancy.
    fn write_legacy_region(
        &mut self,
        region: Region3,
        material: rbx_terrain::Material,
        size: [usize; 3],
    ) -> Result<(), TerrainApiError> {
        let volume = size[0]
            .checked_mul(size[1])
            .and_then(|value| value.checked_mul(size[2]))
            .ok_or_else(|| TerrainApiError::new("the cell region is too large"))?;
        let occupancy = if material == rbx_terrain::Material::Air {
            0.0
        } else {
            1.0
        };
        let data = VoxelData::new(size, vec![material; volume], vec![occupancy; volume])
            .map_err(Self::terrain_error)?;
        self.terrain
            .write_voxels(region, 4.0, &data)
            .map_err(Self::terrain_error)
    }

    /// Whether a `MaterialVariant` with this name exists for `base`.
    fn find_material_variant(&self, base: rbx_terrain::Material, name: &str) -> bool {
        let base_value = Self::material_value(base);
        self.dom
            .root()
            .descendants()
            .into_iter()
            .filter(|instance| instance.class_name() == "MaterialVariant")
            .any(|instance| {
                instance.name() == name
                    && matches!(
                        instance.get_property("BaseMaterial"),
                        Some(Variant::Enum(value)) if value.0 == base_value
                    )
            })
    }
}

/// The root region of one legacy cell.
fn cell_region(cell: Vector3int16) -> Result<Region3, TerrainApiError> {
    let min = Vector3::new(
        f32::from(cell.x) * 4.0,
        f32::from(cell.y) * 4.0,
        f32::from(cell.z) * 4.0,
    );
    Ok(Region3::new(min, min + Vector3::new(4.0, 4.0, 4.0)))
}

/// The slot a `GetMaterialSlot` call may read, or `None` for the reserved
/// slots 0 and 1.
fn slot_read_index(slot: u32) -> Result<Option<usize>, TerrainApiError> {
    if slot > 63 {
        return Err(TerrainApiError::new(format!(
            "material slot {slot} is out of range (0..63)"
        )));
    }
    Ok((slot >= 2).then_some(slot as usize))
}

/// A validated writable material-slot index.
fn slot_index(slot: u32) -> Result<usize, TerrainApiError> {
    if !(2..64).contains(&slot) {
        return Err(TerrainApiError::new(format!(
            "material slot {slot} is reserved or out of range (2..63)"
        )));
    }
    Ok(slot as usize)
}

/// The documented `Enum.CellMaterial` to smooth-terrain material conversion.
fn legacy_material(value: u32) -> Result<rbx_terrain::Material, TerrainApiError> {
    use rbx_terrain::Material;
    let material = match value {
        0 => Material::Air,
        1 => Material::Grass,
        2 => Material::Sand,
        3 => Material::Brick,
        4 => Material::Slate,
        5 => Material::Asphalt,
        6 | 7 | 8 | 12 | 14 => Material::Concrete,
        9 | 10 => Material::WoodPlanks,
        11 => Material::Asphalt,
        13 => Material::Pavement,
        15 => Material::Sandstone,
        16 => Material::Ice,
        17 => Material::Water,
        other => {
            return Err(TerrainApiError::new(format!(
                "unknown CellMaterial value {other}"
            )));
        }
    };
    Ok(material)
}

/// The legacy cell material that best matches a smooth material.
///
/// The reverse of the documented conversion is not specified; the first
/// `Enum.CellMaterial` item whose conversion names `material` wins, and a
/// material with no legacy equivalent reads as `Empty`.
fn legacy_material_value(material: rbx_terrain::Material) -> u32 {
    (0..=17)
        .find(|value| legacy_material(*value).is_ok_and(|candidate| candidate == material))
        .unwrap_or(0)
}

fn cell_vector(cell: Vector3int16) -> Vector3 {
    Vector3::new(f32::from(cell.x), f32::from(cell.y), f32::from(cell.z))
}

fn region_size(region: Region3, resolution: f32) -> Result<[usize; 3], TerrainApiError> {
    if !resolution.is_finite() || resolution <= 0.0 {
        return Err(TerrainApiError::new("resolution must be positive"));
    }
    let size = region.max - region.min;
    let components = [size.x, size.y, size.z].map(|value| {
        if value.is_finite() && value > 0.0 {
            Some((value / 4.0) as usize)
        } else {
            None
        }
    });
    match components {
        [Some(x), Some(y), Some(z)] => Ok([x, y, z]),
        _ => Err(TerrainApiError::new(
            "the region must be finite and ordered on every axis",
        )),
    }
}

fn voxel_data(data: &VoxelData) -> Result<TerrainVoxels, TerrainApiError> {
    let size = data.size();
    Ok(TerrainVoxels {
        size: Vector3int16::new(size[0] as i16, size[1] as i16, size[2] as i16),
        materials: data
            .materials()
            .iter()
            .map(|material| u32::from(material.enum_value()))
            .collect(),
        occupancies: data.occupancies().to_vec(),
    })
}
