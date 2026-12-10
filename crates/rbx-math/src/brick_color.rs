//! The engine's named brick-colour palette.
//!
//! The numbers, names and RGB triples below are transcribed from the Roblox
//! Creator Documentation page "BrickColor", which is published under
//! CC BY 4.0. The source and attribution are recorded in
//! `docs/spec/math-geometry.md`. This module stores the facts as a plain Rust
//! table and does not reproduce any documentation prose.

use crate::Color3;

/// The code that the engine substitutes when a brick colour cannot be
/// resolved: "Medium stone grey".
const DEFAULT_NUMBER: u16 = 194;

/// One row of the documented brick-colour palette.
struct PaletteEntry {
    number: u16,
    name: &'static str,
    rgb: [u8; 3],
    palette_index: Option<u8>,
}

/// Every brick colour named by the public palette reference, ordered by code.
///
/// Codes are not contiguous: only codes that the documentation lists have a
/// row. Exactly 128 rows carry a zero-based Studio palette index.
static PALETTE: [PaletteEntry; 208] = [
    PaletteEntry {
        number: 1,
        name: "White",
        rgb: [242, 243, 243],
        palette_index: Some(87),
    },
    PaletteEntry {
        number: 2,
        name: "Grey",
        rgb: [161, 165, 162],
        palette_index: None,
    },
    PaletteEntry {
        number: 3,
        name: "Light yellow",
        rgb: [249, 233, 153],
        palette_index: None,
    },
    PaletteEntry {
        number: 5,
        name: "Brick yellow",
        rgb: [215, 197, 154],
        palette_index: Some(109),
    },
    PaletteEntry {
        number: 6,
        name: "Light green (Mint)",
        rgb: [194, 218, 184],
        palette_index: None,
    },
    PaletteEntry {
        number: 9,
        name: "Light reddish violet",
        rgb: [232, 186, 200],
        palette_index: Some(88),
    },
    PaletteEntry {
        number: 11,
        name: "Pastel Blue",
        rgb: [128, 187, 219],
        palette_index: Some(51),
    },
    PaletteEntry {
        number: 12,
        name: "Light orange brown",
        rgb: [203, 132, 66],
        palette_index: None,
    },
    PaletteEntry {
        number: 18,
        name: "Nougat",
        rgb: [204, 142, 105],
        palette_index: Some(110),
    },
    PaletteEntry {
        number: 21,
        name: "Bright red",
        rgb: [196, 40, 28],
        palette_index: Some(68),
    },
    PaletteEntry {
        number: 22,
        name: "Med. reddish violet",
        rgb: [196, 112, 160],
        palette_index: None,
    },
    PaletteEntry {
        number: 23,
        name: "Bright blue",
        rgb: [13, 105, 172],
        palette_index: Some(21),
    },
    PaletteEntry {
        number: 24,
        name: "Bright yellow",
        rgb: [245, 205, 48],
        palette_index: Some(71),
    },
    PaletteEntry {
        number: 25,
        name: "Earth orange",
        rgb: [98, 71, 50],
        palette_index: None,
    },
    PaletteEntry {
        number: 26,
        name: "Black",
        rgb: [27, 42, 53],
        palette_index: Some(3),
    },
    PaletteEntry {
        number: 27,
        name: "Dark grey",
        rgb: [109, 110, 108],
        palette_index: None,
    },
    PaletteEntry {
        number: 28,
        name: "Dark green",
        rgb: [40, 127, 71],
        palette_index: Some(8),
    },
    PaletteEntry {
        number: 29,
        name: "Medium green",
        rgb: [161, 196, 140],
        palette_index: Some(59),
    },
    PaletteEntry {
        number: 36,
        name: "Lig. Yellowich orange",
        rgb: [243, 207, 155],
        palette_index: None,
    },
    PaletteEntry {
        number: 37,
        name: "Bright green",
        rgb: [75, 151, 75],
        palette_index: Some(25),
    },
    PaletteEntry {
        number: 38,
        name: "Dark orange",
        rgb: [160, 95, 53],
        palette_index: Some(119),
    },
    PaletteEntry {
        number: 39,
        name: "Light bluish violet",
        rgb: [193, 202, 222],
        palette_index: None,
    },
    PaletteEntry {
        number: 40,
        name: "Transparent",
        rgb: [236, 236, 236],
        palette_index: None,
    },
    PaletteEntry {
        number: 41,
        name: "Tr. Red",
        rgb: [205, 84, 75],
        palette_index: None,
    },
    PaletteEntry {
        number: 42,
        name: "Tr. Lg blue",
        rgb: [193, 223, 240],
        palette_index: None,
    },
    PaletteEntry {
        number: 43,
        name: "Tr. Blue",
        rgb: [123, 182, 232],
        palette_index: None,
    },
    PaletteEntry {
        number: 44,
        name: "Tr. Yellow",
        rgb: [247, 241, 141],
        palette_index: None,
    },
    PaletteEntry {
        number: 45,
        name: "Light blue",
        rgb: [180, 210, 228],
        palette_index: Some(63),
    },
    PaletteEntry {
        number: 47,
        name: "Tr. Flu. Reddish orange",
        rgb: [217, 133, 108],
        palette_index: None,
    },
    PaletteEntry {
        number: 48,
        name: "Tr. Green",
        rgb: [132, 182, 141],
        palette_index: None,
    },
    PaletteEntry {
        number: 49,
        name: "Tr. Flu. Green",
        rgb: [248, 241, 132],
        palette_index: None,
    },
    PaletteEntry {
        number: 50,
        name: "Phosph. White",
        rgb: [236, 232, 222],
        palette_index: None,
    },
    PaletteEntry {
        number: 100,
        name: "Light red",
        rgb: [238, 196, 182],
        palette_index: None,
    },
    PaletteEntry {
        number: 101,
        name: "Medium red",
        rgb: [218, 134, 122],
        palette_index: Some(101),
    },
    PaletteEntry {
        number: 102,
        name: "Medium blue",
        rgb: [110, 153, 202],
        palette_index: Some(20),
    },
    PaletteEntry {
        number: 103,
        name: "Light grey",
        rgb: [199, 193, 183],
        palette_index: None,
    },
    PaletteEntry {
        number: 104,
        name: "Bright violet",
        rgb: [107, 50, 124],
        palette_index: Some(44),
    },
    PaletteEntry {
        number: 105,
        name: "Br. yellowish orange",
        rgb: [226, 155, 64],
        palette_index: Some(94),
    },
    PaletteEntry {
        number: 106,
        name: "Bright orange",
        rgb: [218, 133, 65],
        palette_index: Some(83),
    },
    PaletteEntry {
        number: 107,
        name: "Bright bluish green",
        rgb: [0, 143, 156],
        palette_index: Some(2),
    },
    PaletteEntry {
        number: 108,
        name: "Earth yellow",
        rgb: [104, 92, 67],
        palette_index: None,
    },
    PaletteEntry {
        number: 110,
        name: "Bright bluish violet",
        rgb: [67, 84, 147],
        palette_index: None,
    },
    PaletteEntry {
        number: 111,
        name: "Tr. Brown",
        rgb: [191, 183, 177],
        palette_index: None,
    },
    PaletteEntry {
        number: 112,
        name: "Medium bluish violet",
        rgb: [104, 116, 172],
        palette_index: None,
    },
    PaletteEntry {
        number: 113,
        name: "Tr. Medi. reddish violet",
        rgb: [229, 173, 200],
        palette_index: None,
    },
    PaletteEntry {
        number: 115,
        name: "Med. yellowish green",
        rgb: [199, 210, 60],
        palette_index: None,
    },
    PaletteEntry {
        number: 116,
        name: "Med. bluish green",
        rgb: [85, 165, 175],
        palette_index: None,
    },
    PaletteEntry {
        number: 118,
        name: "Light bluish green",
        rgb: [183, 215, 213],
        palette_index: None,
    },
    PaletteEntry {
        number: 119,
        name: "Br. yellowish green",
        rgb: [164, 189, 71],
        palette_index: Some(46),
    },
    PaletteEntry {
        number: 120,
        name: "Lig. yellowish green",
        rgb: [217, 228, 167],
        palette_index: None,
    },
    PaletteEntry {
        number: 121,
        name: "Med. yellowish orange",
        rgb: [231, 172, 88],
        palette_index: None,
    },
    PaletteEntry {
        number: 123,
        name: "Br. reddish orange",
        rgb: [211, 111, 76],
        palette_index: None,
    },
    PaletteEntry {
        number: 124,
        name: "Bright reddish violet",
        rgb: [146, 57, 120],
        palette_index: None,
    },
    PaletteEntry {
        number: 125,
        name: "Light orange",
        rgb: [234, 184, 146],
        palette_index: Some(100),
    },
    PaletteEntry {
        number: 126,
        name: "Tr. Bright bluish violet",
        rgb: [165, 165, 203],
        palette_index: None,
    },
    PaletteEntry {
        number: 127,
        name: "Gold",
        rgb: [220, 188, 129],
        palette_index: None,
    },
    PaletteEntry {
        number: 128,
        name: "Dark nougat",
        rgb: [174, 122, 89],
        palette_index: None,
    },
    PaletteEntry {
        number: 131,
        name: "Silver",
        rgb: [156, 163, 168],
        palette_index: None,
    },
    PaletteEntry {
        number: 133,
        name: "Neon orange",
        rgb: [213, 115, 61],
        palette_index: Some(82),
    },
    PaletteEntry {
        number: 134,
        name: "Neon green",
        rgb: [216, 221, 86],
        palette_index: None,
    },
    PaletteEntry {
        number: 135,
        name: "Sand blue",
        rgb: [116, 134, 157],
        palette_index: Some(19),
    },
    PaletteEntry {
        number: 136,
        name: "Sand violet",
        rgb: [135, 124, 144],
        palette_index: None,
    },
    PaletteEntry {
        number: 137,
        name: "Medium orange",
        rgb: [224, 152, 100],
        palette_index: None,
    },
    PaletteEntry {
        number: 138,
        name: "Sand yellow",
        rgb: [149, 138, 115],
        palette_index: None,
    },
    PaletteEntry {
        number: 140,
        name: "Earth blue",
        rgb: [32, 58, 86],
        palette_index: None,
    },
    PaletteEntry {
        number: 141,
        name: "Earth green",
        rgb: [39, 70, 45],
        palette_index: Some(0),
    },
    PaletteEntry {
        number: 143,
        name: "Tr. Flu. Blue",
        rgb: [207, 226, 247],
        palette_index: None,
    },
    PaletteEntry {
        number: 145,
        name: "Sand blue metallic",
        rgb: [121, 136, 161],
        palette_index: None,
    },
    PaletteEntry {
        number: 146,
        name: "Sand violet metallic",
        rgb: [149, 142, 163],
        palette_index: None,
    },
    PaletteEntry {
        number: 147,
        name: "Sand yellow metallic",
        rgb: [147, 135, 103],
        palette_index: None,
    },
    PaletteEntry {
        number: 148,
        name: "Dark grey metallic",
        rgb: [87, 88, 87],
        palette_index: None,
    },
    PaletteEntry {
        number: 149,
        name: "Black metallic",
        rgb: [22, 29, 50],
        palette_index: None,
    },
    PaletteEntry {
        number: 150,
        name: "Light grey metallic",
        rgb: [171, 173, 172],
        palette_index: None,
    },
    PaletteEntry {
        number: 151,
        name: "Sand green",
        rgb: [120, 144, 130],
        palette_index: Some(34),
    },
    PaletteEntry {
        number: 153,
        name: "Sand red",
        rgb: [149, 121, 119],
        palette_index: Some(114),
    },
    PaletteEntry {
        number: 154,
        name: "Dark red",
        rgb: [123, 46, 47],
        palette_index: None,
    },
    PaletteEntry {
        number: 157,
        name: "Tr. Flu. Yellow",
        rgb: [255, 246, 123],
        palette_index: None,
    },
    PaletteEntry {
        number: 158,
        name: "Tr. Flu. Red",
        rgb: [225, 164, 194],
        palette_index: None,
    },
    PaletteEntry {
        number: 168,
        name: "Gun metallic",
        rgb: [117, 108, 98],
        palette_index: None,
    },
    PaletteEntry {
        number: 176,
        name: "Red flip/flop",
        rgb: [151, 105, 91],
        palette_index: None,
    },
    PaletteEntry {
        number: 178,
        name: "Yellow flip/flop",
        rgb: [180, 132, 85],
        palette_index: None,
    },
    PaletteEntry {
        number: 179,
        name: "Silver flip/flop",
        rgb: [137, 135, 136],
        palette_index: None,
    },
    PaletteEntry {
        number: 180,
        name: "Curry",
        rgb: [215, 169, 75],
        palette_index: None,
    },
    PaletteEntry {
        number: 190,
        name: "Fire Yellow",
        rgb: [249, 214, 46],
        palette_index: None,
    },
    PaletteEntry {
        number: 191,
        name: "Flame yellowish orange",
        rgb: [232, 171, 45],
        palette_index: None,
    },
    PaletteEntry {
        number: 192,
        name: "Reddish brown",
        rgb: [105, 64, 40],
        palette_index: Some(103),
    },
    PaletteEntry {
        number: 193,
        name: "Flame reddish orange",
        rgb: [207, 96, 36],
        palette_index: None,
    },
    PaletteEntry {
        number: 194,
        name: "Medium stone grey",
        rgb: [163, 162, 165],
        palette_index: Some(123),
    },
    PaletteEntry {
        number: 195,
        name: "Royal blue",
        rgb: [70, 103, 164],
        palette_index: None,
    },
    PaletteEntry {
        number: 196,
        name: "Dark Royal blue",
        rgb: [35, 71, 139],
        palette_index: None,
    },
    PaletteEntry {
        number: 198,
        name: "Bright reddish lilac",
        rgb: [142, 66, 133],
        palette_index: None,
    },
    PaletteEntry {
        number: 199,
        name: "Dark stone grey",
        rgb: [99, 95, 98],
        palette_index: Some(122),
    },
    PaletteEntry {
        number: 200,
        name: "Lemon metalic",
        rgb: [130, 138, 93],
        palette_index: None,
    },
    PaletteEntry {
        number: 208,
        name: "Light stone grey",
        rgb: [229, 228, 223],
        palette_index: Some(62),
    },
    PaletteEntry {
        number: 209,
        name: "Dark Curry",
        rgb: [176, 142, 68],
        palette_index: None,
    },
    PaletteEntry {
        number: 210,
        name: "Faded green",
        rgb: [112, 149, 120],
        palette_index: None,
    },
    PaletteEntry {
        number: 211,
        name: "Turquoise",
        rgb: [121, 181, 181],
        palette_index: None,
    },
    PaletteEntry {
        number: 212,
        name: "Light Royal blue",
        rgb: [159, 195, 233],
        palette_index: None,
    },
    PaletteEntry {
        number: 213,
        name: "Medium Royal blue",
        rgb: [108, 129, 183],
        palette_index: None,
    },
    PaletteEntry {
        number: 216,
        name: "Rust",
        rgb: [144, 76, 42],
        palette_index: None,
    },
    PaletteEntry {
        number: 217,
        name: "Brown",
        rgb: [124, 92, 70],
        palette_index: Some(111),
    },
    PaletteEntry {
        number: 218,
        name: "Reddish lilac",
        rgb: [150, 112, 159],
        palette_index: None,
    },
    PaletteEntry {
        number: 219,
        name: "Lilac",
        rgb: [107, 98, 155],
        palette_index: None,
    },
    PaletteEntry {
        number: 220,
        name: "Light lilac",
        rgb: [167, 169, 206],
        palette_index: None,
    },
    PaletteEntry {
        number: 221,
        name: "Bright purple",
        rgb: [205, 98, 152],
        palette_index: None,
    },
    PaletteEntry {
        number: 222,
        name: "Light purple",
        rgb: [228, 173, 200],
        palette_index: None,
    },
    PaletteEntry {
        number: 223,
        name: "Light pink",
        rgb: [220, 144, 149],
        palette_index: None,
    },
    PaletteEntry {
        number: 224,
        name: "Light brick yellow",
        rgb: [240, 213, 160],
        palette_index: None,
    },
    PaletteEntry {
        number: 225,
        name: "Warm yellowish orange",
        rgb: [235, 184, 127],
        palette_index: None,
    },
    PaletteEntry {
        number: 226,
        name: "Cool yellow",
        rgb: [253, 234, 141],
        palette_index: Some(73),
    },
    PaletteEntry {
        number: 232,
        name: "Dove blue",
        rgb: [125, 187, 221],
        palette_index: None,
    },
    PaletteEntry {
        number: 268,
        name: "Medium lilac",
        rgb: [52, 43, 117],
        palette_index: None,
    },
    PaletteEntry {
        number: 301,
        name: "Slime green",
        rgb: [80, 109, 84],
        palette_index: Some(1),
    },
    PaletteEntry {
        number: 302,
        name: "Smoky grey",
        rgb: [91, 93, 105],
        palette_index: Some(10),
    },
    PaletteEntry {
        number: 303,
        name: "Dark blue",
        rgb: [0, 16, 176],
        palette_index: Some(5),
    },
    PaletteEntry {
        number: 304,
        name: "Parsley green",
        rgb: [44, 101, 29],
        palette_index: Some(7),
    },
    PaletteEntry {
        number: 305,
        name: "Steel blue",
        rgb: [82, 124, 174],
        palette_index: Some(11),
    },
    PaletteEntry {
        number: 306,
        name: "Storm blue",
        rgb: [51, 88, 130],
        palette_index: Some(12),
    },
    PaletteEntry {
        number: 307,
        name: "Lapis",
        rgb: [16, 42, 220],
        palette_index: Some(13),
    },
    PaletteEntry {
        number: 308,
        name: "Dark indigo",
        rgb: [61, 21, 133],
        palette_index: Some(14),
    },
    PaletteEntry {
        number: 309,
        name: "Sea green",
        rgb: [52, 142, 64],
        palette_index: Some(16),
    },
    PaletteEntry {
        number: 310,
        name: "Shamrock",
        rgb: [91, 154, 76],
        palette_index: Some(17),
    },
    PaletteEntry {
        number: 311,
        name: "Fossil",
        rgb: [159, 161, 172],
        palette_index: Some(29),
    },
    PaletteEntry {
        number: 312,
        name: "Mulberry",
        rgb: [89, 34, 89],
        palette_index: Some(23),
    },
    PaletteEntry {
        number: 313,
        name: "Forest green",
        rgb: [31, 128, 29],
        palette_index: Some(24),
    },
    PaletteEntry {
        number: 314,
        name: "Cadet blue",
        rgb: [159, 173, 192],
        palette_index: Some(39),
    },
    PaletteEntry {
        number: 315,
        name: "Electric blue",
        rgb: [9, 137, 207],
        palette_index: Some(30),
    },
    PaletteEntry {
        number: 316,
        name: "Eggplant",
        rgb: [123, 0, 123],
        palette_index: Some(33),
    },
    PaletteEntry {
        number: 317,
        name: "Moss",
        rgb: [124, 156, 107],
        palette_index: Some(35),
    },
    PaletteEntry {
        number: 318,
        name: "Artichoke",
        rgb: [138, 171, 133],
        palette_index: Some(36),
    },
    PaletteEntry {
        number: 319,
        name: "Sage green",
        rgb: [185, 196, 177],
        palette_index: Some(37),
    },
    PaletteEntry {
        number: 320,
        name: "Ghost grey",
        rgb: [202, 203, 209],
        palette_index: Some(50),
    },
    PaletteEntry {
        number: 321,
        name: "Lilac",
        rgb: [167, 94, 155],
        palette_index: Some(42),
    },
    PaletteEntry {
        number: 322,
        name: "Plum",
        rgb: [123, 47, 123],
        palette_index: Some(43),
    },
    PaletteEntry {
        number: 323,
        name: "Olivine",
        rgb: [148, 190, 129],
        palette_index: Some(47),
    },
    PaletteEntry {
        number: 324,
        name: "Laurel green",
        rgb: [168, 189, 153],
        palette_index: Some(48),
    },
    PaletteEntry {
        number: 325,
        name: "Quill grey",
        rgb: [223, 223, 222],
        palette_index: Some(49),
    },
    PaletteEntry {
        number: 327,
        name: "Crimson",
        rgb: [151, 0, 0],
        palette_index: Some(56),
    },
    PaletteEntry {
        number: 328,
        name: "Mint",
        rgb: [177, 229, 166],
        palette_index: Some(60),
    },
    PaletteEntry {
        number: 329,
        name: "Baby blue",
        rgb: [152, 194, 219],
        palette_index: Some(64),
    },
    PaletteEntry {
        number: 330,
        name: "Carnation pink",
        rgb: [255, 152, 220],
        palette_index: Some(65),
    },
    PaletteEntry {
        number: 331,
        name: "Persimmon",
        rgb: [255, 89, 89],
        palette_index: Some(66),
    },
    PaletteEntry {
        number: 332,
        name: "Maroon",
        rgb: [117, 0, 0],
        palette_index: Some(69),
    },
    PaletteEntry {
        number: 333,
        name: "Gold",
        rgb: [239, 184, 56],
        palette_index: Some(70),
    },
    PaletteEntry {
        number: 334,
        name: "Daisy orange",
        rgb: [248, 217, 109],
        palette_index: Some(72),
    },
    PaletteEntry {
        number: 335,
        name: "Pearl",
        rgb: [231, 231, 236],
        palette_index: Some(75),
    },
    PaletteEntry {
        number: 336,
        name: "Fog",
        rgb: [199, 212, 228],
        palette_index: Some(76),
    },
    PaletteEntry {
        number: 337,
        name: "Salmon",
        rgb: [255, 148, 148],
        palette_index: Some(90),
    },
    PaletteEntry {
        number: 338,
        name: "Terra Cotta",
        rgb: [190, 104, 98],
        palette_index: Some(79),
    },
    PaletteEntry {
        number: 339,
        name: "Cocoa",
        rgb: [86, 36, 36],
        palette_index: Some(81),
    },
    PaletteEntry {
        number: 340,
        name: "Wheat",
        rgb: [241, 231, 199],
        palette_index: Some(84),
    },
    PaletteEntry {
        number: 341,
        name: "Buttermilk",
        rgb: [254, 243, 187],
        palette_index: Some(85),
    },
    PaletteEntry {
        number: 342,
        name: "Mauve",
        rgb: [224, 178, 208],
        palette_index: Some(77),
    },
    PaletteEntry {
        number: 343,
        name: "Sunrise",
        rgb: [212, 144, 189],
        palette_index: Some(78),
    },
    PaletteEntry {
        number: 344,
        name: "Tawny",
        rgb: [150, 85, 85],
        palette_index: Some(91),
    },
    PaletteEntry {
        number: 345,
        name: "Rust",
        rgb: [143, 76, 42],
        palette_index: Some(92),
    },
    PaletteEntry {
        number: 346,
        name: "Cashmere",
        rgb: [211, 190, 150],
        palette_index: Some(95),
    },
    PaletteEntry {
        number: 347,
        name: "Khaki",
        rgb: [226, 220, 188],
        palette_index: Some(96),
    },
    PaletteEntry {
        number: 348,
        name: "Lily white",
        rgb: [237, 234, 234],
        palette_index: Some(97),
    },
    PaletteEntry {
        number: 349,
        name: "Seashell",
        rgb: [233, 218, 218],
        palette_index: Some(98),
    },
    PaletteEntry {
        number: 350,
        name: "Burgundy",
        rgb: [136, 62, 62],
        palette_index: Some(102),
    },
    PaletteEntry {
        number: 351,
        name: "Cork",
        rgb: [188, 155, 93],
        palette_index: Some(104),
    },
    PaletteEntry {
        number: 352,
        name: "Burlap",
        rgb: [199, 172, 120],
        palette_index: Some(105),
    },
    PaletteEntry {
        number: 353,
        name: "Beige",
        rgb: [202, 191, 163],
        palette_index: Some(106),
    },
    PaletteEntry {
        number: 354,
        name: "Oyster",
        rgb: [187, 179, 178],
        palette_index: Some(107),
    },
    PaletteEntry {
        number: 355,
        name: "Pine Cone",
        rgb: [108, 88, 75],
        palette_index: Some(112),
    },
    PaletteEntry {
        number: 356,
        name: "Fawn brown",
        rgb: [160, 132, 79],
        palette_index: Some(113),
    },
    PaletteEntry {
        number: 357,
        name: "Hurricane grey",
        rgb: [149, 137, 136],
        palette_index: Some(115),
    },
    PaletteEntry {
        number: 358,
        name: "Cloudy grey",
        rgb: [171, 168, 158],
        palette_index: Some(116),
    },
    PaletteEntry {
        number: 359,
        name: "Linen",
        rgb: [175, 148, 131],
        palette_index: Some(117),
    },
    PaletteEntry {
        number: 360,
        name: "Copper",
        rgb: [150, 103, 102],
        palette_index: Some(118),
    },
    PaletteEntry {
        number: 361,
        name: "Medium brown",
        rgb: [86, 66, 54],
        palette_index: Some(120),
    },
    PaletteEntry {
        number: 362,
        name: "Bronze",
        rgb: [126, 104, 63],
        palette_index: Some(121),
    },
    PaletteEntry {
        number: 363,
        name: "Flint",
        rgb: [105, 102, 92],
        palette_index: Some(124),
    },
    PaletteEntry {
        number: 364,
        name: "Dark taupe",
        rgb: [90, 76, 66],
        palette_index: Some(125),
    },
    PaletteEntry {
        number: 365,
        name: "Burnt Sienna",
        rgb: [106, 57, 9],
        palette_index: Some(126),
    },
    PaletteEntry {
        number: 1001,
        name: "Institutional white",
        rgb: [248, 248, 248],
        palette_index: Some(86),
    },
    PaletteEntry {
        number: 1002,
        name: "Mid gray",
        rgb: [205, 205, 205],
        palette_index: Some(108),
    },
    PaletteEntry {
        number: 1003,
        name: "Really black",
        rgb: [17, 17, 17],
        palette_index: Some(127),
    },
    PaletteEntry {
        number: 1004,
        name: "Really red",
        rgb: [255, 0, 0],
        palette_index: Some(67),
    },
    PaletteEntry {
        number: 1005,
        name: "Deep orange",
        rgb: [255, 176, 0],
        palette_index: Some(57),
    },
    PaletteEntry {
        number: 1006,
        name: "Alder",
        rgb: [180, 128, 255],
        palette_index: Some(41),
    },
    PaletteEntry {
        number: 1007,
        name: "Dusty Rose",
        rgb: [163, 75, 75],
        palette_index: Some(80),
    },
    PaletteEntry {
        number: 1008,
        name: "Olive",
        rgb: [193, 190, 66],
        palette_index: Some(45),
    },
    PaletteEntry {
        number: 1009,
        name: "New Yeller",
        rgb: [255, 255, 0],
        palette_index: Some(58),
    },
    PaletteEntry {
        number: 1010,
        name: "Really blue",
        rgb: [0, 0, 255],
        palette_index: Some(22),
    },
    PaletteEntry {
        number: 1011,
        name: "Navy blue",
        rgb: [0, 32, 96],
        palette_index: Some(6),
    },
    PaletteEntry {
        number: 1012,
        name: "Deep blue",
        rgb: [33, 84, 185],
        palette_index: Some(4),
    },
    PaletteEntry {
        number: 1013,
        name: "Cyan",
        rgb: [4, 175, 236],
        palette_index: Some(40),
    },
    PaletteEntry {
        number: 1014,
        name: "CGA brown",
        rgb: [170, 85, 0],
        palette_index: Some(93),
    },
    PaletteEntry {
        number: 1015,
        name: "Magenta",
        rgb: [170, 0, 170],
        palette_index: Some(55),
    },
    PaletteEntry {
        number: 1016,
        name: "Pink",
        rgb: [255, 102, 204],
        palette_index: Some(53),
    },
    PaletteEntry {
        number: 1017,
        name: "Deep orange",
        rgb: [255, 175, 0],
        palette_index: None,
    },
    PaletteEntry {
        number: 1018,
        name: "Teal",
        rgb: [18, 238, 212],
        palette_index: Some(9),
    },
    PaletteEntry {
        number: 1019,
        name: "Toothpaste",
        rgb: [0, 255, 255],
        palette_index: Some(18),
    },
    PaletteEntry {
        number: 1020,
        name: "Lime green",
        rgb: [0, 255, 0],
        palette_index: Some(27),
    },
    PaletteEntry {
        number: 1021,
        name: "Camo",
        rgb: [58, 125, 21],
        palette_index: Some(15),
    },
    PaletteEntry {
        number: 1022,
        name: "Grime",
        rgb: [127, 142, 100],
        palette_index: Some(26),
    },
    PaletteEntry {
        number: 1023,
        name: "Lavender",
        rgb: [140, 91, 159],
        palette_index: Some(31),
    },
    PaletteEntry {
        number: 1024,
        name: "Pastel light blue",
        rgb: [175, 221, 255],
        palette_index: Some(38),
    },
    PaletteEntry {
        number: 1025,
        name: "Pastel orange",
        rgb: [255, 201, 201],
        palette_index: Some(89),
    },
    PaletteEntry {
        number: 1026,
        name: "Pastel violet",
        rgb: [177, 167, 255],
        palette_index: Some(52),
    },
    PaletteEntry {
        number: 1027,
        name: "Pastel blue-green",
        rgb: [159, 243, 233],
        palette_index: Some(28),
    },
    PaletteEntry {
        number: 1028,
        name: "Pastel green",
        rgb: [204, 255, 204],
        palette_index: Some(61),
    },
    PaletteEntry {
        number: 1029,
        name: "Pastel yellow",
        rgb: [255, 255, 204],
        palette_index: Some(74),
    },
    PaletteEntry {
        number: 1030,
        name: "Pastel brown",
        rgb: [255, 204, 153],
        palette_index: Some(99),
    },
    PaletteEntry {
        number: 1031,
        name: "Royal purple",
        rgb: [98, 37, 209],
        palette_index: Some(32),
    },
    PaletteEntry {
        number: 1032,
        name: "Hot pink",
        rgb: [255, 0, 191],
        palette_index: Some(54),
    },
];

/// A palette colour identified by its numeric BrickColor code.
///
/// The [`BrickColor::number`] field stores the code exactly as supplied, so
/// codes that the documentation does not list survive round trips through
/// serialization. [`BrickColor::lookup`] tells whether a code is known;
/// display accessors such as [`BrickColor::name`] and [`BrickColor::color`]
/// fall back to "Medium stone grey" for unknown codes, matching the engine's
/// documented constructor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BrickColor {
    /// Palette code, e.g. 194 for "Medium stone grey".
    pub number: u16,
}

impl BrickColor {
    /// The documented fallback colour, "Medium stone grey" (code 194).
    pub const DEFAULT: Self = Self::from_number(DEFAULT_NUMBER);

    /// Wraps a palette code without validating it against the palette.
    ///
    /// Use [`BrickColor::lookup`] when a code must be rejected if the
    /// documentation does not list it.
    pub const fn from_number(number: u16) -> Self {
        Self { number }
    }

    /// Looks up a documented colour by its exact numeric code.
    pub fn lookup(number: u16) -> Option<Self> {
        palette_entry(number).map(|_| Self { number })
    }

    /// Looks up a documented colour by its exact name.
    ///
    /// Names compare case-sensitively, as the engine API requires. Four names
    /// occur more than once in the published table ("Gold", "Rust", "Lilac"
    /// and "Deep orange"); this method resolves them to the first documented
    /// row, which is the one with the lowest code.
    pub fn from_name(name: &str) -> Option<Self> {
        PALETTE
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| Self {
                number: entry.number,
            })
    }

    /// The colour's RGB value as a [`Color3`].
    ///
    /// Each byte channel is divided by 255. An unknown code returns the
    /// documented fallback, "Medium stone grey".
    pub fn color(self) -> Color3 {
        let entry = resolved_entry(self.number);
        Color3::from_rgb(
            entry.rgb[0] as f32,
            entry.rgb[1] as f32,
            entry.rgb[2] as f32,
        )
    }

    /// The colour's documented name.
    ///
    /// An unknown code returns the fallback name, "Medium stone grey".
    pub fn name(self) -> &'static str {
        resolved_entry(self.number).name
    }

    /// The zero-based Studio palette index, when the documentation lists one.
    ///
    /// Only 128 of the documented colours appear in the Studio palette;
    /// colours outside it and unknown codes return `None`.
    pub fn palette_index(self) -> Option<u8> {
        palette_entry(self.number).and_then(|entry| entry.palette_index)
    }

    /// The colour at a zero-based Studio palette index.
    ///
    /// The documented palette has 128 entries, so valid indexes are `0..=127`
    /// and every other value returns `None`. The engine's Luau constructor
    /// raises an error for an out-of-range index instead.
    pub fn palette(index: u8) -> Option<Self> {
        PALETTE
            .iter()
            .find(|entry| entry.palette_index == Some(index))
            .map(|entry| Self {
                number: entry.number,
            })
    }

    /// The documented colour closest to `color`.
    ///
    /// Distance is the sum of the absolute differences of the red, green and
    /// blue channels, as the engine documents for `BrickColor.new(r, g, b)`
    /// and `BrickColor.new(color)`. The search covers every documented colour,
    /// not only the 128 Studio palette entries. Ties resolve to the first row
    /// in code order. A `NaN` channel never produces a smaller distance, so a
    /// non-finite input resolves to the first documented colour ("White").
    pub fn closest_color(color: Color3) -> Self {
        let mut best = &PALETTE[0];
        let mut best_distance = channel_distance(color, best);
        for entry in &PALETTE[1..] {
            let distance = channel_distance(color, entry);
            if distance < best_distance {
                best = entry;
                best_distance = distance;
            }
        }
        Self {
            number: best.number,
        }
    }

    /// The documented colour closest to the given red, green and blue
    /// channels, each nominally in `0.0..=1.0`.
    ///
    /// This is [`BrickColor::closest_color`] with a [`Color3`] built from the
    /// raw channels; no clamping or rounding is applied.
    pub fn from_rgb(r: f32, g: f32, b: f32) -> Self {
        Self::closest_color(Color3::new(r, g, b))
    }
}

/// Finds a palette row by its exact code, using the table's code ordering.
fn palette_entry(number: u16) -> Option<&'static PaletteEntry> {
    PALETTE
        .binary_search_by_key(&number, |entry| entry.number)
        .ok()
        .map(|index| &PALETTE[index])
}

/// Finds a palette row by code, falling back to the documented default.
fn resolved_entry(number: u16) -> &'static PaletteEntry {
    palette_entry(number)
        .or_else(|| palette_entry(DEFAULT_NUMBER))
        .unwrap_or(&PALETTE[0])
}

/// Sum of absolute RGB-channel differences between a color and a palette row.
fn channel_distance(color: Color3, entry: &PaletteEntry) -> f32 {
    let palette = Color3::from_rgb(
        entry.rgb[0] as f32,
        entry.rgb[1] as f32,
        entry.rgb[2] as f32,
    );
    (color.r - palette.r).abs() + (color.g - palette.g).abs() + (color.b - palette.b).abs()
}

#[cfg(test)]
mod tests {
    use super::{BrickColor, PALETTE};
    use crate::Color3;

    #[test]
    fn palette_table_is_ordered_and_covers_the_128_studio_indices() {
        assert_eq!(PALETTE.len(), 208);
        assert!(
            PALETTE
                .windows(2)
                .all(|window| window[0].number < window[1].number)
        );

        let mut seen = [false; 128];
        for entry in &PALETTE {
            if let Some(index) = entry.palette_index {
                assert!(!seen[index as usize], "duplicate palette index {index}");
                seen[index as usize] = true;
            }
        }
        assert!(seen.iter().all(|present| *present));
        assert_eq!(
            PALETTE
                .iter()
                .filter(|entry| entry.palette_index.is_some())
                .count(),
            128
        );
    }

    #[test]
    fn from_number_and_from_name_resolve_documented_colours() {
        let white = BrickColor::from_number(1);
        assert_eq!(white.name(), "White");
        assert_eq!(white.color(), Color3::from_rgb(242.0, 243.0, 243.0));
        assert_eq!(white.palette_index(), Some(87));
        assert_eq!(BrickColor::from_name("White"), Some(white));
        assert_eq!(BrickColor::lookup(1), Some(white));

        assert_eq!(BrickColor::lookup(4), None);
        assert_eq!(BrickColor::from_name("white"), None);
        assert_eq!(BrickColor::from_name("Not a brick colour"), None);
    }

    #[test]
    fn duplicate_names_resolve_to_the_lowest_code() {
        assert_eq!(BrickColor::from_name("Gold").map(|c| c.number), Some(127));
        assert_eq!(BrickColor::from_name("Rust").map(|c| c.number), Some(216));
        assert_eq!(BrickColor::from_name("Lilac").map(|c| c.number), Some(219));
        assert_eq!(
            BrickColor::from_name("Deep orange").map(|c| c.number),
            Some(1005)
        );
        assert_eq!(BrickColor::palette(70).map(|c| c.number), Some(333));
        assert_eq!(BrickColor::palette(57).map(|c| c.number), Some(1005));
    }

    #[test]
    fn unknown_codes_keep_the_code_and_fall_back_for_display() {
        let unknown = BrickColor::from_number(9999);
        assert_eq!(unknown.number, 9999);
        assert_eq!(unknown.name(), "Medium stone grey");
        assert_eq!(unknown.color(), Color3::from_rgb(163.0, 162.0, 165.0));
        assert_eq!(unknown.palette_index(), None);
        assert_eq!(BrickColor::lookup(9999), None);
        assert_eq!(BrickColor::DEFAULT.number, 194);
    }

    #[test]
    fn palette_indices_are_zero_based_and_bounded() {
        assert_eq!(
            BrickColor::palette(0).map(|c| c.name()),
            Some("Earth green")
        );
        assert_eq!(BrickColor::palette(70).map(|c| c.name()), Some("Gold"));
        assert_eq!(BrickColor::palette(87).map(|c| c.number), Some(1));
        assert_eq!(
            BrickColor::palette(127).map(|c| c.name()),
            Some("Really black")
        );
        assert_eq!(BrickColor::palette(128), None);
        assert_eq!(BrickColor::palette(255), None);
        assert_eq!(BrickColor::from_number(11).palette_index(), Some(51));
        assert_eq!(BrickColor::from_number(2).palette_index(), None);
    }

    #[test]
    fn closest_color_matches_the_documented_examples() {
        assert_eq!(
            BrickColor::closest_color(Color3::new(1.0, 0.0, 0.0)).number,
            1004
        );
        assert_eq!(
            BrickColor::closest_color(Color3::from_rgb(255.0, 255.0, 255.0)).number,
            1001
        );
        assert_eq!(BrickColor::from_rgb(0.502, 0.734, 0.859).number, 11);
        assert_eq!(BrickColor::from_rgb(0.0, 1.0, 0.0).number, 1020);
        assert_eq!(BrickColor::from_rgb(0.0, 0.0, 0.0).number, 1003);
        assert_eq!(
            BrickColor::from_rgb(163.0 / 255.0, 162.0 / 255.0, 165.0 / 255.0).number,
            194
        );
        assert_eq!(
            BrickColor::closest_color(Color3::new(f32::NAN, 0.0, 0.0)).number,
            1
        );
    }

    #[test]
    fn every_table_row_round_trips_through_its_code() {
        for entry in &PALETTE {
            let color = BrickColor::from_number(entry.number);
            assert_eq!(color.name(), entry.name);
            assert_eq!(
                color.color(),
                Color3::from_rgb(
                    entry.rgb[0] as f32,
                    entry.rgb[1] as f32,
                    entry.rgb[2] as f32
                )
            );
            assert_eq!(BrickColor::lookup(entry.number), Some(color));
        }
    }
}
