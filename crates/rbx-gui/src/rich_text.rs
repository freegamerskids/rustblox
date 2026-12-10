//! Rich-text parsing and styled grapheme clusters.

use rbx_math::Color3;
use unicode_segmentation::UnicodeSegmentation;

use crate::enums::{
    FontFace, FontFamily, FontWeight, LineJoinMode, StrokeSizingMode, TextDirection,
};
use crate::node::TextStroke;

/// Styling applied to one run of glyphs.
///
/// Every field is inherited from the enclosing run; a tag overrides only the
/// attributes it names.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextStyle {
    /// The font face.
    pub font: FontFace,
    /// A run-specific pixel size, or `None` to use the label's effective size.
    pub size: Option<f32>,
    /// A run-specific glyph colour.
    pub color: Option<Color3>,
    /// A run-specific glyph transparency.
    pub transparency: Option<f32>,
    /// Underline the run.
    pub underline: bool,
    /// Strike through the run.
    pub strikethrough: bool,
    /// Render clusters in uppercase.
    pub uppercase: bool,
    /// Render lowercase letters as small capitals.
    pub smallcaps: bool,
    /// A run-specific outline.
    pub stroke: Option<TextStrokeStyle>,
    /// A background highlight behind the run.
    pub mark: Option<MarkStyle>,
    /// The run's base direction.
    pub direction: TextDirection,
}

impl TextStyle {
    /// Builds the style a label applies to unstyled text.
    pub fn base(font: &FontFace, color: Color3, transparency: f32) -> Self {
        Self {
            font: font.clone(),
            size: None,
            color: Some(color),
            transparency: Some(transparency),
            ..Self::default()
        }
    }

    /// The pixel size of a cluster, using `base_size` when the run has no
    /// override.
    pub fn size_or(&self, base_size: f32) -> f32 {
        self.size.unwrap_or(base_size)
    }

    /// The effective glyph colour.
    pub fn color_or(&self, base: Color3) -> Color3 {
        self.color.unwrap_or(base)
    }

    /// The effective glyph transparency.
    pub fn transparency_or(&self, base: f32) -> f32 {
        self.transparency.unwrap_or(base)
    }

    /// The text as it is drawn, applying uppercase or small-capital shaping.
    pub fn render_text(&self, text: &str) -> String {
        if self.uppercase {
            text.to_uppercase()
        } else if self.smallcaps {
            let mut rendered = String::with_capacity(text.len());
            for character in text.chars() {
                if character.is_lowercase() {
                    rendered.extend(character.to_uppercase());
                } else {
                    rendered.push(character);
                }
            }
            rendered
        } else {
            text.to_string()
        }
    }
}

/// A text outline declared by a `<stroke>` tag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStrokeStyle {
    /// Outline colour.
    pub color: Color3,
    /// Outline transparency.
    pub transparency: f32,
    /// Outline thickness.
    pub thickness: f32,
    /// Join style.
    pub join: LineJoinMode,
    /// Thickness units.
    pub sizing: StrokeSizingMode,
}

impl Default for TextStrokeStyle {
    fn default() -> Self {
        Self {
            color: Color3::new(0.0, 0.0, 0.0),
            transparency: 1.0,
            thickness: 1.0,
            join: LineJoinMode::Round,
            sizing: StrokeSizingMode::FixedSize,
        }
    }
}

impl From<TextStroke> for TextStrokeStyle {
    fn from(stroke: TextStroke) -> Self {
        Self {
            color: stroke.color,
            transparency: stroke.transparency,
            thickness: stroke.thickness,
            ..Self::default()
        }
    }
}

/// A background highlight declared by a `<mark>` tag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkStyle {
    /// Highlight colour.
    pub color: Color3,
    /// Highlight transparency.
    pub transparency: f32,
}

impl Default for MarkStyle {
    fn default() -> Self {
        Self {
            color: Color3::new(1.0, 1.0, 0.0),
            transparency: 0.0,
        }
    }
}

/// One shaped grapheme cluster with its style.
#[derive(Debug, Clone, PartialEq)]
pub struct StyledCluster {
    /// The cluster's source text.
    pub text: String,
    /// The resolved style.
    pub style: TextStyle,
    /// Whether the cluster is an explicit line break.
    pub line_break: bool,
}

/// The parsed result of a rich-text string.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RichText {
    /// The text with tags and comments removed and escapes decoded.
    pub content_text: String,
    /// The styled grapheme clusters, in order.
    pub clusters: Vec<StyledCluster>,
}

/// Parses [`crate::node::TextProps::text`] into styled clusters.
///
/// When `rich` is false the string is not scanned for tags but escapes are
/// still decoded, matching `ContentText` for plain text equal to `Text`.
/// `size_range` clamps a numeric `<font size>` attribute.
pub fn parse(text: &str, rich: bool, base: &TextStyle, size_range: (f32, f32)) -> RichText {
    let chars = if rich {
        tokenize_rich(text, base, size_range)
    } else {
        text.chars()
            .map(|character| (character, base.clone()))
            .collect()
    };
    let mut content_text = String::with_capacity(text.len());
    let mut styles = Vec::with_capacity(chars.len());
    for (character, style) in chars {
        content_text.push(character);
        styles.push(style);
    }
    let mut clusters = Vec::new();
    let mut char_index = 0;
    for grapheme in content_text.graphemes(true) {
        let count = grapheme.chars().count();
        let style = styles
            .get(char_index)
            .cloned()
            .unwrap_or_else(|| base.clone());
        char_index += count;
        let line_break = grapheme.contains('\n');
        clusters.push(StyledCluster {
            text: grapheme.to_string(),
            style,
            line_break,
        });
    }
    RichText {
        content_text,
        clusters,
    }
}

fn decode_escape(text: &str) -> Option<(char, usize)> {
    let end = text.find(';')?;
    if end > 7 {
        return None;
    }
    let decoded = match &text[..=end] {
        "&lt;" => '<',
        "&gt;" => '>',
        "&amp;" => '&',
        "&quot;" => '"',
        "&apos;" => '\'',
        _ => return None,
    };
    Some((decoded, end + 1))
}

fn tokenize_rich(text: &str, base: &TextStyle, size_range: (f32, f32)) -> Vec<(char, TextStyle)> {
    let mut output = Vec::with_capacity(text.len());
    let mut stack: Vec<(&'static str, TextStyle)> = Vec::new();
    let mut current = base.clone();
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        if rest.starts_with("<!--") {
            if let Some(end) = rest.find("-->") {
                index += end + 3;
                continue;
            }
            push_literal(rest, &current, &mut output);
            break;
        }
        if rest.starts_with('<')
            && let Some(end) = rest.find('>')
        {
            {
                let tag_text = &rest[1..end];
                let literal_length = end + 1;
                match parse_tag(tag_text) {
                    Tag::LineBreak => {
                        output.push(('\n', current.clone()));
                        index += literal_length;
                    }
                    Tag::Open(name, attrs) => {
                        let mut style = current.clone();
                        apply_attributes(name, &attrs, &mut style, size_range);
                        stack.push((name, current.clone()));
                        current = style;
                        index += literal_length;
                    }
                    Tag::Close(name) => {
                        if let Some((open, previous)) = stack.last()
                            && *open == name
                        {
                            current = previous.clone();
                            stack.pop();
                            index += literal_length;
                            continue;
                        }
                        push_literal(&rest[..literal_length], &current, &mut output);
                        index += literal_length;
                    }
                    Tag::Ignore => {
                        index += literal_length;
                    }
                    Tag::Unknown => {
                        push_literal(&rest[..literal_length], &current, &mut output);
                        index += literal_length;
                    }
                }
                continue;
            }
        }
        if rest.starts_with('&')
            && let Some((decoded, length)) = decode_escape(rest)
        {
            output.push((decoded, current.clone()));
            index += length;
            continue;
        }
        let character = rest.chars().next().expect("non-empty remainder");
        output.push((character, current.clone()));
        index += character.len_utf8();
    }
    output
}

fn push_literal(text: &str, style: &TextStyle, output: &mut Vec<(char, TextStyle)>) {
    for character in text.chars() {
        output.push((character, style.clone()));
    }
}

enum Tag {
    Open(&'static str, Vec<(String, String)>),
    Close(&'static str),
    LineBreak,
    Ignore,
    Unknown,
}

fn parse_tag(content: &str) -> Tag {
    let content = content.trim();
    if content.is_empty() {
        return Tag::Unknown;
    }
    let closing = content.starts_with('/');
    let content = content.trim_start_matches('/').trim();
    let self_closing = content.ends_with('/');
    let content = content.trim_end_matches('/').trim();
    let mut pieces = content.splitn(2, char::is_whitespace);
    let name = pieces.next().unwrap_or("").to_ascii_lowercase();
    let rest = pieces.next().unwrap_or("");
    let Some(canonical) = canonical_name(&name) else {
        return Tag::Unknown;
    };
    if closing {
        if self_closing {
            return Tag::Unknown;
        }
        return Tag::Close(canonical);
    }
    if canonical == "br" {
        return Tag::LineBreak;
    }
    let attrs = parse_attributes(rest);
    if self_closing {
        if attrs.is_empty() {
            Tag::Ignore
        } else {
            Tag::Open(canonical, attrs)
        }
    } else {
        Tag::Open(canonical, attrs)
    }
}

fn canonical_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "b" => "b",
        "i" => "i",
        "u" => "u",
        "s" => "s",
        "uppercase" | "uc" => "uppercase",
        "smallcaps" | "sc" => "smallcaps",
        "font" => "font",
        "stroke" => "stroke",
        "mark" => "mark",
        "br" => "br",
        _ => return None,
    })
}

fn parse_attributes(text: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let mut index = 0;
    let bytes = text.as_bytes();
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let key_start = index;
        while index < bytes.len()
            && (bytes[index].is_ascii_alphanumeric()
                || bytes[index] == b'-'
                || bytes[index] == b'_')
        {
            index += 1;
        }
        if key_start == index {
            index += 1;
            continue;
        }
        let key = text[key_start..index].to_ascii_lowercase();
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let value = if bytes[index] == b'"' || bytes[index] == b'\'' {
            let quote = bytes[index];
            index += 1;
            let start = index;
            while index < bytes.len() && bytes[index] != quote {
                index += 1;
            }
            let value = text[start..index].to_string();
            if index < bytes.len() {
                index += 1;
            }
            value
        } else {
            let start = index;
            while index < bytes.len() && !bytes[index].is_ascii_whitespace() && bytes[index] != b'/'
            {
                index += 1;
            }
            text[start..index].to_string()
        };
        attributes.push((key, value));
    }
    attributes
}

fn apply_attributes(
    name: &'static str,
    attributes: &[(String, String)],
    style: &mut TextStyle,
    size_range: (f32, f32),
) {
    match name {
        "b" => style.font.weight = style.font.weight.max(FontWeight::BOLD),
        "i" => style.font.italic = true,
        "u" => style.underline = true,
        "s" => style.strikethrough = true,
        "uppercase" => style.uppercase = true,
        "smallcaps" => style.smallcaps = true,
        "font" => {
            for (key, value) in attributes {
                match key.as_str() {
                    "color" => {
                        if let Some(color) = parse_color(value) {
                            style.color = Some(color);
                        }
                    }
                    "size" => {
                        if let Ok(size) = value.trim().parse::<f32>() {
                            style.size = Some(size.clamp(size_range.0, size_range.1));
                        }
                    }
                    "face" | "family" => {
                        style.font.family = FontFamily::Named(value.clone());
                    }
                    "weight" => {
                        if let Some(weight) = FontWeight::parse(value) {
                            style.font.weight = weight;
                        }
                    }
                    "transparency" => {
                        if let Ok(transparency) = value.trim().parse::<f32>() {
                            style.transparency = Some(transparency.clamp(0.0, 1.0));
                        }
                    }
                    _ => {}
                }
            }
        }
        "stroke" => {
            let mut stroke = style.stroke.unwrap_or_default();
            for (key, value) in attributes {
                match key.as_str() {
                    "color" => {
                        if let Some(color) = parse_color(value) {
                            stroke.color = color;
                        }
                    }
                    "thickness" | "th" => {
                        if let Ok(thickness) = value.trim().parse::<f32>() {
                            stroke.thickness = thickness.max(0.0);
                        }
                    }
                    "transparency" | "tr" => {
                        if let Ok(transparency) = value.trim().parse::<f32>() {
                            stroke.transparency = transparency.clamp(0.0, 1.0);
                        }
                    }
                    "joins" => {
                        if let Some(join) = parse_join(value) {
                            stroke.join = join;
                        }
                    }
                    "sizing" => {
                        if let Some(sizing) = parse_sizing(value) {
                            stroke.sizing = sizing;
                        }
                    }
                    _ => {}
                }
            }
            style.stroke = Some(stroke);
        }
        "mark" => {
            let mut mark = style.mark.unwrap_or_default();
            for (key, value) in attributes {
                match key.as_str() {
                    "color" => {
                        if let Some(color) = parse_color(value) {
                            mark.color = color;
                        }
                    }
                    "transparency" | "tr" => {
                        if let Ok(transparency) = value.trim().parse::<f32>() {
                            mark.transparency = transparency.clamp(0.0, 1.0);
                        }
                    }
                    _ => {}
                }
            }
            style.mark = Some(mark);
        }
        _ => {}
    }
}

fn parse_join(value: &str) -> Option<LineJoinMode> {
    Some(match value.to_ascii_lowercase().as_str() {
        "round" => LineJoinMode::Round,
        "bevel" => LineJoinMode::Bevel,
        "miter" | "mitre" => LineJoinMode::Miter,
        _ => return None,
    })
}

fn parse_sizing(value: &str) -> Option<StrokeSizingMode> {
    Some(match value.to_ascii_lowercase().as_str() {
        "fixed" | "fixedsize" => StrokeSizingMode::FixedSize,
        "scaled" | "scaledsize" => StrokeSizingMode::ScaledSize,
        _ => return None,
    })
}

/// Parses `#RRGGBB` and `rgb(r,g,b)` colour attributes.
pub fn parse_color(value: &str) -> Option<Color3> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix('#') {
        if hex.len() != 6 || !hex.chars().all(|character| character.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |range: std::ops::Range<usize>| {
            u8::from_str_radix(&hex[range], 16)
                .ok()
                .map(|byte| byte as f32 / 255.0)
        };
        return Some(Color3::new(channel(0..2)?, channel(2..4)?, channel(4..6)?));
    }
    let lower = value.to_ascii_lowercase();
    let inner = lower.strip_prefix("rgb(")?.strip_suffix(')')?;
    let mut channels = inner
        .split(',')
        .map(|channel| channel.trim().parse::<f32>());
    let red = channels.next()?.ok()?;
    let green = channels.next()?.ok()?;
    let blue = channels.next()?.ok()?;
    if channels.next().is_some() {
        return None;
    }
    Some(Color3::from_rgb(
        red.clamp(0.0, 255.0),
        green.clamp(0.0, 255.0),
        blue.clamp(0.0, 255.0),
    ))
}

#[cfg(test)]
mod tests {
    use super::{TextStyle, parse, parse_color};
    use crate::enums::FontWeight;
    use crate::node::TextStroke;
    use rbx_math::Color3;

    fn base() -> TextStyle {
        TextStyle::base(&Default::default(), Color3::new(0.0, 0.0, 0.0), 0.0)
    }

    #[test]
    fn plain_text_preserves_escapes_literally() {
        let parsed = parse("10 &lt; 100", false, &base(), (1.0, 100.0));
        assert_eq!(parsed.content_text, "10 &lt; 100");
    }

    #[test]
    fn rich_escapes_decode() {
        let parsed = parse("10 &lt; 100", true, &base(), (1.0, 100.0));
        assert_eq!(parsed.content_text, "10 < 100");
        assert_eq!(parsed.clusters.len(), 8);
    }

    #[test]
    fn bold_and_colour_runs() {
        let parsed = parse(
            "<b>Hi</b> <font color=\"#FF0000\">there</font>",
            true,
            &base(),
            (1.0, 100.0),
        );
        assert_eq!(parsed.content_text, "Hi there");
        let hi: String = parsed.clusters[0..2]
            .iter()
            .map(|cluster| cluster.text.as_str())
            .collect();
        assert_eq!(hi, "Hi");
        assert_eq!(parsed.clusters[0].style.font.weight, FontWeight::BOLD);
        assert_eq!(parsed.clusters[2].text, " ");
        assert_eq!(
            parsed.clusters[3].style.color,
            Some(Color3::new(1.0, 0.0, 0.0))
        );
    }

    #[test]
    fn comments_produce_no_glyphs() {
        let parsed = parse("a<!-- ignore -->b", true, &base(), (1.0, 100.0));
        assert_eq!(parsed.content_text, "ab");
        assert_eq!(parsed.clusters.len(), 2);
    }

    #[test]
    fn unknown_and_mismatched_tags_are_literal() {
        let parsed = parse("<wat>x</b>", true, &base(), (1.0, 100.0));
        assert_eq!(parsed.content_text, "<wat>x</b>");
    }

    #[test]
    fn unclosed_recognized_tag_styles_to_the_end() {
        let parsed = parse("<b>bold", true, &base(), (1.0, 100.0));
        assert_eq!(parsed.content_text, "bold");
        assert!(
            parsed
                .clusters
                .iter()
                .all(|cluster| cluster.style.font.weight == FontWeight::BOLD)
        );
    }

    #[test]
    fn br_becomes_a_line_break_cluster() {
        let parsed = parse("a<br/>b", true, &base(), (1.0, 100.0));
        assert_eq!(parsed.content_text, "a\nb");
        assert!(parsed.clusters.iter().any(|cluster| cluster.line_break));
    }

    #[test]
    fn stroke_tag_parses_attributes() {
        let parsed = parse(
            "<stroke color=\"#00FF00\" thickness=\"3\" transparency=\"0.25\">x</stroke>",
            true,
            &base(),
            (1.0, 100.0),
        );
        let stroke = parsed.clusters[0].style.stroke.expect("stroke");
        assert_eq!(stroke.color, Color3::new(0.0, 1.0, 0.0));
        assert_eq!(stroke.thickness, 3.0);
        assert_eq!(stroke.transparency, 0.25);
    }

    #[test]
    fn tag_does_not_split_a_grapheme() {
        let parsed = parse("e\u{301}<b>!</b>", true, &base(), (1.0, 100.0));
        assert_eq!(parsed.clusters.len(), 2);
        assert_eq!(parsed.clusters[0].text, "e\u{301}");
        assert_eq!(parsed.clusters[0].style.font.weight, FontWeight::REGULAR);
    }

    #[test]
    fn colours_accept_hex_and_rgb() {
        assert_eq!(
            parse_color("#010203"),
            Some(Color3::from_rgb(1.0, 2.0, 3.0))
        );
        assert_eq!(
            parse_color("rgb(255, 0, 0)"),
            Some(Color3::new(1.0, 0.0, 0.0))
        );
        assert_eq!(parse_color("#GGGGGG"), None);
    }

    #[test]
    fn text_stroke_converts_to_a_run_stroke() {
        let style: super::TextStrokeStyle = TextStroke {
            color: Color3::new(0.5, 0.5, 0.5),
            transparency: 0.0,
            thickness: 2.0,
        }
        .into();
        assert_eq!(style.thickness, 2.0);
    }
}
