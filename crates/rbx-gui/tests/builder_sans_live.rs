//! Live check of the packaged Builder Sans metrics.
//!
//! Ignored by default: it reads the git-ignored Roblox content cache. The
//! synthetic fonts in `testdata/` have a line height equal to their em square,
//! so they cannot catch a shaping scale that uses `unitsPerEm` instead of the
//! font's ascent-to-descent line height.

use std::path::Path;

use rbx_gui::font::{FontRegistry, FontSource};
use rbx_gui::{FontFace, FontFamily, FontWeight};

const VERSION: &str = "0.750.0.7502041";

#[derive(Debug)]
struct ContentCache {
    root: std::path::PathBuf,
}

impl FontSource for ContentCache {
    fn read(&self, reference: &str) -> Option<Vec<u8>> {
        let rest = reference.strip_prefix("rbxasset://")?;
        std::fs::read(self.root.join(rest)).ok()
    }

    fn family_stems(&self) -> Vec<String> {
        Vec::new()
    }
}

fn cache_root() -> std::path::PathBuf {
    if let Some(root) = std::env::var_os("RUSTBLOX_CONTENT_DIR") {
        return std::path::PathBuf::from(root);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../rbx-corescripts-cache")
        .join(VERSION)
        .join("content")
}

#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn builder_sans_advances_and_glyphs_share_the_line_height_scale() {
    let root = cache_root();
    assert!(root.is_dir(), "missing content cache at {}", root.display());
    let registry = FontRegistry::new(Box::new(ContentCache { root: root.clone() }));
    let face = FontFace {
        family: FontFamily::Named("Builder Sans".to_owned()),
        weight: FontWeight::REGULAR,
        italic: false,
    };
    let resolved = registry.resolve(&face).expect("Builder Sans resolves");
    let bytes = std::fs::read(root.join("fonts").join(match resolved.weight.0 {
        700 => "BuilderSans-Bold.otf",
        _ => "BuilderSans-Regular.otf",
    }))
    .expect("face bytes");

    let parsed = rustybuzz::ttf_parser::Face::parse(&bytes, 0).expect("face parses");
    let line_height = f32::from(parsed.ascender()) - f32::from(parsed.descender());
    assert!(line_height > 0.0);
    for size in [14.0_f32, 24.0, 64.0] {
        let glyph = parsed.glyph_index('H').expect("H");
        let units = f32::from(parsed.glyph_hor_advance(glyph).expect("advance"));
        let expected = units / line_height * size;
        let advanced = registry.advance("H", &face, size).expect("advance");
        assert!(
            (advanced - expected).abs() < 1e-3,
            "H at {size}: ab_glyph {advanced} != line-height {expected}"
        );
        let shaped = registry
            .shape("H", &face, size)
            .expect("shaped")
            .iter()
            .map(|glyph| glyph.advance)
            .sum::<f32>();
        assert!(
            (shaped - expected).abs() < 1e-2,
            "H at {size}: rustybuzz {shaped} != line-height {expected}"
        );
        // The rasterised outline uses the same scale as the advance.
        let raster = registry.rasterize('H', &face, size).expect("glyph");
        let ratio = raster.width as f32 / raster.advance;
        assert!(
            (0.7..1.1).contains(&ratio),
            "H at {size}: raster width {} for advance {}",
            raster.width,
            raster.advance
        );
    }

    let text = "Hello Roblox";
    let shaped = registry
        .shaped_advance(text, &face, 64.0)
        .expect("shaped run");
    let per_char = registry.advance(text, &face, 64.0).expect("per-char run");
    assert!(
        (shaped - per_char).abs() <= per_char * 0.02,
        "shaped {shaped} vs per-char {per_char}"
    );
}
