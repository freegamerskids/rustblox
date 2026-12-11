//! Spec vectors for coordinates, fills, region I/O, water and colours.

use std::f32::consts::PI;

use base64::Engine;
use rbx_math::{CFrame, Color3, Region3, Region3int16, Vector3, Vector3int16};
use rbx_terrain::{
    CELL_SIZE, ChannelData, ChannelWrite, CollisionShape, MAX_EXTENTS, Material, Terrain,
    TerrainError, Voxel, VoxelChannel, VoxelData, cell_center_to_world, cell_corner_to_world,
    decode_occupancy, encode_occupancy, world_to_cell,
};

fn cell(x: i32, y: i32, z: i32) -> Vector3int16 {
    Vector3int16::new(x as i16, y as i16, z as i16)
}

fn voxel(terrain: &Terrain, x: i32, y: i32, z: i32) -> Voxel {
    terrain.voxel_at(cell(x, y, z))
}

fn close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 1.0e-6,
        "expected {expected}, got {actual}"
    );
}

fn close_position(actual: Vector3, expected: Vector3) {
    assert!(
        (actual - expected).magnitude() <= 1.0e-4,
        "expected {expected:?}, got {actual:?}"
    );
}

fn assert_voxel(
    terrain: &Terrain,
    x: i32,
    y: i32,
    z: i32,
    material: Material,
    solid: f32,
    liquid: f32,
) {
    let value = voxel(terrain, x, y, z);
    assert_eq!(value.solid_material(), material, "cell ({x},{y},{z})");
    close(value.solid_occupancy(), solid);
    close(value.liquid_occupancy(), liquid);
}

fn solid_cells(terrain: &Terrain) -> Vec<[i32; 3]> {
    let mut cells = Vec::new();
    for x in -8..=8 {
        for y in -8..=8 {
            for z in -8..=8 {
                if voxel(terrain, x, y, z).is_solid() {
                    cells.push([x, y, z]);
                }
            }
        }
    }
    cells
}

fn product(xs: &[i32], ys: &[i32], zs: &[i32]) -> Vec<[i32; 3]> {
    let mut values = Vec::new();
    for x in xs {
        for y in ys {
            for z in zs {
                values.push([*x, *y, *z]);
            }
        }
    }
    values
}

fn region(minimum: Vector3, maximum: Vector3) -> Region3 {
    Region3::new(minimum, maximum)
}

fn single_region() -> Region3 {
    region(Vector3::ZERO, Vector3::ONE * 4.0)
}

fn write_one(terrain: &mut Terrain, material: Material, occupancy: f32) {
    let data = VoxelData::new([1, 1, 1], vec![material], vec![occupancy]).expect("valid data");
    terrain
        .write_voxels(single_region(), 4.0, &data)
        .expect("write");
}

fn read_one(terrain: &Terrain) -> (Material, f32) {
    let data = terrain.read_voxels(single_region(), 4.0).expect("read");
    (data.materials()[0], data.occupancies()[0])
}

#[test]
fn coordinates_and_extents() {
    assert_eq!(
        cell_corner_to_world(cell(0, 0, 0)),
        Vector3::new(0.0, 0.0, 0.0)
    );
    assert_eq!(
        cell_corner_to_world(cell(-1, 2, 3)),
        Vector3::new(-4.0, 8.0, 12.0)
    );
    assert_eq!(
        cell_center_to_world(cell(0, 0, 0)),
        Vector3::new(2.0, 2.0, 2.0)
    );
    assert_eq!(
        cell_center_to_world(cell(-1, 2, 3)),
        Vector3::new(-2.0, 10.0, 14.0)
    );
    assert_eq!(world_to_cell(Vector3::new(2.0, 2.0, 2.0)), cell(0, 0, 0));
    assert_eq!(
        world_to_cell(Vector3::new(-0.001, 3.999, 4.0)),
        cell(-1, 0, 1)
    );
    assert_eq!(world_to_cell(Vector3::new(-4.0, 0.0, 8.0)), cell(-1, 0, 2));
    assert_eq!(MAX_EXTENTS.min, cell(-32000, -32000, -32000));
    assert_eq!(MAX_EXTENTS.max, cell(32000, 32000, 32000));
    assert_eq!(CELL_SIZE, 4.0);

    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Grass,
        )
        .expect("fill");
    assert_eq!(
        terrain.world_to_cell_prefer_solid(Vector3::new(4.0, 2.0, 2.0)),
        cell(0, 0, 0)
    );
    assert_eq!(
        terrain.world_to_cell_prefer_empty(Vector3::new(4.0, 2.0, 2.0)),
        cell(1, 0, 0)
    );
    assert_eq!(
        terrain.world_to_cell_prefer_empty(Vector3::new(0.0, 0.0, 0.0)),
        cell(-1, -1, -1)
    );
    assert_eq!(
        terrain.world_to_cell_prefer_solid(Vector3::new(0.0, 0.0, 0.0)),
        cell(0, 0, 0)
    );
}

#[test]
fn fill_block_vectors() {
    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Grass,
        )
        .expect("B1");
    assert_eq!(solid_cells(&terrain), vec![[0, 0, 0]]);
    assert_eq!(terrain.count_cells(), 1);
    assert_voxel(&terrain, 0, 0, 0, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 1, 0, 0, Material::Air, 0.0, 0.0);

    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 8.0,
            Material::Grass,
        )
        .expect("B2");
    assert_eq!(solid_cells(&terrain), product(&[-1, 0], &[-1, 0], &[-1, 0]));
    assert_eq!(terrain.count_cells(), 8);
    assert_voxel(&terrain, -1, -1, -1, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 1, 1, 1, Material::Air, 0.0, 0.0);

    let mut terrain = Terrain::new();
    let rotated = CFrame::new(2.0, 2.0, 2.0) * CFrame::angles(0.0, PI / 4.0, 0.0);
    terrain
        .fill_block(rotated, Vector3::ONE * 8.0, Material::Grass)
        .expect("B3");
    let expected = vec![
        [0, 0, 0],
        [1, 0, 0],
        [-1, 0, 0],
        [0, 0, -1],
        [0, 0, 1],
        [0, -1, 0],
        [1, -1, 0],
        [-1, -1, 0],
        [0, -1, -1],
        [0, -1, 1],
    ]
    .into_iter()
    .collect::<std::collections::BTreeSet<_>>()
    .into_iter()
    .collect::<Vec<_>>();
    assert_eq!(solid_cells(&terrain), expected);
    assert_eq!(terrain.count_cells(), 10);

    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(4.0, 4.0, 4.0),
            Vector3::ONE * 5.0,
            Material::Grass,
        )
        .expect("B4");
    assert_eq!(solid_cells(&terrain), product(&[0, 1], &[0, 1], &[0, 1]));
    assert_eq!(terrain.count_cells(), 8);
    assert_voxel(&terrain, 1, 1, 1, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 2, 2, 2, Material::Air, 0.0, 0.0);

    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Grass,
        )
        .expect("B5a");
    terrain
        .fill_block(
            CFrame::new(6.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Sand,
        )
        .expect("B5b");
    assert_eq!(solid_cells(&terrain), vec![[0, 0, 0], [1, 0, 0]]);
    assert_voxel(&terrain, 0, 0, 0, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 1, 0, 0, Material::Sand, 1.0, 0.0);

    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Sand,
        )
        .expect("B6");
    assert_voxel(&terrain, 0, 0, 0, Material::Sand, 1.0, 0.0);
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Air,
        )
        .expect("B7");
    assert_eq!(terrain.count_cells(), 1); // the Sand cell at x = 1 remains
    assert_eq!(solid_cells(&terrain), vec![[1, 0, 0]]);

    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Grass,
        )
        .expect("B7 start");
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Air,
        )
        .expect("B7");
    assert_eq!(terrain.count_cells(), 0);
    assert_eq!(solid_cells(&terrain), Vec::<[i32; 3]>::new());
}

#[test]
fn fill_ball_vectors() {
    let mut terrain = Terrain::new();
    terrain
        .fill_ball(Vector3::new(2.0, 2.0, 2.0), 4.0, Material::Rock)
        .expect("L1");
    assert_eq!(solid_cells(&terrain), vec![[0, 0, 0]]);
    assert_voxel(&terrain, 0, 0, 0, Material::Rock, 1.0, 0.0);
    assert_voxel(&terrain, 1, 0, 0, Material::Air, 0.0, 0.0);

    let mut terrain = Terrain::new();
    terrain
        .fill_ball(Vector3::new(2.0, 2.0, 2.0), 6.0, Material::Rock)
        .expect("L2");
    assert_eq!(terrain.count_cells(), 19);
    assert_voxel(&terrain, 0, 0, 0, Material::Rock, 1.0, 0.0);
    assert_voxel(&terrain, 1, 1, 0, Material::Rock, 1.0, 0.0);
    assert_voxel(&terrain, 1, 1, 1, Material::Air, 0.0, 0.0);
    assert_voxel(&terrain, -1, 0, 0, Material::Rock, 1.0, 0.0);

    let mut terrain = Terrain::new();
    terrain
        .fill_ball(Vector3::new(4.0, 4.0, 4.0), 2.0, Material::Sand)
        .expect("L3");
    assert_eq!(terrain.count_cells(), 0);

    assert!(matches!(
        terrain.fill_ball(Vector3::ZERO, 813.0, Material::Rock),
        Err(TerrainError::FillTooLarge { .. })
    ));
}

#[test]
fn fill_cylinder_vectors() {
    let mut terrain = Terrain::new();
    terrain
        .fill_cylinder(CFrame::new(2.0, 2.0, 2.0), 8.0, 5.0, Material::Rock)
        .expect("C1");
    assert_eq!(
        solid_cells(&terrain),
        vec![
            [-1, -1, 0],
            [-1, 0, 0],
            [0, -1, -1],
            [0, -1, 0],
            [0, -1, 1],
            [0, 0, -1],
            [0, 0, 0],
            [0, 0, 1],
            [1, -1, 0],
            [1, 0, 0],
        ]
    );
    assert_voxel(&terrain, 0, 0, 0, Material::Rock, 1.0, 0.0);
    assert_voxel(&terrain, -1, -1, 1, Material::Air, 0.0, 0.0);

    let mut terrain = Terrain::new();
    terrain
        .fill_cylinder(CFrame::new(2.0, 2.0, 2.0), 4.0, 5.0, Material::Rock)
        .expect("C2");
    assert_eq!(terrain.count_cells(), 5);
    assert_eq!(
        solid_cells(&terrain),
        vec![[-1, 0, 0], [0, 0, -1], [0, 0, 0], [0, 0, 1], [1, 0, 0],]
    );

    let mut terrain = Terrain::new();
    terrain
        .fill_cylinder(CFrame::new(2.0, 2.0, 2.0), 8.0, 4.0, Material::Rock)
        .expect("C3");
    assert_eq!(terrain.count_cells(), 2);
    assert_eq!(solid_cells(&terrain), vec![[0, -1, 0], [0, 0, 0]]);
}

#[test]
fn fill_wedge_vectors() {
    let mut terrain = Terrain::new();
    terrain
        .fill_wedge(
            CFrame::new(4.0, 4.0, 4.0),
            Vector3::ONE * 12.0,
            Material::Grass,
        )
        .expect("W1");
    assert_eq!(
        solid_cells(&terrain),
        vec![
            [-1, -1, 0],
            [-1, -1, 1],
            [-1, 0, 1],
            [0, -1, 0],
            [0, -1, 1],
            [0, 0, 1],
            [1, -1, 0],
            [1, -1, 1],
            [1, 0, 1],
        ]
    );
    assert_eq!(terrain.count_cells(), 9);
    assert_voxel(&terrain, 0, 0, 1, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 0, 0, 0, Material::Air, 0.0, 0.0);
    assert_voxel(&terrain, 1, 1, 0, Material::Air, 0.0, 0.0);
    assert_voxel(&terrain, -1, 1, 1, Material::Air, 0.0, 0.0);

    let mut terrain = Terrain::new();
    terrain
        .fill_wedge(
            CFrame::new(4.0, 4.0, 4.0),
            Vector3::ONE * 8.0,
            Material::Grass,
        )
        .expect("W2");
    assert_eq!(solid_cells(&terrain), vec![[0, 0, 1], [1, 0, 1]]);

    let mut terrain = Terrain::new();
    terrain
        .fill_wedge(
            CFrame::new(4.0, 3.0, 4.0),
            Vector3::ONE * 8.0,
            Material::Grass,
        )
        .expect("W3");
    assert_eq!(solid_cells(&terrain), vec![[0, 0, 1], [1, 0, 1]]);
}

#[test]
fn fill_region_and_clear_vectors() {
    let mut terrain = Terrain::new();
    terrain
        .fill_region(
            region(Vector3::ZERO, Vector3::ONE * 8.0),
            4.0,
            Material::Grass,
        )
        .expect("R1");
    assert_eq!(solid_cells(&terrain), product(&[0, 1], &[0, 1], &[0, 1]));
    assert_eq!(terrain.count_cells(), 8);
    assert!(matches!(
        terrain.fill_region(
            region(Vector3::ZERO, Vector3::ONE * 8.0),
            3.0,
            Material::Grass
        ),
        Err(TerrainError::ResolutionNotFour)
    ));
    assert!(matches!(
        terrain.fill_region(
            region(Vector3::new(1.0, 0.0, 0.0), Vector3::new(9.0, 8.0, 8.0)),
            4.0,
            Material::Grass
        ),
        Err(TerrainError::UnalignedRegion)
    ));
    assert!(matches!(
        terrain.fill_region(
            region(Vector3::new(0.0, 0.0, 0.0), Vector3::new(0.0, 8.0, 8.0)),
            4.0,
            Material::Grass
        ),
        Err(TerrainError::EmptyExtents)
    ));
    terrain.clear().expect("R5");
    assert_eq!(terrain.count_cells(), 0);
    let data = terrain
        .read_voxels(region(Vector3::ZERO, Vector3::ONE * 8.0), 4.0)
        .expect("R5 read");
    assert!(
        data.materials()
            .iter()
            .all(|material| *material == Material::Air)
    );
}

#[test]
fn read_write_voxel_vectors() {
    let mut terrain = Terrain::new();
    let data = VoxelData::new(
        [2, 1, 1],
        vec![Material::Grass, Material::Sand],
        vec![1.0, 0.5],
    )
    .expect("V1 data");
    terrain
        .write_voxels(
            region(Vector3::ZERO, Vector3::new(8.0, 4.0, 4.0)),
            4.0,
            &data,
        )
        .expect("V1");
    assert_voxel(&terrain, 0, 0, 0, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 1, 0, 0, Material::Sand, 0.5, 0.0);
    assert_eq!(terrain.count_cells(), 2);

    let read = terrain
        .read_voxels(region(Vector3::ZERO, Vector3::new(8.0, 4.0, 4.0)), 4.0)
        .expect("V2");
    assert_eq!(read.size(), [2, 1, 1]);
    assert_eq!(read.materials(), &[Material::Grass, Material::Sand]);
    assert_eq!(read.occupancies(), &[1.0, 0.5]);

    write_one(&mut terrain, Material::Grass, 0.3);
    assert_eq!(read_one(&terrain), (Material::Grass, 0.30078125));
    write_one(&mut terrain, Material::Grass, 0.001);
    assert_eq!(read_one(&terrain), (Material::Grass, 0.00390625));
    write_one(&mut terrain, Material::Grass, 0.0);
    assert_eq!(read_one(&terrain), (Material::Air, 0.0));
    write_one(&mut terrain, Material::Grass, -1.0);
    assert_eq!(read_one(&terrain), (Material::Air, 0.0));
    write_one(&mut terrain, Material::Grass, 2.0);
    assert_eq!(read_one(&terrain), (Material::Grass, 1.0));

    write_one(&mut terrain, Material::Water, 0.5);
    assert_eq!(read_one(&terrain), (Material::Water, 0.5));
    let channels = terrain
        .read_voxel_channels(
            single_region(),
            4.0,
            &[
                VoxelChannel::SolidMaterial,
                VoxelChannel::SolidOccupancy,
                VoxelChannel::LiquidOccupancy,
            ],
        )
        .expect("V9");
    assert_eq!(
        channels.get(VoxelChannel::SolidMaterial),
        Some(&ChannelData::Materials(vec![Material::Air]))
    );
    assert_eq!(
        channels.get(VoxelChannel::SolidOccupancy),
        Some(&ChannelData::Occupancies(vec![0.0]))
    );
    assert_eq!(
        channels.get(VoxelChannel::LiquidOccupancy),
        Some(&ChannelData::Occupancies(vec![0.5]))
    );

    let mut terrain = Terrain::new();
    let write = ChannelWrite {
        solid_material: Some(vec![Material::Grass]),
        solid_occupancy: Some(vec![0.5]),
        liquid_occupancy: Some(vec![1.0]),
        ..ChannelWrite::default()
    };
    terrain
        .write_voxel_channels(single_region(), 4.0, &write)
        .expect("V10");
    let channels = terrain
        .read_voxel_channels(
            single_region(),
            4.0,
            &[
                VoxelChannel::SolidMaterial,
                VoxelChannel::SolidOccupancy,
                VoxelChannel::LiquidOccupancy,
            ],
        )
        .expect("V10 read");
    assert_eq!(
        channels.get(VoxelChannel::SolidMaterial),
        Some(&ChannelData::Materials(vec![Material::Grass]))
    );
    assert_eq!(
        channels.get(VoxelChannel::SolidOccupancy),
        Some(&ChannelData::Occupancies(vec![0.5]))
    );
    assert_eq!(
        channels.get(VoxelChannel::LiquidOccupancy),
        Some(&ChannelData::Occupancies(vec![0.5]))
    );

    assert!(matches!(
        VoxelData::new([2, 1, 1], vec![Material::Grass], vec![1.0]),
        Err(TerrainError::ArrayLength { .. })
    ));
    let mut terrain = Terrain::new();
    let mismatched = VoxelData::new([1, 1, 1], vec![Material::Grass], vec![1.0]).expect("V11");
    assert!(matches!(
        terrain.write_voxels(
            region(Vector3::ZERO, Vector3::new(8.0, 4.0, 4.0)),
            4.0,
            &mismatched
        ),
        Err(TerrainError::DimensionMismatch { .. })
    ));
    assert_eq!(terrain.count_cells(), 0);

    let mut terrain = Terrain::new();
    terrain
        .fill_ball(Vector3::new(2.0, 2.0, 2.0), 6.0, Material::Rock)
        .expect("V12 scene");
    let read = terrain
        .read_voxels(
            region(Vector3::new(-4.0, -4.0, -4.0), Vector3::new(8.0, 8.0, 8.0)),
            4.0,
        )
        .expect("V12");
    assert_eq!(read.size(), [3, 3, 3]);
    for x in 0..3 {
        for y in 0..3 {
            for z in 0..3 {
                let corner = (x == 0 || x == 2) && (y == 0 || y == 2) && (z == 0 || z == 2);
                let expected = if corner {
                    Material::Air
                } else {
                    Material::Rock
                };
                assert_eq!(read.material(x, y, z), Some(expected));
            }
        }
    }

    let mut terrain = Terrain::new();
    let data = VoxelData::new(
        [2, 1, 1],
        vec![Material::Grass, Material::Sand],
        vec![1.0, 0.5],
    )
    .expect("V13 data");
    terrain
        .write_voxels(
            region(Vector3::ZERO, Vector3::new(8.0, 4.0, 4.0)),
            4.0,
            &data,
        )
        .expect("V13 write");
    let read = terrain.read_voxels(single_region(), 4.0).expect("V13");
    assert_eq!(read.size(), [1, 1, 1]);
    assert_eq!(read.material(0, 0, 0), Some(Material::Grass));
    assert_eq!(read.occupancy(0, 0, 0), Some(1.0));
}

#[test]
fn water_channels_and_replace_material_vectors() {
    let mut terrain = Terrain::new();
    write_one(&mut terrain, Material::Water, 0.25);
    assert_eq!(read_one(&terrain), (Material::Water, 0.25));
    let index = terrain
        .read_voxel_channels(single_region(), 4.0, &[VoxelChannel::SolidMaterialIndex])
        .expect("W5");
    assert_eq!(
        index.get(VoxelChannel::SolidMaterialIndex),
        Some(&ChannelData::Indices(vec![0]))
    );

    write_one(&mut terrain, Material::Air, 0.0);
    let channels = terrain
        .read_voxel_channels(single_region(), 4.0, &VoxelChannel::ALL)
        .expect("W6");
    assert_eq!(
        channels.get(VoxelChannel::SolidMaterial),
        Some(&ChannelData::Materials(vec![Material::Air]))
    );
    assert_eq!(
        channels.get(VoxelChannel::SolidMaterialIndex),
        Some(&ChannelData::Indices(vec![0]))
    );
    assert_eq!(
        channels.get(VoxelChannel::SolidOccupancy),
        Some(&ChannelData::Occupancies(vec![0.0]))
    );
    assert_eq!(
        channels.get(VoxelChannel::LiquidOccupancy),
        Some(&ChannelData::Occupancies(vec![0.0]))
    );

    let eight = region(Vector3::ZERO, Vector3::ONE * 8.0);
    let mut terrain = Terrain::new();
    terrain
        .fill_region(eight, 4.0, Material::Grass)
        .expect("W7");
    terrain
        .replace_material(eight, 4.0, Material::Grass, Material::Sand)
        .expect("W7 replace");
    assert_eq!(terrain.count_cells(), 8);
    for x in 0..2 {
        for y in 0..2 {
            for z in 0..2 {
                assert_voxel(&terrain, x, y, z, Material::Sand, 1.0, 0.0);
            }
        }
    }
    terrain
        .replace_material(eight, 4.0, Material::Sand, Material::Air)
        .expect("W8");
    assert_eq!(terrain.count_cells(), 0);

    let mut terrain = Terrain::new();
    terrain
        .fill_region(eight, 4.0, Material::Grass)
        .expect("W9");
    terrain
        .replace_material(eight, 4.0, Material::Grass, Material::Water)
        .expect("W9 replace");
    assert_eq!(terrain.count_cells(), 8);
    for x in 0..2 {
        for y in 0..2 {
            for z in 0..2 {
                assert_voxel(&terrain, x, y, z, Material::Air, 0.0, 1.0);
            }
        }
    }

    let mut terrain = Terrain::new();
    terrain
        .replace_material(eight, 4.0, Material::Air, Material::Grass)
        .expect("W10");
    assert_eq!(terrain.count_cells(), 0);
}

#[test]
fn copy_and_paste_vectors() {
    let source_region = Region3int16::new(cell(0, 0, 0), cell(2, 1, 1));
    let build = || {
        let mut terrain = Terrain::new();
        let data = VoxelData::new(
            [2, 1, 1],
            vec![Material::Grass, Material::Sand],
            vec![1.0, 0.5],
        )
        .expect("source");
        terrain
            .write_voxels(
                region(Vector3::ZERO, Vector3::new(8.0, 4.0, 4.0)),
                4.0,
                &data,
            )
            .expect("source write");
        terrain
    };
    let mut terrain = build();
    let extent_copy = terrain
        .copy_region(Region3int16::new(
            cell(-32000, -32000, -32000),
            cell(32000, 32000, 32000),
        ))
        .expect("MaxExtents copy");
    assert_eq!(
        extent_copy.size_in_cells(),
        Vector3::new(64000.0, 64000.0, 64000.0)
    );
    let snapshot = terrain.copy_region(source_region).expect("P1");
    assert_eq!(snapshot.extents_min(), cell(0, 0, 0));
    assert_eq!(snapshot.extents_max(), cell(2, 1, 1));
    assert_eq!(snapshot.size_in_cells(), Vector3::new(2.0, 1.0, 1.0));
    assert!(snapshot.is_smooth());

    terrain.clear().expect("P2 clear");
    terrain
        .paste_region(&snapshot, cell(4, 0, 0), false)
        .expect("P2 paste");
    assert_voxel(&terrain, 4, 0, 0, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 5, 0, 0, Material::Sand, 0.5, 0.0);
    assert_eq!(terrain.count_cells(), 2);

    terrain
        .fill_block(
            CFrame::new(18.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Rock,
        )
        .expect("P3 set");
    terrain
        .paste_region(&snapshot, cell(4, 0, 0), false)
        .expect("P3 paste");
    assert_voxel(&terrain, 4, 0, 0, Material::Grass, 1.0, 0.0);

    terrain
        .fill_block(
            CFrame::new(18.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Rock,
        )
        .expect("P4 set");
    terrain
        .paste_region(&snapshot, cell(4, 0, 0), true)
        .expect("P4 paste");
    assert_voxel(&terrain, 4, 0, 0, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 5, 0, 0, Material::Sand, 0.5, 0.0);

    let mut terrain = build();
    let sparse = terrain
        .copy_region(Region3int16::new(cell(0, 0, 0), cell(1, 1, 2)))
        .expect("P5 copy");
    terrain
        .fill_block(
            CFrame::new(42.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Rock,
        )
        .expect("P5 cell 0");
    terrain
        .fill_block(
            CFrame::new(42.0, 2.0, 6.0),
            Vector3::ONE * 4.0,
            Material::Rock,
        )
        .expect("P5 cell 1");
    terrain
        .paste_region(&sparse, cell(10, 0, 0), false)
        .expect("P5 keep");
    assert_voxel(&terrain, 10, 0, 0, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 10, 0, 1, Material::Rock, 1.0, 0.0);
    terrain
        .paste_region(&sparse, cell(10, 0, 0), true)
        .expect("P5 clear");
    assert_voxel(&terrain, 10, 0, 0, Material::Grass, 1.0, 0.0);
    assert_voxel(&terrain, 10, 0, 1, Material::Air, 0.0, 0.0);

    let mut terrain = build();
    let out_of_bounds = terrain.paste_region(&snapshot, cell(31999, 0, 0), true);
    assert!(matches!(
        out_of_bounds,
        Err(TerrainError::OutsideMaxExtents)
    ));
}

#[test]
fn material_color_vectors() {
    use rbx_terrain::MATERIAL_COLORS_LEN;

    let terrain = Terrain::new();
    let bytes = terrain.material_colors_bytes();
    assert_eq!(bytes.len(), MATERIAL_COLORS_LEN);
    assert_eq!(&bytes[0..6], &[0, 0, 0, 0, 0, 0]);
    assert_eq!(&bytes[6..9], &[0x6A, 0x7F, 0x3F]);
    assert_eq!(&bytes[9..12], &[0x3F, 0x7F, 0x6B]);
    assert_eq!(&bytes[66..69], &[0x94, 0x94, 0x8C]);
    let grass = terrain.get_material_color(Material::Grass).expect("M6");
    close(grass.r, 106.0 / 255.0);
    close(grass.g, 127.0 / 255.0);
    close(grass.b, 63.0 / 255.0);

    let mut terrain = Terrain::new();
    terrain
        .set_material_color(Material::Grass, Color3::from_rgb(1.0, 2.0, 3.0))
        .expect("M7");
    let bytes = terrain.material_colors_bytes();
    assert_eq!(&bytes[6..9], &[0x01, 0x02, 0x03]);
    assert!(matches!(
        terrain.get_material_color(Material::Water),
        Err(TerrainError::MaterialHasNoColor(_))
    ));
    assert!(matches!(
        terrain.get_material_color(Material::Air),
        Err(TerrainError::MaterialHasNoColor(_))
    ));
    assert!(matches!(
        terrain.get_material_color(Material::Marble),
        Err(TerrainError::MaterialHasNoColor(_))
    ));

    terrain
        .set_material_color(Material::Grass, Color3::new(0.5, 0.5, 0.5))
        .expect("M11");
    assert_eq!(&terrain.material_colors_bytes()[6..9], &[0x80, 0x80, 0x80]);

    let terrain = Terrain::new();
    let encoded = base64::engine::general_purpose::STANDARD.encode(terrain.material_colors_bytes());
    assert_eq!(
        encoded,
        "AAAAAAAAan8/P39rf2Y/ilY+j35fi21PZmxvZbDqw8faiVpHOi4kHh4lZlw76JxKc3trhHtagcLgc4RKxr21zq2UlJSM"
    );
}

#[test]
fn water_property_vectors() {
    let mut terrain = Terrain::new();
    let properties = terrain.water_properties();
    assert_eq!(properties.color(), Color3::new(0.05, 0.33, 0.36));
    close(properties.transparency(), 0.3);
    close(properties.reflectance(), 1.0);
    close(properties.wave_size(), 0.15);
    close(properties.wave_speed(), 10.0);
    assert!(!properties.decoration());

    terrain.set_water_wave_size(2.0).expect("A3");
    close(terrain.water_properties().wave_size(), 1.0);
    terrain.set_water_wave_size(-1.0).expect("A4");
    close(terrain.water_properties().wave_size(), 0.0);
    terrain.set_water_wave_speed(200.0).expect("A5");
    close(terrain.water_properties().wave_speed(), 100.0);
    terrain.set_water_wave_speed(-5.0).expect("A6");
    close(terrain.water_properties().wave_speed(), 0.0);
    terrain.set_water_reflectance(2.0).expect("A7");
    close(terrain.water_properties().reflectance(), 1.0);
    terrain.set_water_transparency(-1.0).expect("A8");
    close(terrain.water_properties().transparency(), 0.0);
    terrain.set_water_transparency(1.5).expect("A9");
    close(terrain.water_properties().transparency(), 1.0);
    terrain.set_decoration(true);
    terrain.set_grass_length(0.5).expect("A10");
    assert!(terrain.water_properties().decoration());
    close(terrain.water_properties().grass_length(), 0.5);
    terrain.set_grass_length(5.0).expect("A11");
    close(terrain.water_properties().grass_length(), 1.0);
}

#[test]
fn water_queries_and_buoyancy() {
    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Water,
        )
        .expect("water cell");
    assert!(terrain.water_at(Vector3::new(2.0, 2.0, 2.0)));
    assert!(terrain.water_at(Vector3::new(2.0, 3.0, 2.0)));
    assert!(terrain.water_at(Vector3::new(2.0, 4.0, 2.0)));
    assert!(!terrain.water_at(Vector3::new(2.0, 4.1, 2.0)));
    assert!(!terrain.water_at(Vector3::new(2.0, 5.0, 2.0)));
    close(
        terrain.water_surface_y(2.0, 2.0).expect("F5 water surface"),
        4.0,
    );
    assert_eq!(terrain.water_surface_y(2.0, 10.0), None);
    assert!(!terrain.water_at(Vector3::new(1_000_000.0, 2.0, 2.0)));

    let block = CollisionShape::Block {
        cframe: CFrame::new(2.0, 2.0, 2.0),
        size: Vector3::ONE * 4.0,
    };
    close(terrain.submerged_volume(block), 64.0);
    let buoyancy = terrain.buoyancy(196.2, block, true, true).expect("F8");
    close(buoyancy.submerged_volume, 64.0);
    close(buoyancy.force.y, 12556.8);
    assert!(buoyancy.force.x == 0.0 && buoyancy.force.z == 0.0);
    close_position(buoyancy.center, Vector3::new(2.0, 2.0, 2.0));

    let force = buoyancy.force.y;
    let weight = 0.5 * 196.2 * 64.0;
    close(force - weight, 6278.4);
    let weight = 1.0 * 196.2 * 64.0;
    close(force - weight, 0.0);
    assert!(terrain.buoyancy(196.2, block, false, true).is_none());
    assert!(terrain.buoyancy(196.2, block, true, false).is_none());
}

#[test]
fn extents_clipping_and_rejection() {
    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(127998.0, 2.0, 2.0),
            Vector3::new(8.0, 4.0, 4.0),
            Material::Grass,
        )
        .expect("clipped fill succeeds");
    assert_eq!(terrain.count_cells(), 2);
    assert_voxel(&terrain, 31999, 0, 0, Material::Grass, 1.0, 0.0);
    assert!(
        terrain
            .diagnostics()
            .contains(&rbx_terrain::Diagnostic::ClippedToMaxExtents)
    );

    assert!(matches!(
        terrain.fill_ball(Vector3::new(200000.0, 0.0, 0.0), 1.0, Material::Grass),
        Err(TerrainError::OutsideMaxExtents)
    ));
    assert!(matches!(
        terrain.read_voxels(
            region(
                Vector3::new(128000.0, 0.0, 0.0),
                Vector3::new(128004.0, 4.0, 4.0)
            ),
            4.0
        ),
        Err(TerrainError::OutsideMaxExtents)
    ));
}

#[test]
fn fill_and_replace_channel_edges() {
    let mut terrain = Terrain::new();
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Grass,
        )
        .expect("solid");
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Water,
        )
        .expect("water into full solid");
    assert_voxel(&terrain, 0, 0, 0, Material::Grass, 1.0, 0.0);

    let mut terrain = Terrain::new();
    write_one(&mut terrain, Material::Sand, 0.5);
    terrain
        .fill_block(
            CFrame::new(2.0, 2.0, 2.0),
            Vector3::ONE * 4.0,
            Material::Water,
        )
        .expect("water into half solid");
    assert_voxel(&terrain, 0, 0, 0, Material::Sand, 0.5, 0.5);

    let mut terrain = Terrain::new();
    write_one(&mut terrain, Material::Water, 0.5);
    terrain
        .replace_material(single_region(), 4.0, Material::Water, Material::Sand)
        .expect("water to solid");
    assert_voxel(&terrain, 0, 0, 0, Material::Sand, 0.5, 0.0);

    write_one(&mut terrain, Material::Water, 0.25);
    terrain
        .replace_material(single_region(), 4.0, Material::Water, Material::Air)
        .expect("water to air");
    assert_eq!(terrain.count_cells(), 0);
    assert_voxel(&terrain, 0, 0, 0, Material::Air, 0.0, 0.0);
}

#[test]
fn typed_invalid_arguments() {
    let mut terrain = Terrain::new();
    assert!(matches!(
        terrain.fill_block(CFrame::IDENTITY, Vector3::ZERO, Material::Grass),
        Err(TerrainError::NonPositive(_))
    ));
    assert!(matches!(
        terrain.fill_ball(Vector3::ZERO, -1.0, Material::Grass),
        Err(TerrainError::NonPositive(_))
    ));
    assert!(matches!(
        terrain.fill_block(
            CFrame::new(f32::NAN, 0.0, 0.0),
            Vector3::ONE,
            Material::Grass
        ),
        Err(TerrainError::NonFinite(_))
    ));
    assert!(matches!(
        terrain.read_voxels(
            region(Vector3::new(1.0, 0.0, 0.0), Vector3::new(8.0, 4.0, 4.0)),
            4.0
        ),
        Err(TerrainError::UnalignedRegion)
    ));
    assert!(matches!(
        terrain.read_voxels(
            region(
                Vector3::ZERO,
                Vector3::new(4.0 * 1025.0, 4.0 * 64.0, 4.0 * 64.0)
            ),
            4.0
        ),
        Err(TerrainError::RegionTooLarge { .. })
    ));
    assert!(matches!(
        terrain.write_voxel_channels(single_region(), 4.0, &ChannelWrite::default()),
        Err(TerrainError::EmptyChannelSet)
    ));
    assert!(matches!(
        terrain.write_voxel_channels(
            single_region(),
            4.0,
            &ChannelWrite {
                solid_material: Some(vec![Material::Grass]),
                solid_material_index: Some(vec![2]),
                ..ChannelWrite::default()
            }
        ),
        Err(TerrainError::ConflictingChannels)
    ));
    assert!(matches!(
        terrain.write_voxel_channels(
            single_region(),
            4.0,
            &ChannelWrite {
                solid_material_index: Some(vec![64]),
                ..ChannelWrite::default()
            }
        ),
        Err(TerrainError::InvalidSlot(64))
    ));
    assert!(matches!(
        terrain.write_voxel_channels(
            single_region(),
            4.0,
            &ChannelWrite {
                liquid_occupancy: Some(vec![0.5, 0.5]),
                ..ChannelWrite::default()
            }
        ),
        Err(TerrainError::ArrayLength { .. })
    ));
    assert!(matches!(
        VoxelData::new([1, 1, 1], vec![Material::Grass], vec![f32::NAN]),
        Err(TerrainError::NonFiniteOccupancy)
    ));
}

#[test]
fn quantisation_samples() {
    assert_eq!(encode_occupancy(1.0), Some(255));
    assert_eq!(encode_occupancy(0.5), Some(127));
    assert_eq!(encode_occupancy(0.25), Some(63));
    assert_eq!(encode_occupancy(0.75), Some(191));
    assert_eq!(encode_occupancy(0.3), Some(76));
    assert_eq!(encode_occupancy(0.001), Some(0));
    assert_eq!(encode_occupancy(0.0), None);
    assert_eq!(encode_occupancy(1.0 / 256.0), Some(0));
    close(decode_occupancy(76), 0.30078125);
}
