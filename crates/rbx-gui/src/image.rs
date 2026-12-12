//! Image source mapping: stretch, fit, crop, tile and nine-slice.

use rbx_math::{Rect, Vector2};

use crate::enums::ScaleType;
use crate::node::ImageProps;

/// One image draw: a destination rectangle, the source sub-rectangle it
/// samples, and an optional clip rectangle.
///
/// The destination may extend beyond the element (for `Crop` and partial
/// tiles); `clip` is the element rectangle that the renderer clips it to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImagePlacement {
    /// Destination rectangle in element-local pixels.
    pub dest: Rect,
    /// Source rectangle in image pixels.
    pub source: Rect,
    /// An optional clip rectangle in element-local pixels.
    pub clip: Option<Rect>,
}

impl ImagePlacement {
    /// The destination intersected with the clip.
    pub fn visible_dest(&self) -> Rect {
        match self.clip {
            Some(clip) => intersect(self.dest, clip),
            None => self.dest,
        }
    }

    /// The source region that is actually visible after clipping.
    pub fn visible_source(&self) -> Rect {
        let visible = self.visible_dest();
        if self.dest.width() <= 0.0
            || self.dest.height() <= 0.0
            || visible.width() <= 0.0
            || visible.height() <= 0.0
        {
            return Rect::new(self.source.min(), self.source.min());
        }
        let scale_x = self.source.width() / self.dest.width();
        let scale_y = self.source.height() / self.dest.height();
        Rect::new(
            self.source.min()
                + Vector2::new(
                    (visible.min().x - self.dest.min().x) * scale_x,
                    (visible.min().y - self.dest.min().y) * scale_y,
                ),
            self.source.min()
                + Vector2::new(
                    (visible.max().x - self.dest.min().x) * scale_x,
                    (visible.max().y - self.dest.min().y) * scale_y,
                ),
        )
    }
}

/// The image placements for one element.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImageLayout {
    /// Draw placements in paint order.
    pub placements: Vec<ImagePlacement>,
}

impl ImageLayout {
    /// Lays `props` out in an element of `element_size`.
    pub fn compute(props: &ImageProps, element_size: Vector2) -> Self {
        let source = props.source_rect();
        if source.width() <= 0.0 || source.height() <= 0.0 {
            return Self::default();
        }
        let element = Rect::new(Vector2::ZERO, element_size);
        let placements = match props.scale_type {
            ScaleType::Stretch => vec![ImagePlacement {
                dest: element,
                source,
                clip: None,
            }],
            ScaleType::Fit => {
                let scale = (element_size.x / source.width()).min(element_size.y / source.height());
                let size = source_size(source) * scale;
                let origin = (element_size - size) * 0.5;
                vec![ImagePlacement {
                    dest: Rect::new(origin, origin + size),
                    source,
                    clip: Some(element),
                }]
            }
            ScaleType::Crop => {
                let scale = (element_size.x / source.width()).max(element_size.y / source.height());
                let size = source_size(source) * scale;
                let origin = (element_size - size) * 0.5;
                vec![ImagePlacement {
                    dest: Rect::new(origin, origin + size),
                    source,
                    clip: Some(element),
                }]
            }
            ScaleType::Tile => tile(props, source, element, element_size),
            ScaleType::Slice => slice(props, source, element, slice_center(props, source)),
        };
        Self { placements }
    }
}

fn source_size(source: Rect) -> Vector2 {
    Vector2::new(source.width(), source.height())
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let min = Vector2::new(a.min().x.max(b.min().x), a.min().y.max(b.min().y));
    let max = Vector2::new(a.max().x.min(b.max().x), a.max().y.min(b.max().y));
    if max.x < min.x || max.y < min.y {
        Rect::new(min, min)
    } else {
        Rect::new(min, max)
    }
}

fn tile(
    props: &ImageProps,
    source: Rect,
    element: Rect,
    element_size: Vector2,
) -> Vec<ImagePlacement> {
    let tile_width = props.tile_size.x.scale * element_size.x + props.tile_size.x.offset as f32;
    let tile_height = props.tile_size.y.scale * element_size.y + props.tile_size.y.offset as f32;
    if tile_width <= 0.0 || tile_height <= 0.0 {
        return Vec::new();
    }
    let columns = (element_size.x / tile_width).ceil() as i32;
    let rows = (element_size.y / tile_height).ceil() as i32;
    let mut placements = Vec::with_capacity((columns.max(0) * rows.max(0)) as usize);
    for row in 0..rows.max(0) {
        for column in 0..columns.max(0) {
            let origin = Vector2::new(column as f32 * tile_width, row as f32 * tile_height);
            placements.push(ImagePlacement {
                dest: Rect::new(origin, origin + Vector2::new(tile_width, tile_height)),
                source,
                clip: Some(element),
            });
        }
    }
    placements
}

/// The nine-slice centre in texture pixels.
///
/// `SliceCenter` is relative to the selected source sub-rectangle, so an
/// `ImageRectOffset` shifts it into texture space. Without an
/// `ImageRectSize` the source is the whole texture and the value is already
/// in texture pixels.
fn slice_center(props: &ImageProps, source: Rect) -> Rect {
    if props.rect_size.x > 0.0 && props.rect_size.y > 0.0 {
        Rect::new(
            props.slice_center.min() + source.min(),
            props.slice_center.max() + source.min(),
        )
    } else {
        props.slice_center
    }
}

fn slice(
    props: &ImageProps,
    source: Rect,
    element: Rect,
    slice_center: Rect,
) -> Vec<ImagePlacement> {
    let centre_min = Vector2::new(
        slice_center.min().x.clamp(source.min().x, source.max().x),
        slice_center.min().y.clamp(source.min().y, source.max().y),
    );
    let centre_max = Vector2::new(
        slice_center.max().x.clamp(source.min().x, source.max().x),
        slice_center.max().y.clamp(source.min().y, source.max().y),
    );
    let scale = props.slice_scale.max(0.0);
    let left = (centre_min.x - source.min().x) * scale;
    let right = (source.max().x - centre_max.x) * scale;
    let top = (centre_min.y - source.min().y) * scale;
    let bottom = (source.max().y - centre_max.y) * scale;

    let (left_dest, right_dest, centre_x_dest) = horizontal_bands(left, right, element.width());
    let (top_dest, bottom_dest, centre_y_dest) = horizontal_bands(top, bottom, element.height());

    let source_columns = [
        Rect::new(source.min(), Vector2::new(centre_min.x, source.max().y)),
        Rect::new(
            Vector2::new(centre_min.x, source.min().y),
            Vector2::new(centre_max.x, source.max().y),
        ),
        Rect::new(Vector2::new(centre_max.x, source.min().y), source.max()),
    ];
    let source_rows = [
        Rect::new(source.min(), Vector2::new(source.max().x, centre_min.y)),
        Rect::new(
            Vector2::new(source.min().x, centre_min.y),
            Vector2::new(source.max().x, centre_max.y),
        ),
        Rect::new(Vector2::new(source.min().x, centre_max.y), source.max()),
    ];
    let dest_columns = [left_dest, centre_x_dest, right_dest];
    let dest_rows = [top_dest, centre_y_dest, bottom_dest];

    let mut placements = Vec::with_capacity(9);
    let mut y = element.min().y;
    for row in 0..3 {
        let mut x = element.min().x;
        for column in 0..3 {
            let width = dest_columns[column];
            let height = dest_rows[row];
            let source_piece = source_columns[column];
            let source_row = source_rows[row];
            let source_rect = Rect::new(
                Vector2::new(source_piece.min().x, source_row.min().y),
                Vector2::new(source_piece.max().x, source_row.max().y),
            );
            if width > 0.0
                && height > 0.0
                && source_rect.width() > 0.0
                && source_rect.height() > 0.0
            {
                placements.push(ImagePlacement {
                    dest: Rect::new(Vector2::new(x, y), Vector2::new(x + width, y + height)),
                    source: source_rect,
                    clip: None,
                });
            }
            x += width;
        }
        y += dest_rows[row];
    }
    placements
}

/// Resolves the two edge bands and the stretching centre along one axis.
fn horizontal_bands(start: f32, end: f32, length: f32) -> (f32, f32, f32) {
    let edges = start + end;
    if edges > length && edges > 0.0 {
        let ratio = length / edges;
        (start * ratio, end * ratio, 0.0)
    } else {
        (start, end, (length - edges).max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::ImageLayout;
    use crate::enums::ScaleType;
    use crate::node::ImageProps;
    use rbx_math::{Rect, UDim2, Vector2};

    fn props(scale_type: ScaleType) -> ImageProps {
        ImageProps {
            image_size: Vector2::new(100.0, 50.0),
            scale_type,
            ..ImageProps::default()
        }
    }

    #[test]
    fn stretch_fills_the_element() {
        let layout = ImageLayout::compute(&props(ScaleType::Stretch), Vector2::new(200.0, 200.0));
        assert_eq!(layout.placements.len(), 1);
        assert_eq!(
            layout.placements[0].dest,
            Rect::from_corners(0.0, 0.0, 200.0, 200.0)
        );
    }

    #[test]
    fn fit_centres_a_uniform_scale() {
        let layout = ImageLayout::compute(&props(ScaleType::Fit), Vector2::new(200.0, 200.0));
        assert_eq!(
            layout.placements[0].dest,
            Rect::from_corners(0.0, 50.0, 200.0, 150.0)
        );
    }

    #[test]
    fn crop_covers_and_clips_to_the_element() {
        let layout = ImageLayout::compute(&props(ScaleType::Crop), Vector2::new(200.0, 200.0));
        let placement = layout.placements[0];
        assert_eq!(
            placement.dest,
            Rect::from_corners(-100.0, 0.0, 300.0, 200.0)
        );
        assert_eq!(
            placement.visible_dest(),
            Rect::from_corners(0.0, 0.0, 200.0, 200.0)
        );
        assert_eq!(
            placement.visible_source(),
            Rect::from_corners(25.0, 0.0, 75.0, 50.0)
        );
    }

    #[test]
    fn tiling_emits_clipped_partial_tiles() {
        let mut image = props(ScaleType::Tile);
        image.tile_size = UDim2::from_offset(64.0, 48.0);
        let layout = ImageLayout::compute(&image, Vector2::new(200.0, 150.0));
        assert_eq!(layout.placements.len(), 16);
        assert_eq!(layout.placements[0].dest.min(), Vector2::ZERO);
        assert_eq!(layout.placements[3].dest.min(), Vector2::new(192.0, 0.0));
        assert_eq!(layout.placements[3].visible_dest().width(), 8.0);
        assert_eq!(layout.placements[12].visible_dest().height(), 6.0);
    }

    #[test]
    fn nine_slice_center_is_relative_to_the_image_rect() {
        let mut image = props(ScaleType::Slice);
        image.image_size = Vector2::new(512.0, 512.0);
        image.rect_offset = Vector2::new(83.0, 494.0);
        image.rect_size = Vector2::new(17.0, 17.0);
        image.slice_center = Rect::from_corners(8.0, 8.0, 9.0, 9.0);
        let layout = ImageLayout::compute(&image, Vector2::new(100.0, 100.0));
        assert_eq!(layout.placements.len(), 9);
        for placement in &layout.placements {
            assert!(placement.source.min().x >= 83.0);
            assert!(placement.source.min().y >= 494.0);
            assert!(placement.source.max().x <= 100.0);
            assert!(placement.source.max().y <= 511.0);
        }
        let center = layout.placements[4];
        assert_eq!(center.source, Rect::from_corners(91.0, 502.0, 92.0, 503.0));
        assert_eq!(center.dest.width(), 84.0);
        assert_eq!(center.dest.height(), 84.0);
    }

    #[test]
    fn nine_slice_band_sizes() {
        let mut image = props(ScaleType::Slice);
        image.image_size = Vector2::new(100.0, 100.0);
        image.slice_center = Rect::from_corners(20.0, 20.0, 80.0, 80.0);
        let layout = ImageLayout::compute(&image, Vector2::new(200.0, 100.0));
        assert_eq!(layout.placements.len(), 9);
        let size = |rect: Rect| Vector2::new(rect.width(), rect.height());
        assert_eq!(size(layout.placements[0].dest), Vector2::new(20.0, 20.0));
        assert_eq!(size(layout.placements[1].dest), Vector2::new(160.0, 20.0));
        assert_eq!(size(layout.placements[3].dest), Vector2::new(20.0, 60.0));
        assert_eq!(size(layout.placements[4].dest), Vector2::new(160.0, 60.0));
    }
}
