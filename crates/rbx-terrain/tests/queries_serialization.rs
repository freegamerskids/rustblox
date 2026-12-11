//! Spec vectors for meshing, casts, overlap and serialisation round trips.

use rbx_math::{CFrame, Region3, Vector3};
use rbx_terrain::{
    Material, QueryOptions, SurfaceKind, Terrain, TerrainError, TerrainSerialized, VoxelChannel,
    VoxelData, decode_occupancy, default_material_colors, encode_occupancy,
};

fn close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 1.0e-4,
        "expected {expected}, got {actual}"
    );
}

fn close_position(actual: Vector3, expected: Vector3) {
    assert!(
        (actual - expected).magnitude() <= 1.0e-4,
        "expected {expected:?}, got {actual:?}"
    );
}

fn scene() -> Terrain {
    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(8.0, 8.0, 8.0),
            Vector3::ONE * 16.0,
            Material::Grass,
        )
        .expect("solid");
    terrain
        .fill_block(
            CFrame::new(8.0, 18.0, 8.0),
            Vector3::new(16.0, 4.0, 16.0),
            Material::Water,
        )
        .expect("water");
    terrain
}

#[test]
fn raycast_vectors() {
    let terrain = scene();
    assert_eq!(terrain.count_cells(), 80);

    let hit = terrain
        .raycast(
            Vector3::new(7.0, 40.0, 7.0),
            Vector3::new(0.0, -40.0, 0.0),
            false,
        )
        .expect("R1");
    close_position(hit.position, Vector3::new(7.0, 20.0, 7.0));
    close_position(hit.normal, Vector3::Y_AXIS);
    close(hit.distance, 20.0);
    assert_eq!(hit.material, Material::Water);
    assert_eq!(hit.surface, SurfaceKind::Water);

    let hit = terrain
        .raycast(
            Vector3::new(7.0, 40.0, 7.0),
            Vector3::new(0.0, -40.0, 0.0),
            true,
        )
        .expect("R2");
    close_position(hit.position, Vector3::new(7.0, 16.0, 7.0));
    close_position(hit.normal, Vector3::Y_AXIS);
    close(hit.distance, 24.0);
    assert_eq!(hit.material, Material::Grass);

    assert!(
        terrain
            .raycast(
                Vector3::new(7.0, 40.0, 7.0),
                Vector3::new(0.0, -10.0, 0.0),
                false
            )
            .is_none(),
        "R3"
    );

    let hit = terrain
        .raycast(
            Vector3::new(40.0, 8.0, 7.0),
            Vector3::new(-40.0, 0.0, 0.0),
            false,
        )
        .expect("R4");
    close_position(hit.position, Vector3::new(16.0, 8.0, 7.0));
    close_position(hit.normal, Vector3::X_AXIS);
    close(hit.distance, 24.0);
    assert_eq!(hit.material, Material::Grass);

    assert!(
        terrain
            .raycast(
                Vector3::new(7.0, 8.0, 7.0),
                Vector3::new(0.0, -40.0, 0.0),
                false
            )
            .is_none(),
        "R5"
    );

    let origin = Vector3::new(7.0, 40.0, 7.0);
    let direction = Vector3::new(0.0, -40.0, 0.0);
    assert!(
        terrain
            .raycast_with_options(
                origin,
                direction,
                &QueryOptions {
                    can_query: false,
                    ..QueryOptions::default()
                }
            )
            .is_none(),
        "R6"
    );
    let brute = terrain
        .raycast_with_options(
            origin,
            direction,
            &QueryOptions {
                can_query: false,
                brute_force_all_slow: true,
                ..QueryOptions::default()
            },
        )
        .expect("R7");
    close(brute.distance, 20.0);
    assert!(
        terrain
            .raycast_with_options(
                origin,
                direction,
                &QueryOptions {
                    respect_can_collide: true,
                    can_collide: false,
                    ..QueryOptions::default()
                }
            )
            .is_none(),
        "R8"
    );
    assert!(
        terrain
            .raycast_with_options(
                origin,
                direction,
                &QueryOptions {
                    included: false,
                    ..QueryOptions::default()
                }
            )
            .is_none(),
        "R9-R12"
    );
    assert!(
        terrain
            .raycast_with_options(
                origin,
                direction,
                &QueryOptions {
                    collision_group_collides: false,
                    ..QueryOptions::default()
                }
            )
            .is_none(),
        "R13"
    );
}

#[test]
fn block_and_sphere_cast_vectors() {
    let terrain = scene();
    let direction = Vector3::new(0.0, -40.0, 0.0);

    let hit = terrain
        .blockcast(
            CFrame::new(7.0, 40.0, 7.0),
            Vector3::ONE * 2.0,
            direction,
            false,
        )
        .expect("R14");
    close_position(hit.position, Vector3::new(7.0, 20.0, 7.0));
    close_position(hit.normal, Vector3::Y_AXIS);
    close(hit.distance, 19.0);
    assert_eq!(hit.material, Material::Water);

    let hit = terrain
        .blockcast(
            CFrame::new(7.0, 40.0, 7.0),
            Vector3::ONE * 2.0,
            direction,
            true,
        )
        .expect("R15");
    close_position(hit.position, Vector3::new(7.0, 16.0, 7.0));
    close_position(hit.normal, Vector3::Y_AXIS);
    close(hit.distance, 23.0);
    assert_eq!(hit.material, Material::Grass);

    let hit = terrain
        .spherecast(Vector3::new(7.0, 40.0, 7.0), 1.0, direction, false)
        .expect("R16");
    close_position(hit.position, Vector3::new(7.0, 20.0, 7.0));
    close_position(hit.normal, Vector3::Y_AXIS);
    close(hit.distance, 19.0);
    assert_eq!(hit.material, Material::Water);

    let hit = terrain
        .spherecast(Vector3::new(7.0, 40.0, 7.0), 1.0, direction, true)
        .expect("R17");
    close_position(hit.position, Vector3::new(7.0, 16.0, 7.0));
    close_position(hit.normal, Vector3::Y_AXIS);
    close(hit.distance, 23.0);
    assert_eq!(hit.material, Material::Grass);
}

#[test]
fn overlap_helpers() {
    let terrain = scene();
    assert!(terrain.overlaps(
        Region3::new(Vector3::new(4.0, 4.0, 4.0), Vector3::new(8.0, 8.0, 8.0)),
        false
    ));
    assert!(!terrain.overlaps(
        Region3::new(
            Vector3::new(100.0, 100.0, 100.0),
            Vector3::new(104.0, 104.0, 104.0)
        ),
        true
    ));
    let water_only = Region3::new(Vector3::new(4.0, 17.0, 4.0), Vector3::new(8.0, 19.0, 8.0));
    assert!(!terrain.overlaps_solid(water_only));
    assert!(terrain.overlaps_water(water_only));
    assert!(terrain.overlaps(water_only, true));
    assert!(!terrain.overlaps(water_only, false));
}

#[test]
fn surface_nets_meshing() {
    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Grass,
        )
        .expect("cell");
    let mesh = terrain.solid_mesh();
    assert_eq!(mesh.triangles.len(), 12, "one voxel is a closed box");
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        assert_eq!(triangle.material, Material::Grass);
        close(triangle.normal.magnitude(), 1.0);
        for position in mesh.triangle_positions(index).expect("positions") {
            assert!((0.0..=4.0).contains(&position.x));
            assert!((0.0..=4.0).contains(&position.y));
            assert!((0.0..=4.0).contains(&position.z));
        }
    }
    for vertex in &mesh.vertices {
        assert_eq!(vertex.material, Material::Grass);
        assert_eq!(vertex.material_weights.len(), 1);
        close(vertex.material_weights[0].1, 1.0);
        close(vertex.normal.magnitude(), 1.0);
    }
    assert!(terrain.water_mesh().is_empty());

    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Water,
        )
        .expect("water cell");
    assert!(terrain.solid_mesh().is_empty());
    let water = terrain.water_mesh();
    assert!(!water.is_empty());
    assert!(
        water
            .triangles
            .iter()
            .all(|triangle| triangle.material == Material::Water)
    );
    assert!(
        water
            .vertices
            .iter()
            .all(|vertex| vertex.material == Material::Water)
    );

    let chunk = terrain.solid_chunk_mesh(rbx_math::Vector3int16::new(0, 0, 0));
    assert!(chunk.is_empty());
    let water_chunk = terrain.water_chunk_mesh(rbx_math::Vector3int16::new(0, 0, 0));
    assert_eq!(water_chunk.triangles.len(), 12);
    let far = terrain.water_chunk_mesh(rbx_math::Vector3int16::new(5, 5, 5));
    assert!(far.is_empty());
}

#[test]
fn surface_nets_flat_top_and_material_blend() {
    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(8.0, 2.0, 8.0),
            Vector3::new(16.0, 4.0, 16.0),
            Material::Grass,
        )
        .expect("slab");
    let mesh = terrain.solid_mesh();
    assert!(!mesh.is_empty());
    let mut top_triangles = 0;
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        if triangle.normal.y > 0.99 {
            let positions = mesh.triangle_positions(index).expect("positions");
            for position in positions {
                close(position.y, 4.0);
            }
            top_triangles += 1;
        }
    }
    assert!(top_triangles > 0, "the flat top emits horizontal triangles");
    let highest = mesh
        .vertices
        .iter()
        .map(|vertex| vertex.position.y)
        .fold(f32::MIN, f32::max);
    close(highest, 4.0);

    let mut terrain = Terrain::new();
    terrain
        .write_voxels(
            Region3::new(Vector3::ZERO, Vector3::new(8.0, 4.0, 4.0)),
            4.0,
            &VoxelData::new(
                [2, 1, 1],
                vec![Material::Grass, Material::Sand],
                vec![1.0, 1.0],
            )
            .expect("data"),
        )
        .expect("two cells");
    let mesh = terrain.solid_mesh();
    let blended = mesh
        .vertices
        .iter()
        .find(|vertex| vertex.material_weights.len() == 2)
        .expect("a vertex blends both materials");
    close(blended.material_weights[0].1, 0.5);
    close(blended.material_weights[1].1, 0.5);
    assert_eq!(blended.material, Material::Grass);
}

fn build_two_cells() -> Terrain {
    let mut terrain = Terrain::new();
    terrain
        .write_voxels(
            Region3::new(Vector3::ZERO, Vector3::new(8.0, 4.0, 4.0)),
            4.0,
            &VoxelData::new(
                [2, 1, 1],
                vec![Material::Grass, Material::Sand],
                vec![1.0, 0.5],
            )
            .expect("data"),
        )
        .expect("write");
    terrain
}

#[test]
fn serialisation_round_trips() {
    let empty = Terrain::from_serialized(&TerrainSerialized::default());
    assert_eq!(empty.count_cells(), 0);
    assert!(empty.is_editable());
    let saved = empty.to_serialized();
    assert!(
        !saved.smooth_grid.is_empty(),
        "an empty writer emits a header"
    );
    let reloaded = Terrain::from_serialized(&saved);
    assert_eq!(reloaded.count_cells(), 0);

    let terrain = build_two_cells();
    let saved = terrain.to_serialized();
    let loaded = Terrain::from_serialized(&saved);
    assert_eq!(loaded.count_cells(), 2);
    let read = loaded
        .read_voxels(
            Region3::new(Vector3::ZERO, Vector3::new(8.0, 4.0, 4.0)),
            4.0,
        )
        .expect("read");
    assert_eq!(read.materials(), &[Material::Grass, Material::Sand]);
    assert_eq!(read.occupancies(), &[1.0, 0.5]);
    assert_eq!(
        loaded.to_serialized().smooth_grid,
        saved.smooth_grid,
        "our encoding is canonical"
    );

    let mut mixed = Terrain::new();
    mixed
        .write_voxel_channels(
            Region3::new(Vector3::ZERO, Vector3::new(4.0, 4.0, 4.0)),
            4.0,
            &rbx_terrain::ChannelWrite {
                solid_material: Some(vec![Material::Slate]),
                solid_occupancy: Some(vec![0.25]),
                liquid_occupancy: Some(vec![0.75]),
                ..rbx_terrain::ChannelWrite::default()
            },
        )
        .expect("mixed");
    mixed
        .write_voxel_channels(
            Region3::new(Vector3::ZERO, Vector3::new(4.0, 4.0, 4.0)),
            4.0,
            &rbx_terrain::ChannelWrite {
                solid_material_index: Some(vec![7]),
                ..rbx_terrain::ChannelWrite::default()
            },
        )
        .expect("slot");
    let saved = mixed.to_serialized();
    let loaded = Terrain::from_serialized(&saved);
    let channels = loaded
        .read_voxel_channels(
            Region3::new(Vector3::ZERO, Vector3::new(4.0, 4.0, 4.0)),
            4.0,
            &[
                VoxelChannel::SolidMaterial,
                VoxelChannel::SolidMaterialIndex,
                VoxelChannel::SolidOccupancy,
                VoxelChannel::LiquidOccupancy,
            ],
        )
        .expect("channels");
    assert_eq!(
        channels.get(VoxelChannel::SolidMaterial),
        Some(&rbx_terrain::ChannelData::Materials(vec![Material::Slate]))
    );
    assert_eq!(
        channels.get(VoxelChannel::SolidMaterialIndex),
        Some(&rbx_terrain::ChannelData::Indices(vec![7]))
    );
    assert_eq!(
        channels.get(VoxelChannel::SolidOccupancy),
        Some(&rbx_terrain::ChannelData::Occupancies(vec![0.25]))
    );
    assert_eq!(
        channels.get(VoxelChannel::LiquidOccupancy),
        Some(&rbx_terrain::ChannelData::Occupancies(vec![0.75]))
    );

    let opaque = b"keep these bytes".to_vec();
    let serialized = TerrainSerialized {
        smooth_grid: opaque.clone(),
        ..TerrainSerialized::default()
    };
    let terrain = Terrain::from_serialized(&serialized);
    assert!(!terrain.is_editable());
    assert_eq!(terrain.count_cells(), 0);
    assert_eq!(terrain.to_serialized().smooth_grid, opaque);
    assert!(matches!(
        terrain.clone().fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Grass
        ),
        Err(TerrainError::OpaqueStorage)
    ));
    assert_eq!(terrain.to_serialized().smooth_grid, opaque);

    let mut version_two = build_two_cells().to_serialized().smooth_grid;
    version_two[4] = 2;
    let terrain = Terrain::from_serialized(&TerrainSerialized {
        smooth_grid: version_two.clone(),
        ..TerrainSerialized::default()
    });
    assert!(!terrain.is_editable());
    assert_eq!(terrain.to_serialized().smooth_grid, version_two);

    let short_colors = vec![7_u8; 68];
    let terrain = Terrain::from_serialized(&TerrainSerialized {
        material_colors: short_colors.clone(),
        ..TerrainSerialized::default()
    });
    let grass = terrain
        .get_material_color(Material::Grass)
        .expect("default");
    close(grass.r, 106.0 / 255.0);
    assert_eq!(terrain.to_serialized().material_colors, short_colors);

    let terrain = Terrain::from_serialized(&TerrainSerialized {
        voxel_grid_asset_content_map: b"expanded".to_vec(),
        smooth_grid: b"header".to_vec(),
        ..TerrainSerialized::default()
    });
    assert!(!terrain.is_editable());
    assert_eq!(terrain.count_cells(), 0);
    let saved = terrain.to_serialized();
    assert_eq!(saved.voxel_grid_asset_content_map, b"expanded".to_vec());
    assert_eq!(saved.smooth_grid, b"header".to_vec());
    assert!(terrain.clone().clear().is_err());

    assert_eq!(default_material_colors().len(), 69);
    assert_eq!(encode_occupancy(0.5).map(decode_occupancy), Some(0.5));
}
