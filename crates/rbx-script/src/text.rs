//! Text measurement for `TextService`, backed by the renderer's font engine.
//!
//! `TextService:GetTextSize` and `GetTextBoundsAsync` must report the same
//! extents the GUI lays out and draws: the host installs a
//! [`TextMeasure`] over the same font registry the renderer uses. Without a
//! provider (a headless test context) the host falls back to a deterministic
//! per-character estimate so the members stay callable.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use rbx_math::Vector2;
use rbx_variant::FontStyle;

use crate::host::HostState;

/// The measured extent of one string.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MeasuredText {
    /// The glyph extent, without alignment or padding.
    pub bounds: Vector2,
    /// The height of one line, in both components.
    pub line_height: Vector2,
}

/// Measures text with the rendering font engine.
///
/// `family` is the resolved family name of the legacy `Enum.Font` item (empty
/// means the engine's default UI family); `weight` is its numeric weight and
/// `italic` its slant. `frame_width` is the wrapping width in pixels, or zero
/// for no wrapping.
pub trait TextMeasure: fmt::Debug {
    /// Measures `text` at `size` pixels.
    fn measure(
        &self,
        text: &str,
        size: f32,
        family: &str,
        weight: u16,
        italic: bool,
        frame_width: f32,
    ) -> MeasuredText;
}

/// Computes a text object's read-only `TextBounds` on demand.
///
/// `TextBounds` is a computed property: it must reflect the label's current
/// text and width constraint when a script reads it, not the value the GUI
/// layout wrote at the end of the previous frame. The integration installs a
/// provider over the same text layout and font metrics the renderer uses.
pub trait TextBoundsProvider: fmt::Debug {
    /// The bounds of `instance`'s text content, or `None` for a non-text
    /// instance.
    fn text_bounds(&self, instance: &rbx_dom::Instance) -> Option<Vector2>;
}

/// The font a `TextService` request names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TextFont {
    /// A legacy `Enum.Font` item, already reduced to its face parts. `None`
    /// is an omitted or unknown item and uses the default UI family.
    Legacy(Option<u32>),
    /// A modern `Font` datatype.
    Face {
        /// The family name, possibly a family asset URI.
        family: String,
        /// Numeric weight, 100..=900.
        weight: u16,
        /// Whether the face is italic.
        italic: bool,
    },
}

/// Measures a `TextService` request through the installed provider.
///
/// The second tuple element is the single-line height.
pub(crate) fn measure(
    host: &Rc<RefCell<HostState>>,
    text: &str,
    size: f32,
    font: TextFont,
    frame_width: f32,
) -> (Vector2, Vector2) {
    let size = size.max(1.0);
    let (family, weight, italic) = match font {
        TextFont::Legacy(value) => value
            .and_then(crate::api::legacy_font_face)
            .map(|face| (face.family, face.weight, face.style == FontStyle::Italic))
            .unwrap_or_default(),
        TextFont::Face {
            family,
            weight,
            italic,
        } => (family, weight, italic),
    };
    let provider = host.borrow().text_measure.clone();
    if let Some(provider) = provider {
        let measured = provider.measure(text, size, &family, weight, italic, frame_width);
        return (measured.bounds, measured.line_height);
    }
    fallback_measure(text, size, frame_width)
}

/// The deterministic estimate used when no font engine is installed.
///
/// It is the historical 0.55 em advance; tests that need real metrics install
/// a provider.
fn fallback_measure(text: &str, size: f32, frame: f32) -> (Vector2, Vector2) {
    let mut lines = 0.0f32;
    let mut widest = 0.0f32;
    for line in text.split('\n') {
        lines += 1.0;
        let mut width = 0.0f32;
        for character in line.chars() {
            width += if character.is_whitespace() {
                size * 0.3
            } else if character.is_ascii_punctuation() {
                size * 0.35
            } else {
                size * 0.55
            };
        }
        if frame > 0.0 && width > frame {
            let wrapped = (width / frame).ceil().max(1.0);
            lines += wrapped - 1.0;
            width = frame;
        }
        widest = widest.max(width);
    }
    let height = lines.max(1.0) * size * 1.2;
    (Vector2::new(widest, height), Vector2::new(height, height))
}
