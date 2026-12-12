//! Text measurement, wrapping, truncation and alignment.

use rbx_math::{Color3, Rect, Vector2};

use crate::enums::{TextTruncate, TextXAlignment, TextYAlignment};
use crate::node::{TextProps, TextSizeConstraint};
use crate::rich_text::{StyledCluster, TextStyle, parse};

/// A deterministic font-measurement provider.
///
/// The engine's font rasterisation, fallback chain and shaping are renderer
/// data. The layout only needs the advance of one shaped grapheme cluster in
/// a given style, so tests and platform fonts supply this trait.
pub trait FontMetrics {
    /// The advance width of `cluster` in `style`.
    fn advance(&self, cluster: &str, style: &TextStyle) -> f32;

    /// The advance of one shaped run, after ligature substitution and
    /// kerning.
    ///
    /// `None` means the provider has no run shaping and the caller sums the
    /// per-cluster advances. A provider that shapes must return the same
    /// value the renderer's shaper produces, so `TextBounds` and the drawn
    /// glyphs stay consistent.
    fn shaped_advance(&self, _text: &str, _style: &TextStyle) -> Option<f32> {
        None
    }
}

/// Where a line's glyphs start inside the content box.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextLineOrigin {
    /// The line's left edge relative to the content box origin.
    pub x: f32,
    /// The line's top edge relative to the content box origin.
    pub y: f32,
}

/// One laid-out line of styled grapheme clusters.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLine {
    /// The clusters in visual order.
    pub clusters: Vec<StyledCluster>,
    /// The sum of the clusters' advances.
    pub width: f32,
    /// The line's height, `max cluster size * LineHeight`.
    pub height: f32,
    /// The line's top-left corner inside the content box.
    pub origin: TextLineOrigin,
    /// Draw runs after alignment and `MaxVisibleGraphemes` filtering.
    pub runs: Vec<TextRun>,
}

/// One drawable run of glyphs with a uniform style.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun {
    /// The text to shape, after uppercase or small-capital rendering.
    pub text: String,
    /// The run's style.
    pub style: TextStyle,
    /// The run's top-left corner relative to the content box origin.
    pub position: Vector2,
    /// The run's advance width.
    pub width: f32,
}

/// A focused text box's caret, relative to the content-box origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextCaret {
    /// The caret bar's top-left corner.
    pub position: Vector2,
    /// The bar's width in pixels.
    pub width: f32,
    /// The bar's height in pixels.
    pub height: f32,
    /// The bar's colour.
    pub color: Color3,
    /// The bar's transparency, `1` invisible.
    pub transparency: f32,
}

/// One selection highlight of a focused text box, relative to the content-box
/// origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSelection {
    /// The highlighted rectangle.
    pub rect: Rect,
    /// The highlight colour.
    pub color: Color3,
    /// The highlight transparency, `1` invisible.
    pub transparency: f32,
}

/// The measured result of laying text out in a content box.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextLayout {
    /// The string with rich-text markup removed and escapes decoded.
    pub content_text: String,
    /// The effective font size used for unstyled clusters.
    pub effective_text_size: f32,
    /// The line-spacing multiplier after clamping.
    pub line_height: f32,
    /// The measured glyph extent, excluding alignment and padding.
    pub text_bounds: Vector2,
    /// Whether all text was rendered at the requested size without clipping
    /// or ellipsis truncation.
    pub text_fits: bool,
    /// The rendered lines.
    pub lines: Vec<TextLine>,
    /// Whether any line was ellipsis-truncated.
    pub truncated: bool,
    /// The number of lines dropped because they exceeded the content height.
    pub dropped_lines: usize,
    /// The caret bar of a focused text box.
    pub caret: Option<TextCaret>,
    /// Selection highlights of a focused text box.
    pub selection: Vec<TextSelection>,
}

/// The caret bar width in logical pixels.
const CARET_WIDTH: f32 = 2.0;
/// The accent used for a text selection highlight.
const SELECTION_COLOR: Color3 = Color3::new(0.35, 0.55, 1.0);
/// The transparency of a text selection highlight.
const SELECTION_TRANSPARENCY: f32 = 0.55;

const EPSILON: f32 = 1e-4;

impl TextLayout {
    /// Measures `props` in a content box of `content_size`.
    ///
    /// `constraint` limits the integer size search for `TextScaled`.
    /// `unbounded_height` measures wrapping without dropping lines, which is
    /// what an `AutomaticSize = Y` label needs.
    pub fn compute(
        props: &TextProps,
        content_size: Vector2,
        constraint: Option<TextSizeConstraint>,
        unbounded_height: bool,
        font: &dyn FontMetrics,
    ) -> Self {
        Self::compute_scaled(props, content_size, constraint, unbounded_height, 1.0, font)
    }

    /// Measures `props` after applying an outer `UIScale` multiplier to every
    /// glyph size, line height and text-size constraint bound.
    pub fn compute_scaled(
        props: &TextProps,
        content_size: Vector2,
        constraint: Option<TextSizeConstraint>,
        unbounded_height: bool,
        scale: f32,
        font: &dyn FontMetrics,
    ) -> Self {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let (min_size, max_size) = size_range(constraint);
        let min_size = min_size * scale;
        let max_size = max_size * scale;
        let multiplier = props.line_height.clamp(1.0, 3.0);
        let requested = (props.text_size * scale).clamp(min_size, max_size);
        let range = (min_size, max_size);
        if props.text_scaled {
            let min_integer = min_size.floor() as i32;
            let max_integer = max_size.floor() as i32;
            let mut best: Option<Self> = None;
            let mut chosen = min_integer;
            for size in (min_integer..=max_integer).rev() {
                let candidate = Self::layout_at(
                    props,
                    content_size,
                    size as f32,
                    multiplier,
                    range,
                    true,
                    unbounded_height,
                    scale,
                    font,
                );
                if candidate.text_fits {
                    chosen = size;
                    best = Some(candidate);
                    break;
                }
            }
            let mut result = best.unwrap_or_else(|| {
                Self::layout_at(
                    props,
                    content_size,
                    min_integer as f32,
                    multiplier,
                    range,
                    true,
                    unbounded_height,
                    scale,
                    font,
                )
            });
            result.effective_text_size = chosen as f32;
            result.text_fits = result.text_fits && (chosen as f32) >= requested;
            result
        } else {
            Self::layout_at(
                props,
                content_size,
                requested,
                multiplier,
                range,
                props.wrapped,
                unbounded_height,
                scale,
                font,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_at(
        props: &TextProps,
        content_size: Vector2,
        text_size: f32,
        multiplier: f32,
        range: (f32, f32),
        wrapped: bool,
        unbounded_height: bool,
        scale: f32,
        font: &dyn FontMetrics,
    ) -> Self {
        let mut base = base_style(props);
        if let Some(stroke) = &mut base.stroke {
            stroke.thickness *= scale;
        }
        let parsed = parse(props.displayed_text(), props.rich_text, &base, range);
        let editing = caret_range(props, parsed.content_text.len());
        if parsed.clusters.is_empty() {
            let caret = editing.map(|_| TextCaret {
                position: Vector2::ZERO,
                width: CARET_WIDTH,
                height: text_size * multiplier,
                color: props.color,
                transparency: props.transparency,
            });
            return Self {
                content_text: parsed.content_text,
                effective_text_size: text_size,
                line_height: multiplier,
                text_fits: true,
                caret,
                ..Self::default()
            };
        }
        let clusters: Vec<MeasuredCluster> = parsed
            .clusters
            .iter()
            .map(|cluster| {
                let mut style = cluster.style.clone();
                style.size = Some(
                    style
                        .size
                        .map_or(text_size, |size| size * scale)
                        .clamp(range.0, range.1),
                );
                if let Some(stroke) = &mut style.stroke {
                    stroke.thickness *= scale;
                }
                let width = if cluster.line_break {
                    0.0
                } else {
                    font.advance(&cluster.text, &style)
                };
                MeasuredCluster {
                    text: cluster.text.clone(),
                    style,
                    line_break: cluster.line_break,
                    width,
                }
            })
            .collect();

        let mut segments: Vec<Vec<MeasuredCluster>> = vec![Vec::new()];
        for cluster in clusters {
            if cluster.line_break {
                segments.push(Vec::new());
            } else {
                segments
                    .last_mut()
                    .expect("segments always has one entry")
                    .push(cluster);
            }
        }
        let mut lines: Vec<Vec<MeasuredCluster>> = Vec::new();
        for segment in segments {
            if wrapped {
                lines.extend(wrap_segment(&segment, content_size.x));
            } else {
                lines.push(segment);
            }
        }

        // Wrapped text is laid out inside the box height, so lines that would
        // fall below it are not rendered. Unwrapped text is not constrained
        // vertically: a label may be shorter than its text (core UI name
        // labels are zero-height by design) and the glyphs still render.
        let clip_to_height = wrapped && !unbounded_height;
        let mut retained: Vec<(Vec<MeasuredCluster>, f32, f32)> = Vec::new();
        let mut running_height = 0.0;
        let mut dropped_lines = 0;
        for (index, line) in lines.iter().enumerate() {
            let height = line_height(line, text_size, multiplier);
            if clip_to_height && running_height + height > content_size.y + EPSILON {
                dropped_lines = lines.len() - index;
                break;
            }
            running_height += height;
            retained.push((line.clone(), height, running_height - height));
        }

        let mut truncated = false;
        if props.truncate != TextTruncate::None {
            let last = retained.len().saturating_sub(1);
            for (index, (line, _, _)) in retained.iter_mut().enumerate() {
                if wrapped && index != last {
                    continue;
                }
                // The glyphs are shaped with ligature and kerning substitution,
                // so the drawn extent can be narrower than the sum of the
                // unshaped cluster advances. Truncation is decided on the
                // shaped extent; otherwise a label sized exactly to its
                // `AutomaticSize` text loses a character to the ellipsis.
                let mut unlimited = -1;
                let width = runs_extent(&build_runs(line, &mut unlimited, font));
                if width > content_size.x + EPSILON {
                    let ellipsis_width = font.advance("...", &base_with_size(&base, text_size));
                    let cut = truncate_line(
                        line,
                        content_size.x,
                        ellipsis_width,
                        props.truncate,
                        &base_with_size(&base, text_size),
                        font,
                    );
                    *line = cut;
                    truncated = true;
                }
            }
        }

        let text_height = retained.iter().map(|(_, height, _)| *height).sum::<f32>();
        let block_y = match props.y_alignment {
            TextYAlignment::Top => 0.0,
            TextYAlignment::Center => (content_size.y - text_height) * 0.5,
            TextYAlignment::Bottom => content_size.y - text_height,
        };
        // Runs are built before alignment because shaped advances (ligature
        // substitution) decide the line extent that alignment, `TextBounds`
        // and the `TextScaled` fit test all use.
        let mut visible_budget = props.max_visible_graphemes;
        let mut prepared = Vec::with_capacity(retained.len());
        for (line, _, _) in &retained {
            // Bounds cover every grapheme; `MaxVisibleGraphemes` only hides
            // drawn runs, it does not shrink `TextBounds`.
            let mut unlimited = -1;
            let measured = build_runs(line, &mut unlimited, font);
            let width = runs_extent(&measured);
            let runs = if props.max_visible_graphemes < 0 {
                measured
            } else {
                build_runs(line, &mut visible_budget, font)
            };
            prepared.push((width, runs));
        }
        let fits = dropped_lines == 0
            && !truncated
            && (unbounded_height || text_height <= content_size.y + EPSILON)
            && prepared
                .iter()
                .all(|(width, _)| *width <= content_size.x + EPSILON);
        let text_width = prepared.iter().map(|(width, _)| *width).fold(0.0, f32::max);
        let text_bounds = Vector2::new(text_width, text_height);
        let mut rendered_lines = Vec::with_capacity(retained.len());
        let mut caret = None;
        let mut selection = Vec::new();
        let mut content_index = 0usize;
        for ((line, height, y), (width, mut runs)) in retained.into_iter().zip(prepared) {
            let x = match props.x_alignment {
                TextXAlignment::Left => 0.0,
                TextXAlignment::Center => (content_size.x - width) * 0.5,
                TextXAlignment::Right => content_size.x - width,
            };
            let origin = TextLineOrigin { x, y: block_y + y };
            for run in &mut runs {
                run.position = run.position + Vector2::new(x, block_y + y);
            }
            let line_bytes = line.iter().map(|cluster| cluster.text.len()).sum::<usize>();
            let line_start = content_index;
            let line_end = line_start + line_bytes;
            if let Some((cursor, selected)) = editing {
                if caret.is_none()
                    && cursor >= line_start
                    && cursor <= line_end
                    && (cursor < line_end || cursor == parsed.content_text.len())
                {
                    let column = cursor - line_start;
                    let caret_x = (origin.x + cluster_x(&line, column))
                        .min((content_size.x - CARET_WIDTH).max(0.0))
                        .max(0.0);
                    caret = Some(TextCaret {
                        position: Vector2::new(caret_x, origin.y),
                        width: CARET_WIDTH,
                        height,
                        color: props.color,
                        transparency: props.transparency,
                    });
                }
                if let Some((start, end)) = selected {
                    let from = start.max(line_start);
                    let to = end.min(line_end);
                    if from < to {
                        let x1 = origin.x + cluster_x(&line, from - line_start);
                        let x2 = origin.x + cluster_x(&line, to - line_start);
                        selection.push(TextSelection {
                            rect: Rect::new(
                                Vector2::new(x1, origin.y),
                                Vector2::new(x2, origin.y + height),
                            ),
                            color: SELECTION_COLOR,
                            transparency: SELECTION_TRANSPARENCY,
                        });
                    }
                }
            }
            content_index = line_end;
            if parsed.content_text.as_bytes().get(content_index) == Some(&b'\n') {
                content_index += 1;
            }
            rendered_lines.push(TextLine {
                clusters: line
                    .into_iter()
                    .map(|cluster| StyledCluster {
                        text: cluster.text,
                        style: cluster.style,
                        line_break: false,
                    })
                    .collect(),
                width,
                height,
                origin,
                runs,
            });
        }

        Self {
            content_text: parsed.content_text,
            effective_text_size: text_size,
            line_height: multiplier,
            text_bounds,
            text_fits: fits,
            lines: rendered_lines,
            truncated,
            dropped_lines,
            caret,
            selection,
        }
    }
}

#[derive(Debug, Clone)]
struct MeasuredCluster {
    text: String,
    style: TextStyle,
    line_break: bool,
    width: f32,
}

fn base_style(props: &TextProps) -> TextStyle {
    let mut style = TextStyle::base(&props.font, props.color, props.transparency);
    style.stroke = props.stroke.map(Into::into);
    style.direction = props.direction;
    style
}

fn base_with_size(base: &TextStyle, size: f32) -> TextStyle {
    let mut style = base.clone();
    style.size = Some(size);
    style
}

fn size_range(constraint: Option<TextSizeConstraint>) -> (f32, f32) {
    match constraint {
        Some(constraint) => {
            let min = constraint.min_text_size.max(1.0).floor();
            let max = constraint.max_text_size.max(1.0).floor();
            if min > max { (max, max) } else { (min, max) }
        }
        None => (1.0, 100.0),
    }
}

fn line_height(line: &[MeasuredCluster], text_size: f32, multiplier: f32) -> f32 {
    let largest = line
        .iter()
        .map(|cluster| cluster.style.size.unwrap_or(text_size))
        .fold(text_size, f32::max);
    largest * multiplier
}

fn line_width(line: &[MeasuredCluster]) -> f32 {
    line.iter().map(|cluster| cluster.width).sum()
}

/// The caret byte offset and optional selection range of a focused box.
///
/// `CursorPosition` and `SelectionStart` are 1-based with `-1` meaning
/// unfocused or unset, matching the reflected `TextBox` properties. The
/// returned caret offset is 0-based into `content_text`.
fn caret_range(props: &TextProps, text_len: usize) -> Option<(usize, Option<(usize, usize)>)> {
    let text_box = props.text_box.as_ref()?;
    if !text_box.focused {
        return None;
    }
    let cursor = if text_box.cursor_position <= 0 {
        text_len
    } else {
        ((text_box.cursor_position - 1) as usize).min(text_len)
    };
    let selected = (text_box.selection_start > 0).then(|| {
        let start = ((text_box.selection_start - 1) as usize).min(text_len);
        (start != cursor).then(|| (start.min(cursor), start.max(cursor)))
    });
    Some((cursor, selected.flatten()))
}

/// The advance from the start of one line to a UTF-8 byte column.
///
/// A column inside a multi-byte cluster interpolates by byte fraction; the
/// editing contract moves the caret by whole clusters, so callers normally
/// pass a cluster boundary.
fn cluster_x(line: &[MeasuredCluster], byte: usize) -> f32 {
    let mut x = 0.0;
    let mut seen = 0usize;
    for cluster in line {
        let end = seen + cluster.text.len();
        if byte >= end {
            x += cluster.width;
            seen = end;
            continue;
        }
        if !cluster.text.is_empty() {
            let fraction = (byte - seen) as f32 / cluster.text.len() as f32;
            x += cluster.width * fraction;
        }
        return x;
    }
    x
}

fn is_whitespace(cluster: &MeasuredCluster) -> bool {
    cluster.text.chars().all(char::is_whitespace)
}

fn wrap_segment(clusters: &[MeasuredCluster], width: f32) -> Vec<Vec<MeasuredCluster>> {
    if clusters.is_empty() {
        return vec![Vec::new()];
    }
    if width <= 0.0 {
        return clusters
            .iter()
            .map(|cluster| vec![cluster.clone()])
            .collect();
    }
    let mut lines: Vec<Vec<MeasuredCluster>> = Vec::new();
    let mut current: Vec<MeasuredCluster> = Vec::new();
    let mut current_width = 0.0;
    for cluster in clusters {
        if current.is_empty() {
            current.push(cluster.clone());
            current_width = cluster.width;
            continue;
        }
        if current_width + cluster.width <= width + EPSILON {
            current.push(cluster.clone());
            current_width += cluster.width;
            continue;
        }
        if is_whitespace(cluster) {
            lines.push(std::mem::take(&mut current));
            current_width = 0.0;
            continue;
        }
        if let Some(space) = current.iter().rposition(is_whitespace) {
            let tail = current.split_off(space + 1);
            while current.last().is_some_and(is_whitespace) {
                current.pop();
            }
            lines.push(std::mem::take(&mut current));
            current = tail;
            current_width = line_width(&current);
        } else {
            lines.push(std::mem::take(&mut current));
            current_width = 0.0;
        }
        if current_width + cluster.width > width + EPSILON && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
            current_width = 0.0;
        }
        current.push(cluster.clone());
        current_width += cluster.width;
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn truncate_line(
    line: &[MeasuredCluster],
    width: f32,
    ellipsis_width: f32,
    mode: TextTruncate,
    base: &TextStyle,
    font: &dyn FontMetrics,
) -> Vec<MeasuredCluster> {
    if ellipsis_width > width {
        return Vec::new();
    }
    let limit = width - ellipsis_width;
    let mut used = 0.0;
    let mut cut = 0;
    for cluster in line.iter() {
        if used + cluster.width > limit + EPSILON {
            break;
        }
        used += cluster.width;
        cut += 1;
    }
    if mode == TextTruncate::AtEnd
        && let Some(space) = line[..cut].iter().rposition(is_whitespace)
    {
        cut = space;
        while cut > 0 && is_whitespace(&line[cut - 1]) {
            cut -= 1;
        }
    }
    let mut result: Vec<MeasuredCluster> = line[..cut].to_vec();
    let ellipsis_style = result
        .first()
        .map(|cluster| cluster.style.clone())
        .unwrap_or_else(|| base.clone());
    let mut ellipsis = base.clone();
    ellipsis.size = ellipsis_style.size;
    let ellipsis_advance = font.advance("...", &ellipsis);
    result.push(MeasuredCluster {
        text: "...".to_string(),
        style: ellipsis,
        line_break: false,
        width: ellipsis_advance,
    });
    result
}

fn build_runs(
    line: &[MeasuredCluster],
    visible_budget: &mut i32,
    font: &dyn FontMetrics,
) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    let mut x = 0.0;
    for cluster in line {
        if *visible_budget == 0 {
            break;
        }
        let rendered = cluster.style.render_text(&cluster.text);
        if *visible_budget > 0 {
            *visible_budget -= 1;
        }
        if let Some(run) = runs.last_mut()
            && run.style == cluster.style
        {
            run.text.push_str(&rendered);
            run.width += cluster.width;
            x += cluster.width;
            continue;
        }
        runs.push(TextRun {
            text: rendered,
            style: cluster.style.clone(),
            position: Vector2::new(x, 0.0),
            width: cluster.width,
        });
        x += cluster.width;
    }
    shape_runs(&mut runs, font);
    runs
}

/// Replaces run widths with the shaped advances and repositions following
/// runs, so a ligature substitutes its component clusters.
fn shape_runs(runs: &mut [TextRun], font: &dyn FontMetrics) {
    let mut x = 0.0;
    for run in runs.iter_mut() {
        run.position.x = x;
        if let Some(shaped) = font.shaped_advance(&run.text, &run.style) {
            run.width = shaped;
        }
        x += run.width;
    }
}

/// The rightmost edge of the laid-out runs.
fn runs_extent(runs: &[TextRun]) -> f32 {
    runs.iter()
        .map(|run| run.position.x + run.width)
        .fold(0.0, f32::max)
}

#[cfg(test)]
mod tests {
    use super::{FontMetrics, TextLayout};
    use crate::node::{TextProps, TextSizeConstraint};
    use crate::rich_text::TextStyle as Style;
    use rbx_math::Vector2;

    /// Every grapheme advances by half the font size.
    #[derive(Debug, Default)]
    struct Monospace;

    impl FontMetrics for Monospace {
        fn advance(&self, cluster: &str, style: &Style) -> f32 {
            let size = style.size.unwrap_or(8.0);
            cluster.chars().count() as f32 * size * 0.5
        }
    }

    fn props(text: &str, size: f32) -> TextProps {
        TextProps {
            text: text.to_string(),
            text_size: size,
            line_height: 1.0,
            x_alignment: crate::enums::TextXAlignment::Left,
            y_alignment: crate::enums::TextYAlignment::Top,
            ..TextProps::default()
        }
    }

    /// Every character advances by ten pixels, but "Hello" shapes to one
    /// 25-pixel ligature.
    #[derive(Debug, Default)]
    struct LigatureMetrics;

    impl FontMetrics for LigatureMetrics {
        fn advance(&self, cluster: &str, _style: &Style) -> f32 {
            cluster.chars().count() as f32 * 10.0
        }

        fn shaped_advance(&self, text: &str, _style: &Style) -> Option<f32> {
            (text == "Hello").then_some(25.0)
        }
    }

    #[test]
    fn shaped_run_decides_bounds_alignment_and_fit() {
        let mut props = props("Hello", 20.0);
        props.x_alignment = crate::enums::TextXAlignment::Center;
        let layout = TextLayout::compute(
            &props,
            Vector2::new(200.0, 50.0),
            None,
            false,
            &LigatureMetrics,
        );
        assert_eq!(layout.text_bounds.x, 25.0);
        assert!(layout.text_fits);
        let line = &layout.lines[0];
        assert_eq!(line.width, 25.0);
        assert_eq!(line.runs.len(), 1);
        assert_eq!(line.runs[0].width, 25.0);
        assert!((line.runs[0].position.x - 87.5).abs() < 1e-4);
    }

    /// Per-character advance is half an em; a shaped "Hello" is one em.
    #[derive(Debug, Default)]
    struct ScaledLigatureMetrics;

    impl FontMetrics for ScaledLigatureMetrics {
        fn advance(&self, cluster: &str, style: &Style) -> f32 {
            cluster.chars().count() as f32 * style.size.unwrap_or(0.0) * 0.5
        }

        fn shaped_advance(&self, text: &str, style: &Style) -> Option<f32> {
            (text == "Hello").then(|| style.size.unwrap_or(0.0))
        }
    }

    #[test]
    fn text_scaled_uses_the_shaped_run_width() {
        let mut props = props("Hello", 12.0);
        props.text_scaled = true;
        let layout = TextLayout::compute(
            &props,
            Vector2::new(100.0, 300.0),
            None,
            false,
            &ScaledLigatureMetrics,
        );
        // Unshaped, the five half-em characters would only fit at 40 px;
        // shaped, the one-em ligature fits at the 100 px maximum.
        assert_eq!(layout.effective_text_size, 100.0);
        assert!(layout.text_fits);
    }

    #[test]
    fn a_shaped_run_that_fits_reports_text_fits() {
        let props = props("Hello", 20.0);
        // The five per-character advances total 50, but the shaped run is 25.
        let layout = TextLayout::compute(
            &props,
            Vector2::new(40.0, 50.0),
            None,
            false,
            &LigatureMetrics,
        );
        assert_eq!(layout.text_bounds.x, 25.0);
        assert!(layout.text_fits, "the shaped width fits the content box");
    }

    #[test]
    fn single_line_bounds_and_fit() {
        let layout = TextLayout::compute(
            &props("abc", 20.0),
            Vector2::new(200.0, 50.0),
            None,
            false,
            &Monospace,
        );
        assert_eq!(layout.text_bounds, Vector2::new(30.0, 20.0));
        assert!(layout.text_fits);
        assert_eq!(layout.lines.len(), 1);
    }

    #[test]
    fn explicit_newlines_and_vertical_alignment() {
        let mut label = props("a\nbc", 20.0);
        label.y_alignment = crate::enums::TextYAlignment::Center;
        let layout =
            TextLayout::compute(&label, Vector2::new(200.0, 50.0), None, false, &Monospace);
        assert_eq!(layout.text_bounds, Vector2::new(20.0, 40.0));
        assert_eq!(layout.lines[0].origin.y, 5.0);
        assert_eq!(layout.lines[1].origin.y, 25.0);
    }

    #[test]
    fn wrapping_drops_lines_that_do_not_fit() {
        let mut label = props("aa bb cc dd ee ff", 20.0);
        label.wrapped = true;
        let layout = TextLayout::compute(&label, Vector2::new(60.0, 50.0), None, false, &Monospace);
        assert_eq!(layout.lines.len(), 2);
        assert_eq!(layout.text_bounds.y, 40.0);
        assert!(!layout.text_fits);
        assert_eq!(layout.dropped_lines, 1);
    }

    #[test]
    fn truncation_keeps_width_and_reports_not_fitting() {
        let mut label = props("abcdefghijklmnopqrst", 20.0);
        label.truncate = crate::enums::TextTruncate::AtEnd;
        let layout =
            TextLayout::compute(&label, Vector2::new(100.0, 50.0), None, false, &Monospace);
        assert!(layout.truncated);
        assert!(layout.text_bounds.x <= 100.0);
        assert!(!layout.text_fits);
        assert!(
            layout.lines[0]
                .runs
                .last()
                .expect("run")
                .text
                .ends_with("...")
        );
    }

    #[test]
    fn max_visible_graphemes_does_not_change_bounds() {
        let mut label = props("abcdef", 20.0);
        label.max_visible_graphemes = 2;
        let layout =
            TextLayout::compute(&label, Vector2::new(200.0, 50.0), None, false, &Monospace);
        assert_eq!(layout.text_bounds, Vector2::new(60.0, 20.0));
        let drawn: String = layout.lines[0]
            .runs
            .iter()
            .map(|run| run.text.as_str())
            .collect();
        assert_eq!(drawn, "ab");
    }

    #[test]
    fn text_scaled_picks_the_largest_fitting_integer() {
        let mut label = props("aaaa", 8.0);
        label.text_scaled = true;
        let constraint = TextSizeConstraint {
            id: crate::node::NodeId(1),
            min_text_size: 20.0,
            max_text_size: 40.0,
        };
        let layout = TextLayout::compute(
            &label,
            Vector2::new(200.0, 50.0),
            Some(constraint),
            false,
            &Monospace,
        );
        assert!(layout.effective_text_size >= 20.0);
        assert!(layout.effective_text_size <= 40.0);
        assert!(layout.text_fits);
        assert!(layout.text_bounds.x <= 200.0);
        assert!(layout.text_bounds.y <= 50.0);
    }

    #[test]
    fn rich_text_bounds_use_styled_advances() {
        let mut label = props("<b>Hi</b> <font color=\"#FF0000\">there</font>", 20.0);
        label.rich_text = true;
        let layout =
            TextLayout::compute(&label, Vector2::new(300.0, 50.0), None, false, &Monospace);
        assert_eq!(layout.content_text, "Hi there");
        assert_eq!(layout.text_bounds.x, 80.0);
        assert_eq!(
            layout.lines[0].runs[0].style.font.weight,
            crate::enums::FontWeight::BOLD
        );
        assert_eq!(
            layout.lines[0].runs[2].style.color,
            Some(rbx_math::Color3::new(1.0, 0.0, 0.0))
        );
    }

    #[test]
    fn unbounded_height_retains_every_wrapped_line() {
        let mut label = props("aa bb cc dd ee ff", 20.0);
        label.wrapped = true;
        let layout = TextLayout::compute(&label, Vector2::new(60.0, 0.0), None, true, &Monospace);
        assert_eq!(layout.dropped_lines, 0);
        assert_eq!(layout.text_bounds.y, 60.0);
    }
}
