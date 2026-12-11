//! Smooth voxel terrain: sparse grid storage, fill primitives, region I/O,
//! water queries, Surface Nets meshes, casts and the place-file blobs.
//!
//! The crate is dom- and physics-independent. It depends on `rbx-math` only
//! and defines its own [`Material`] value set so that later integration
//! crates can map their reflection enums onto it.

mod colors;
mod error;
mod fill;
mod grid;
mod material;
mod mesh;
mod query;
mod range;
mod region;
mod serial;
mod terrain;
mod voxel;
mod water;

pub use colors::{DEFAULT_MATERIAL_COLORS, MATERIAL_COLORS_LEN, MaterialColors};
pub use error::{Diagnostic, FILL_CELL_LIMIT, REGION_CELL_LIMIT, TerrainError};
pub use grid::{
    CELL_SIZE, MAX_CELL, MAX_EXTENTS, MIN_CELL, cell_center_to_world, cell_corner_to_world,
    max_extents, world_to_cell, world_to_cell_vector,
};
pub use material::Material;
pub use mesh::{Mesh, MeshTriangle, MeshVertex, RENDER_CHUNK_SIZE};
pub use query::{QueryOptions, SurfaceKind, TerrainHit};
pub use region::{ChannelData, ChannelRead, ChannelWrite, TerrainRegion, VoxelChannel, VoxelData};
pub use serial::TerrainSerialized;
pub use terrain::{Terrain, default_material_colors};
pub use voxel::{Voxel, decode_occupancy, encode_occupancy, quantise_occupancy};
pub use water::{Buoyancy, CollisionShape, WATER_DENSITY, WATER_THRESHOLD, WaterProperties};
