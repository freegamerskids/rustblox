//! Package-backed font metrics and glyphs for the GUI.
//!
//! [`PackageFonts`] is the integration layer between `rbx-gui`'s
//! [`FontRegistry`] and the two font traits the layout and overlay use. It
//! reads family descriptors and TTF/OTF faces through the content host, so
//! `rbxasset://fonts/...` resolves from the user's content directory, the
//! official client package cache, or the setup CDN exactly like every other
//! `rbxasset://` reference. The platform font set remains the fallback for
//! families the packages do not provide.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use rbx_assets::{ContentRef, ContentSource};
use rbx_gui::font::{FontRegistry, FontSource};
use rbx_gui::rich_text::TextStyle as GuiTextStyle;
use rbx_gui::{
    FontFace as GuiFontFace, FontFamily as GuiFontFamily, FontMetrics, FontWeight as GuiFontWeight,
    TextProps,
};
use rbx_math::Vector2;
use rbx_render::text::{
    FontFace as RenderFontFace, FontFamily as RenderFontFamily, FontSizeKey,
    FontWeight as RenderFontWeight, GlyphProvider, RasterGlyph, ShapedGlyph as RenderShapedGlyph,
    TextError, TextMetrics, TextStyle as RenderTextStyle,
};
use rbx_script::{MeasuredText, TextMeasure};

use super::SharedContentHost;

/// A [`FontSource`] backed by one content host.
#[derive(Clone, Debug)]
pub struct PackageFontSource {
    content: SharedContentHost,
}

impl PackageFontSource {
    /// Reads from `content`.
    pub fn new(content: SharedContentHost) -> Self {
        Self { content }
    }
}

impl FontSource for PackageFontSource {
    fn read(&self, reference: &str) -> Option<Vec<u8>> {
        let reference = ContentRef::parse(reference);
        let ContentSource::AssetPath(path) = reference.source() else {
            return None;
        };
        let path = path.clone();
        let store = self.content.borrow().store().clone();
        store.read_asset_path(&path).ok().map(|asset| asset.bytes)
    }

    fn family_stems(&self) -> Vec<String> {
        let store = self.content.borrow().store().clone();
        let mut roots = Vec::new();
        if let Some(directory) = store.content_dir() {
            roots.push(directory.join("rbxasset/fonts/families"));
            roots.push(directory.join("fonts/families"));
        }
        if let Some(packages) = store.client_packages() {
            let _ = packages.ensure_package("content-fonts.zip");
            roots.push(packages.content_root().join("fonts/families"));
        }
        let mut stems = BTreeSet::new();
        for root in roots {
            collect_stems(&root, &mut stems);
        }
        stems.into_iter().collect()
    }
}

fn collect_stems(directory: &Path, stems: &mut BTreeSet<String>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
            && let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
        {
            stems.insert(stem.to_owned());
        }
    }
}

/// Package-backed metrics and glyphs, with the platform font set as fallback.
///
/// The same object measures layout and rasterises glyphs, so `TextBounds` and
/// the drawn pixels always use the same face resolution and the same
/// sixteenth-pixel size quantisation.
#[derive(Clone)]
pub struct PackageFonts {
    registry: Rc<FontRegistry>,
    system: Option<TextMetrics>,
}

impl fmt::Debug for PackageFonts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PackageFonts")
            .field("default_family", &self.default_family_name())
            .field("system_fonts", &self.system.is_some())
            .finish_non_exhaustive()
    }
}

impl PackageFonts {
    /// Builds a font set over one content host.
    pub fn new(content: SharedContentHost) -> Self {
        Self {
            registry: Rc::new(FontRegistry::new(Box::new(PackageFontSource::new(content)))),
            system: TextMetrics::new().ok(),
        }
    }

    /// The family registry, for callers that need resolved face metadata.
    pub fn registry(&self) -> &FontRegistry {
        &self.registry
    }

    /// The display name of the resolved default family.
    pub fn default_family_name(&self) -> Option<String> {
        self.registry.default_family_name()
    }

    /// Whether any packaged family resolved.
    pub fn has_package_fonts(&self) -> bool {
        self.registry.has_fonts()
    }

    /// Why text would draw no glyphs at all, if it would.
    pub fn fallback_reason(&self) -> Option<&'static str> {
        if self.registry.has_fonts() || self.system.is_some() {
            None
        } else {
            Some("no packaged or system fonts are available")
        }
    }
}

/// Measures text with a `rbx-gui` font provider.
///
/// The content box is the requested wrap width (or effectively unbounded)
/// and the height is unbounded, so every line is measured, not dropped. The
/// returned line height is the effective font size times the line-height
/// multiplier, which is what a single-line label occupies.
pub(crate) fn measure_text_with(
    font: &dyn FontMetrics,
    text: &str,
    size: f32,
    family: &str,
    weight: u16,
    italic: bool,
    frame_width: f32,
) -> MeasuredText {
    const UNBOUNDED: f32 = 1.0e6;
    let face = GuiFontFace {
        family: if family.is_empty() {
            GuiFontFamily::Default
        } else {
            GuiFontFamily::Named(family.to_owned())
        },
        weight: GuiFontWeight::from_number(weight).unwrap_or_default(),
        italic,
    };
    let props = TextProps {
        text: text.to_owned(),
        font: face,
        text_size: size.max(1.0),
        line_height: 1.0,
        wrapped: frame_width > 0.0,
        ..TextProps::default()
    };
    let width = if frame_width > 0.0 {
        frame_width
    } else {
        UNBOUNDED
    };
    let layout = rbx_gui::text::TextLayout::compute(
        &props,
        Vector2::new(width, UNBOUNDED),
        None,
        true,
        font,
    );
    let line = layout.effective_text_size * layout.line_height;
    MeasuredText {
        bounds: layout.text_bounds,
        line_height: Vector2::new(line, line),
    }
}

impl TextMeasure for PackageFonts {
    fn measure(
        &self,
        text: &str,
        size: f32,
        family: &str,
        weight: u16,
        italic: bool,
        frame_width: f32,
    ) -> MeasuredText {
        measure_text_with(self, text, size, family, weight, italic, frame_width)
    }
}

impl FontMetrics for PackageFonts {
    fn advance(&self, cluster: &str, style: &GuiTextStyle) -> f32 {
        let size = quantise(style.size.unwrap_or(rbx_gui::font::DEFAULT_FONT_SIZE));
        if let Some(advance) = self.registry.advance(cluster, &style.font, size) {
            return advance;
        }
        if let Some(system) = &self.system {
            return system.advance(cluster, &render_style(style, size));
        }
        cluster.chars().count() as f32 * size * 0.5
    }

    fn shaped_advance(&self, text: &str, style: &GuiTextStyle) -> Option<f32> {
        let size = quantise(style.size.unwrap_or(rbx_gui::font::DEFAULT_FONT_SIZE));
        // The platform font set is not shaped run-by-run; only the packaged
        // registry answers, so both measurement and drawing fall back to the
        // per-character path for system faces.
        self.registry.shaped_advance(text, &style.font, size)
    }
}

impl GlyphProvider for PackageFonts {
    fn advance_char(&self, character: char, face: &RenderFontFace, size: FontSizeKey) -> f32 {
        let gui_face = gui_face(face);
        let size = size.to_px();
        if let Some(advance) = self.registry.advance_char(character, &gui_face, size) {
            return advance;
        }
        if let Some(system) = &self.system {
            return GlyphProvider::advance_char(
                system.fonts().as_ref(),
                character,
                face,
                size_key(size),
            );
        }
        size * 0.5
    }

    fn ascent(&self, face: &RenderFontFace, size: FontSizeKey) -> f32 {
        let gui_face = gui_face(face);
        let size = size.to_px();
        if let Some(metrics) = self.registry.vertical_metrics(&gui_face, size) {
            return metrics.ascent;
        }
        if let Some(system) = &self.system {
            return GlyphProvider::ascent(system.fonts().as_ref(), face, size_key(size));
        }
        size * 0.8
    }

    fn descent(&self, face: &RenderFontFace, size: FontSizeKey) -> f32 {
        let gui_face = gui_face(face);
        let size = size.to_px();
        if let Some(metrics) = self.registry.vertical_metrics(&gui_face, size) {
            return metrics.descent;
        }
        if let Some(system) = &self.system {
            return GlyphProvider::descent(system.fonts().as_ref(), face, size_key(size));
        }
        -size * 0.2
    }

    fn line_gap(&self, face: &RenderFontFace, size: FontSizeKey) -> f32 {
        let gui_face = gui_face(face);
        let size = size.to_px();
        if let Some(metrics) = self.registry.vertical_metrics(&gui_face, size) {
            return metrics.line_gap;
        }
        if let Some(system) = &self.system {
            return GlyphProvider::line_gap(system.fonts().as_ref(), face, size_key(size));
        }
        0.0
    }

    fn rasterize(
        &self,
        face: &RenderFontFace,
        size: FontSizeKey,
        character: char,
    ) -> Result<Option<RasterGlyph>, TextError> {
        let gui_face = gui_face(face);
        if let Some(glyph) = self.registry.rasterize(character, &gui_face, size.to_px()) {
            return Ok(Some(RasterGlyph {
                width: glyph.width,
                height: glyph.height,
                left: glyph.left,
                top: glyph.top,
                advance: glyph.advance,
                coverage: glyph.coverage,
            }));
        }
        if let Some(system) = &self.system {
            return GlyphProvider::rasterize(system.fonts().as_ref(), face, size, character);
        }
        Ok(None)
    }

    fn shape(
        &self,
        face: &RenderFontFace,
        size: FontSizeKey,
        text: &str,
    ) -> Option<Vec<RenderShapedGlyph>> {
        let gui_face = gui_face(face);
        self.registry
            .shape(text, &gui_face, size.to_px())
            .map(|glyphs| {
                glyphs
                    .into_iter()
                    .map(|glyph| RenderShapedGlyph {
                        glyph_id: glyph.glyph_id,
                        advance: glyph.advance,
                        x_offset: glyph.x_offset,
                        y_offset: glyph.y_offset,
                        cluster: glyph.cluster,
                    })
                    .collect()
            })
    }

    fn rasterize_glyph(
        &self,
        face: &RenderFontFace,
        size: FontSizeKey,
        glyph_id: u32,
    ) -> Result<Option<RasterGlyph>, TextError> {
        let gui_face = gui_face(face);
        Ok(self
            .registry
            .rasterize_glyph(glyph_id, &gui_face, size.to_px())
            .map(|glyph| RasterGlyph {
                width: glyph.width,
                height: glyph.height,
                left: glyph.left,
                top: glyph.top,
                advance: glyph.advance,
                coverage: glyph.coverage,
            }))
    }
}

fn size_key(size: f32) -> FontSizeKey {
    FontSizeKey::from_px(size)
}

fn quantise(size: f32) -> f32 {
    FontSizeKey::from_px(size).to_px()
}

fn render_style(style: &GuiTextStyle, size: f32) -> RenderTextStyle {
    RenderTextStyle {
        font: render_face(&style.font),
        size: Some(size),
    }
}

fn render_face(face: &GuiFontFace) -> RenderFontFace {
    RenderFontFace {
        family: match &face.family {
            GuiFontFamily::Default => RenderFontFamily::Default,
            GuiFontFamily::Named(name) => RenderFontFamily::Named(name.clone()),
        },
        weight: RenderFontWeight(face.weight.0),
        italic: face.italic,
    }
}

fn gui_face(face: &RenderFontFace) -> GuiFontFace {
    GuiFontFace {
        family: match &face.family {
            RenderFontFamily::Default => GuiFontFamily::Default,
            RenderFontFamily::Named(name) => GuiFontFamily::Named(name.clone()),
        },
        weight: GuiFontWeight(face.weight.0),
        italic: face.italic,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::ContentConfig;
    use crate::engine::ContentHost;

    #[test]
    fn an_empty_content_host_reports_no_packaged_families() {
        let host = Rc::new(std::cell::RefCell::new(ContentHost::empty(".")));
        let fonts = PackageFonts::new(host);
        assert!(!fonts.has_package_fonts());
        // System fonts may exist, but the package path must not invent one.
        assert_eq!(fonts.default_family_name(), None);
    }

    #[test]
    fn package_font_source_reads_from_the_content_directory() {
        let directory =
            std::env::temp_dir().join(format!("rbx-player-fonts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(directory.join("rbxasset/fonts/families")).expect("dirs");
        fs::write(
            directory.join("rbxasset/fonts/families/BuilderSans.json"),
            br#"{"name":"Open Test","faces":[
                {"name":"Regular","weight":400,"style":"normal",
                 "assetId":"rbxasset://fonts/OpenTestSans-Regular.ttf"}
            ]}"#,
        )
        .expect("family");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../rbx-gui/testdata/OpenTestSans-Regular.ttf"),
            directory.join("rbxasset/fonts/OpenTestSans-Regular.ttf"),
        )
        .expect("face");
        let config = ContentConfig::resolve(Path::new("unused.rbxlx"), Some(directory.clone()))
            .expect("config");
        let host = Rc::new(std::cell::RefCell::new(
            ContentHost::new(&config).expect("host"),
        ));
        let fonts = PackageFonts::new(host);
        assert!(fonts.has_package_fonts());
        assert_eq!(fonts.default_family_name().as_deref(), Some("Open Test"));
        let _ = fs::remove_dir_all(directory);
    }
}
