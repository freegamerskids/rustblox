//! Live check that Builder Icons' OpenType ligatures shape and render.
//!
//! Run with the client package cache present:
//!
//! ```text
//! cargo test -p player --test gui_icons_live -- --ignored --nocapture
//! ```
//!
//! The shaped icon is written to `target/gui-buildericons-ligature.png`. The
//! test never commits the icon font or its outlines.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use player::engine::{ClientPackageConfig, ContentConfig, ContentHost, PackageFonts};
use rbx_assets::ClientVersion;
use rbx_gui::text::TextLayout;
use rbx_gui::{FontFace, FontFamily, FontWeight, TextProps};
use rbx_math::Vector2;

/// The literal text a Builder Icons label carries for the chat icon.
const CHAT_ICON: &str = "speech-bubble-align-center";
const FONT_SIZE: f32 = 96.0;
const PADDING: u32 = 24;

#[test]
#[ignore = "needs Roblox CoreScripts"]
fn builder_icons_ligature_shapes_and_rasterises() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root");
    let cache = workspace.join("rbx-corescripts-cache");
    let config = ContentConfig::empty(workspace.clone()).with_client_packages(
        ClientPackageConfig::new(true, cache, ClientVersion::pinned()),
    );
    let host = Rc::new(RefCell::new(
        ContentHost::new(&config).expect("content host"),
    ));
    let fonts = PackageFonts::new(host);
    let face = FontFace {
        family: FontFamily::Named(
            "rbxasset://LuaPackages/Packages/_Index/BuilderIcons/BuilderIcons/BuilderIcons.json"
                .to_owned(),
        ),
        weight: FontWeight::REGULAR,
        italic: false,
    };
    let resolved = fonts.registry().resolve(&face).expect("Builder Icons face");
    assert_eq!(resolved.family_name, "Builder Icons");

    let glyphs = fonts
        .registry()
        .shape(CHAT_ICON, &face, FONT_SIZE)
        .expect("Builder Icons shapes the icon name");
    assert_eq!(glyphs.len(), 1, "the ligature replaces every character");
    let advance = glyphs[0].advance;
    assert!(advance > 0.0);
    assert!(
        (fonts
            .registry()
            .shaped_advance(CHAT_ICON, &face, FONT_SIZE)
            .expect("shaped advance")
            - advance)
            .abs()
            < 1e-3
    );

    let props = TextProps {
        text: CHAT_ICON.to_owned(),
        font: face.clone(),
        text_size: FONT_SIZE,
        ..TextProps::default()
    };
    let layout = TextLayout::compute(&props, Vector2::new(200.0, 200.0), None, false, &fonts);
    assert_eq!(layout.lines.len(), 1);
    assert!(
        (layout.text_bounds.x - advance).abs() < 1e-3,
        "layout measures the shaped glyph advance"
    );

    let raster = fonts
        .registry()
        .rasterize_glyph(glyphs[0].glyph_id, &face, FONT_SIZE)
        .expect("the icon glyph has an outline");
    assert!(raster.width > 0 && raster.height > 0);

    let width = raster.width + PADDING * 2;
    let height = raster.height + PADDING * 2;
    let mut rgba = vec![0_u8; (width as usize) * (height as usize) * 4];
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&[24, 26, 32, 255]);
    }
    let origin_x = PADDING as i64 + i64::from(raster.left);
    let origin_y = PADDING as i64;
    for row in 0..raster.height as usize {
        for column in 0..raster.width as usize {
            let coverage = raster.coverage[row * raster.width as usize + column];
            if coverage == 0 {
                continue;
            }
            let x = origin_x + column as i64;
            let y = origin_y + row as i64;
            if x < 0 || y < 0 || x >= i64::from(width) || y >= i64::from(height) {
                continue;
            }
            let index = (y as usize * width as usize + x as usize) * 4;
            let alpha = u16::from(coverage);
            let base = 235_u16;
            let value = (base * alpha / 255) as u8;
            rgba[index] = value;
            rgba[index + 1] = value;
            rgba[index + 2] = value;
        }
    }

    let target = workspace.join("target");
    fs::create_dir_all(&target).expect("target dir");
    let path = target.join("gui-buildericons-ligature.png");
    let file = fs::File::create(&path).expect("png file");
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(&rgba).expect("png data");
    writer.finish().expect("png finish");
    println!("wrote {}", path.display());
}
