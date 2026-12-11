//! Live check that the official client package source produces the real UI
//! font and rasterises it.
//!
//! Run with the network available:
//!
//! ```text
//! cargo test -p player --test font_live -- --ignored --nocapture
//! ```
//!
//! The fetched packages stay in the git-ignored `rbx-corescripts-cache`; this
//! test never commits font bytes.

use std::cell::RefCell;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::PathBuf;
use std::rc::Rc;

use player::engine::{ClientPackageConfig, ContentConfig, ContentHost, PackageFonts};
use rbx_assets::ClientVersion;
use rbx_gui::text::TextLayout;
use rbx_gui::{FontFace, FontFamily, FontWeight, TextProps};
use rbx_math::Vector2;

const PADDING: u32 = 24;
const SIZE: f32 = 64.0;

#[test]
#[ignore = "needs network and Roblox client content packages"]
fn builder_sans_renders_hello() {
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
    assert!(
        fonts.has_package_fonts(),
        "the package source did not resolve a default family"
    );
    assert_eq!(fonts.default_family_name().as_deref(), Some("Builder Sans"));
    let face = FontFace {
        family: FontFamily::Named("rbxasset://fonts/families/BuilderSans.json".to_owned()),
        weight: FontWeight::REGULAR,
        italic: false,
    };
    let resolved = fonts.registry().resolve(&face).expect("Builder Sans face");
    assert_eq!(resolved.family_name, "Builder Sans");
    assert_eq!(resolved.face_name, "Regular");

    let props = TextProps {
        text: "Hello".to_owned(),
        font: face.clone(),
        text_size: SIZE,
        ..TextProps::default()
    };
    let layout = TextLayout::compute(&props, Vector2::new(1000.0, 400.0), None, false, &fonts);
    assert!(layout.text_bounds.x > 0.0, "the layout measured no text");
    assert!(!layout.lines.is_empty());

    let metrics = fonts
        .registry()
        .vertical_metrics(&face, SIZE)
        .expect("vertical metrics");
    let width = layout.text_bounds.x.ceil() as u32 + PADDING * 2;
    let line_height = (metrics.ascent - metrics.descent).ceil() as u32;
    let height = line_height + PADDING * 2;
    let mut rgba = vec![0_u8; (width as usize) * (height as usize) * 4];
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&[28, 29, 33, 255]);
    }
    let baseline = PADDING as f32 + metrics.ascent;
    let mut pen = PADDING as f32;
    for character in "Hello".chars() {
        if let Some(glyph) = fonts.registry().rasterize(character, &face, SIZE) {
            for row in 0..glyph.height {
                for column in 0..glyph.width {
                    let coverage =
                        glyph.coverage[(row as usize) * (glyph.width as usize) + column as usize];
                    if coverage == 0 {
                        continue;
                    }
                    let x = pen as i32 + glyph.left + column as i32;
                    let y = baseline as i32 + glyph.top + row as i32;
                    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                        continue;
                    }
                    let index = ((y as u32 * width + x as u32) * 4) as usize;
                    let alpha = f32::from(coverage) / 255.0;
                    for channel in 0..3 {
                        let background = f32::from(rgba[index + channel]);
                        rgba[index + channel] =
                            (background * (1.0 - alpha) + 255.0 * alpha).round() as u8;
                    }
                }
            }
        }
        let advance = fonts
            .registry()
            .advance_char(character, &face, SIZE)
            .expect("advance");
        pen += advance;
    }

    let target = workspace.join("target/font-check.png");
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).expect("target directory");
    }
    let file = File::create(&target).expect("font-check.png");
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(&rgba).expect("png data");
    writer.finish().expect("png finish");
    eprintln!(
        "wrote {} ({width}x{height}) for {} {}",
        target.display(),
        resolved.family_name,
        resolved.face_name
    );
}
