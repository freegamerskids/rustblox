//! `EditableImage` pixels and CPU drawing.
//!
//! The image is an RGBA8 grid with the documented top-left origin. Every
//! drawing method runs here on the CPU and the stored bytes read back through
//! `ReadPixelsBuffer` unchanged. The documented anti-aliasing switch is
//! accepted but the rasteriser draws hard edges; the projected drawing
//! methods run a CPU projector over an `EditableMesh`'s UV mapping rather than
//! a GPU pass.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mlua::{Lua, MultiValue, Value};
use rbx_math::{Vector2, Vector3};

use super::{
    color3_argument, enum_or, integer_argument, invalid_argument, number_argument, number_or,
    optional, required, table_argument, vector2_argument,
};
use crate::host::HostState;

/// The documented maximum width and height of one image.
const MAX_DIMENSION: usize = 1024;

/// The largest region a pixel-buffer call may address in one dimension.
const MAX_REGION: usize = MAX_DIMENSION;

/// `Enum.ImageCombineType` items used here.
const COMBINE_OVERWRITE: u32 = 2;
const COMBINE_ALPHA_BLEND: u32 = 5;

/// `Enum.ImageAlphaType.Default`.
const ALPHA_DEFAULT: u32 = 1;

/// `Enum.ResamplerMode.Default`.
const RESAMPLER_DEFAULT: u32 = 0;

/// The CPU representation behind one `EditableImage`.
#[derive(Clone, Debug)]
pub(crate) struct ImageState {
    pub(super) destroyed: bool,
    pub(super) width: usize,
    pub(super) height: usize,
    /// Row-major RGBA bytes; `height * width * 4` long.
    pub(super) pixels: Vec<u8>,
}

impl ImageState {
    /// A blank (transparent black) image.
    pub(super) fn new(width: usize, height: usize) -> Self {
        Self {
            destroyed: false,
            width,
            height,
            pixels: vec![0; width.saturating_mul(height).saturating_mul(4)],
        }
    }

    /// The documented maximum dimension.
    pub(crate) const MAX_DIMENSION: usize = MAX_DIMENSION;

    fn ensure_alive(&self, member: &str) -> mlua::Result<()> {
        if self.destroyed {
            return Err(mlua::Error::RuntimeError(format!(
                "EditableImage:{member} cannot be used because the EditableImage has been destroyed"
            )));
        }
        Ok(())
    }

    fn index(&self, x: usize, y: usize) -> usize {
        (y * self.width + x) * 4
    }

    /// The RGBA floats of one pixel.
    fn pixel(&self, x: usize, y: usize) -> [f32; 4] {
        let index = self.index(x, y);
        [
            f32::from(self.pixels[index]) / 255.0,
            f32::from(self.pixels[index + 1]) / 255.0,
            f32::from(self.pixels[index + 2]) / 255.0,
            f32::from(self.pixels[index + 3]) / 255.0,
        ]
    }

    /// Writes one pixel from RGBA floats, clamped and rounded.
    fn put(&mut self, x: usize, y: usize, color: [f32; 4]) {
        let index = self.index(x, y);
        for (offset, channel) in color.iter().enumerate() {
            self.pixels[index + offset] = (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    /// Composites `source` (non-premultiplied RGBA) onto one pixel.
    fn combine(&mut self, x: usize, y: usize, source: [f32; 4], combine: u32, alpha_type: u32) {
        if x >= self.width || y >= self.height {
            return;
        }
        let destination = self.pixel(x, y);
        let sa = source[3].clamp(0.0, 1.0);
        let da = destination[3];
        let blend = |d: f32, s: f32| -> f32 {
            match combine {
                COMBINE_OVERWRITE => s,
                3 => d + s,
                4 => d * s,
                7 => d - s,
                8 => d.min(s),
                9 => d.max(s),
                10 => 1.0 - (1.0 - d) * (1.0 - s),
                11 => {
                    if d < 0.5 {
                        2.0 * d * s
                    } else {
                        1.0 - 2.0 * (1.0 - d) * (1.0 - s)
                    }
                }
                12 => {
                    if s < 0.5 {
                        d - (1.0 - 2.0 * s) * d * (1.0 - d)
                    } else {
                        d + (2.0 * s - 1.0) * ((4.0 * d * (1.0 - d)).sqrt() - d)
                    }
                }
                13 => {
                    if s < 0.5 {
                        2.0 * d * s
                    } else {
                        1.0 - 2.0 * (1.0 - d) * (1.0 - s)
                    }
                }
                14 => (d - s).abs(),
                // 1 (BlendSourceOver) and 5 (AlphaBlend) and 6
                // (NormalMapBlend) composite the source over the destination.
                _ => s * sa + d * (1.0 - sa),
            }
        };
        let mut result = [
            blend(destination[0], source[0]),
            blend(destination[1], source[1]),
            blend(destination[2], source[2]),
            if combine == COMBINE_OVERWRITE {
                sa
            } else {
                sa + da * (1.0 - sa)
            },
        ];
        match alpha_type {
            // LockCanvasAlpha keeps the destination alpha.
            2 => result[3] = da,
            // LockCanvasColor keeps the destination color.
            3 => {
                result[0] = destination[0];
                result[1] = destination[1];
                result[2] = destination[2];
            }
            _ => {}
        }
        self.put(x, y, result);
    }

    /// Fills an axis-aligned rectangle, clipped to the canvas.
    #[allow(clippy::too_many_arguments)]
    fn fill_rect(
        &mut self,
        left: i64,
        top: i64,
        width: i64,
        height: i64,
        color: [f32; 4],
        combine: u32,
        alpha_type: u32,
    ) {
        if width <= 0 || height <= 0 {
            return;
        }
        let start_x = left.max(0);
        let start_y = top.max(0);
        let end_x = left.saturating_add(width).min(self.width as i64);
        let end_y = top.saturating_add(height).min(self.height as i64);
        for y in start_y..end_y {
            for x in start_x..end_x {
                self.combine(x as usize, y as usize, color, combine, alpha_type);
            }
        }
    }

    /// Draws a one-pixel line (Bresenham), clipped to the canvas.
    fn draw_line(
        &mut self,
        from: Vector2,
        to: Vector2,
        color: [f32; 4],
        combine: u32,
        alpha_type: u32,
    ) {
        let mut x0 = from.x.round() as i64;
        let mut y0 = from.y.round() as i64;
        let x1 = to.x.round() as i64;
        let y1 = to.y.round() as i64;
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let step_x = if x0 < x1 { 1 } else { -1 };
        let step_y = if y0 < y1 { 1 } else { -1 };
        let mut error = dx + dy;
        loop {
            if x0 >= 0 && y0 >= 0 && (x0 as usize) < self.width && (y0 as usize) < self.height {
                self.combine(x0 as usize, y0 as usize, color, combine, alpha_type);
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let doubled = 2 * error;
            if doubled >= dy {
                error += dy;
                x0 += step_x;
            }
            if doubled <= dx {
                error += dx;
                y0 += step_y;
            }
        }
    }

    /// Draws a filled circle around `center` (positions may be off-canvas).
    fn draw_circle(
        &mut self,
        center: Vector2,
        radius: f32,
        color: [f32; 4],
        combine: u32,
        alpha_type: u32,
    ) {
        if radius < 0.0 || !radius.is_finite() {
            return;
        }
        let left = (center.x - radius).floor() as i64;
        let right = (center.x + radius).ceil() as i64;
        let top = (center.y - radius).floor() as i64;
        let bottom = (center.y + radius).ceil() as i64;
        let radius_squared = radius * radius;
        for y in top..=bottom {
            for x in left..=right {
                if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
                    continue;
                }
                let offset_x = (x as f32 + 0.5) - center.x;
                let offset_y = (y as f32 + 0.5) - center.y;
                if offset_x * offset_x + offset_y * offset_y <= radius_squared {
                    self.combine(x as usize, y as usize, color, combine, alpha_type);
                }
            }
        }
    }

    /// Draws `source` at `position`, clipped to the canvas.
    fn draw_image(
        &mut self,
        position: Vector2,
        source: &ImageState,
        combine: u32,
        alpha_type: u32,
    ) {
        let left = position.x.floor() as i64;
        let top = position.y.floor() as i64;
        for y in 0..source.height {
            let target_y = top + y as i64;
            if target_y < 0 || target_y as usize >= self.height {
                continue;
            }
            for x in 0..source.width {
                let target_x = left + x as i64;
                if target_x < 0 || target_x as usize >= self.width {
                    continue;
                }
                let pixel = source.pixel(x, y);
                self.combine(
                    target_x as usize,
                    target_y as usize,
                    pixel,
                    combine,
                    alpha_type,
                );
            }
        }
    }

    /// Samples a source pixel with the requested resampling mode.
    fn sample(source: &ImageState, x: f32, y: f32, pixelated: bool) -> Option<[f32; 4]> {
        if x < 0.0 || y < 0.0 || x > source.width as f32 || y > source.height as f32 {
            return None;
        }
        if pixelated {
            let sx = (x.floor() as usize).min(source.width.saturating_sub(1));
            let sy = (y.floor() as usize).min(source.height.saturating_sub(1));
            return Some(source.pixel(sx, sy));
        }
        // Bilinear: the sample lands at the pixel centre grid.
        let grid_x = (x - 0.5).clamp(0.0, (source.width - 1) as f32);
        let grid_y = (y - 0.5).clamp(0.0, (source.height - 1) as f32);
        let x0 = grid_x.floor() as usize;
        let y0 = grid_y.floor() as usize;
        let x1 = (x0 + 1).min(source.width - 1);
        let y1 = (y0 + 1).min(source.height - 1);
        let fx = grid_x - x0 as f32;
        let fy = grid_y - y0 as f32;
        let p00 = source.pixel(x0, y0);
        let p10 = source.pixel(x1, y0);
        let p01 = source.pixel(x0, y1);
        let p11 = source.pixel(x1, y1);
        let mut result = [0.0; 4];
        for channel in 0..4 {
            let top = p00[channel] * (1.0 - fx) + p10[channel] * fx;
            let bottom = p01[channel] * (1.0 - fx) + p11[channel] * fx;
            result[channel] = top * (1.0 - fy) + bottom * fy;
        }
        Some(result)
    }

    /// Draws `source` with a scale, a rotation (degrees) and a pivot point.
    #[allow(clippy::too_many_arguments)]
    fn draw_image_transformed(
        &mut self,
        position: Vector2,
        scale: Vector2,
        rotation: f32,
        source: &ImageState,
        combine: u32,
        pixelated: bool,
        pivot: Vector2,
        alpha_type: u32,
    ) {
        if scale.x == 0.0 || scale.y == 0.0 || !scale.x.is_finite() || !scale.y.is_finite() {
            return;
        }
        let radians = rotation.to_radians();
        let (sin, cos) = radians.sin_cos();
        let width = source.width as f32;
        let height = source.height as f32;
        // The destination bounding box of the transformed corners.
        let corners = [
            Vector2::new(0.0, 0.0),
            Vector2::new(width, 0.0),
            Vector2::new(0.0, height),
            Vector2::new(width, height),
        ];
        let mut minimum = Vector2::new(f32::INFINITY, f32::INFINITY);
        let mut maximum = Vector2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
        for corner in corners {
            let local = Vector2::new(
                (corner.x - pivot.x) * scale.x,
                (corner.y - pivot.y) * scale.y,
            );
            let rotated =
                Vector2::new(local.x * cos - local.y * sin, local.x * sin + local.y * cos);
            let destination = Vector2::new(position.x + rotated.x, position.y + rotated.y);
            minimum = Vector2::new(minimum.x.min(destination.x), minimum.y.min(destination.y));
            maximum = Vector2::new(maximum.x.max(destination.x), maximum.y.max(destination.y));
        }
        let left = minimum.x.floor() as i64;
        let top = minimum.y.floor() as i64;
        let right = maximum.x.ceil() as i64;
        let bottom = maximum.y.ceil() as i64;
        for y in top..=bottom {
            if y < 0 || y as usize >= self.height {
                continue;
            }
            for x in left..=right {
                if x < 0 || x as usize >= self.width {
                    continue;
                }
                // Inverse-transform the pixel centre into source space.
                let relative =
                    Vector2::new((x as f32 + 0.5) - position.x, (y as f32 + 0.5) - position.y);
                let local = Vector2::new(
                    relative.x * cos + relative.y * sin,
                    -relative.x * sin + relative.y * cos,
                );
                let source_x = local.x / scale.x + pivot.x;
                let source_y = local.y / scale.y + pivot.y;
                if let Some(pixel) = Self::sample(source, source_x, source_y, pixelated) {
                    self.combine(x as usize, y as usize, pixel, combine, alpha_type);
                }
            }
        }
    }
}

/// The projector built from the documented `ProjectionParams` table.
struct Projection {
    position: Vector3,
    forward: Vector3,
    right: Vector3,
    up: Vector3,
    size: Vector3,
}

impl Projection {
    /// Projects a point to `(x, y, depth)` in projector space.
    fn project(&self, point: Vector3) -> Option<(f32, f32, f32)> {
        let relative = point - self.position;
        let x = relative.dot(self.right) + self.size.x * 0.5;
        let y = -relative.dot(self.up) + self.size.y * 0.5;
        let depth = relative.dot(self.forward);
        if !(0.0..=self.size.x).contains(&x)
            || !(0.0..=self.size.y).contains(&y)
            || !(0.0..=self.size.z).contains(&depth)
        {
            return None;
        }
        Some((x, y, depth))
    }
}

/// A read-only view of a source image that may be the destination itself.
enum ImageSource<'a> {
    /// The source is another image; borrow it directly.
    Borrowed(std::cell::Ref<'a, ImageState>),
    /// The source is this image; drawing reads a snapshot of the pixels.
    Owned(ImageState),
}

impl std::ops::Deref for ImageSource<'_> {
    type Target = ImageState;

    fn deref(&self) -> &ImageState {
        match self {
            Self::Borrowed(value) => value,
            Self::Owned(value) => value,
        }
    }
}

/// Views `source` for drawing into `held`, snapshotting a self-draw.
fn source_view<'a>(
    held: &Rc<RefCell<ImageState>>,
    destination: &std::cell::RefMut<'_, ImageState>,
    source: &'a Rc<RefCell<ImageState>>,
) -> ImageSource<'a> {
    if Rc::ptr_eq(held, source) {
        ImageSource::Owned((**destination).clone())
    } else {
        ImageSource::Borrowed(source.borrow())
    }
}

/// Reads the documented projection table.
fn projection_argument(args: &[Value], index: usize, member: &str) -> mlua::Result<Projection> {
    let table = table_argument(args, index, member)?;
    let mut direction = None;
    let mut position = None;
    let mut size = None;
    let mut up = None;
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(key) = key else {
            continue;
        };
        let key = key.to_str()?.to_string();
        match key.as_str() {
            "Direction" | "Position" | "Size" | "Up" => {
                let vector = crate::datatypes::userdata::<Vector3>(&value, "Vector3")
                    .map_err(|_| invalid_argument(member, index, "Vector3"))?;
                match key.as_str() {
                    "Direction" => direction = Some(vector),
                    "Position" => position = Some(vector),
                    "Size" => size = Some(vector),
                    _ => up = Some(vector),
                }
            }
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "EditableImage:{member}: Unknown projection parameter: {other}"
                )));
            }
        }
    }
    let (Some(direction), Some(position), Some(size), Some(up)) = (direction, position, size, up)
    else {
        return Err(mlua::Error::RuntimeError(format!(
            "EditableImage:{member} requires Direction, Position, Size and Up"
        )));
    };
    let forward = direction.unit();
    let up_hint = up.unit();
    if !forward.x.is_finite()
        || !forward.y.is_finite()
        || !forward.z.is_finite()
        || forward.magnitude() == 0.0
        || !up_hint.x.is_finite()
        || !up_hint.y.is_finite()
        || !up_hint.z.is_finite()
        || up_hint.magnitude() == 0.0
    {
        return Err(mlua::Error::RuntimeError(format!(
            "EditableImage:{member} requires a non-zero Direction and Up"
        )));
    }
    let right = forward.cross(up_hint);
    if right.magnitude() == 0.0 {
        return Err(mlua::Error::RuntimeError(format!(
            "EditableImage:{member} requires Direction and Up to be non-parallel"
        )));
    }
    let right = right.unit();
    let up = right.cross(forward);
    Ok(Projection {
        position,
        forward,
        right,
        up,
        size,
    })
}

/// The normal fade factor of a projected surface.
fn fade_factor(normal: Vector3, forward: Vector3, fade_angle: f32) -> f32 {
    let cosine = (-forward).dot(normal).clamp(-1.0, 1.0);
    let angle = cosine.acos().to_degrees();
    if angle >= 90.0 {
        return 0.0;
    }
    if fade_angle >= 90.0 || angle <= fade_angle {
        return 1.0;
    }
    if fade_angle <= 0.0 {
        return ((90.0 - angle) / 90.0).clamp(0.0, 1.0);
    }
    ((90.0 - angle) / (90.0 - fade_angle)).clamp(0.0, 1.0)
}

/// Rasterises the UV triangle of one mesh triangle for a projector pass.
///
/// `visit` receives the destination texel and the surface point, surface
/// normal and interpolated UV of the sample.
fn rasterize_uv_triangle(
    corner_uvs: [(Vector2, Vector3); 3],
    limit: (usize, usize),
    mut visit: impl FnMut(usize, usize, Vector3, Vector3, Vector2),
) {
    let [a, b, c] = corner_uvs;
    let ua = Vector2::new(a.0.x * limit.0 as f32, a.0.y * limit.1 as f32);
    let ub = Vector2::new(b.0.x * limit.0 as f32, b.0.y * limit.1 as f32);
    let uc = Vector2::new(c.0.x * limit.0 as f32, c.0.y * limit.1 as f32);
    let minimum_x = ua.x.min(ub.x).min(uc.x).floor().max(0.0) as usize;
    let minimum_y = ua.y.min(ub.y).min(uc.y).floor().max(0.0) as usize;
    let maximum_x = (ua.x.max(ub.x).max(uc.x).ceil() as usize).min(limit.0.saturating_sub(1));
    let maximum_y = (ua.y.max(ub.y).max(uc.y).ceil() as usize).min(limit.1.saturating_sub(1));
    let edge =
        |a: Vector2, b: Vector2, x: f32, y: f32| (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x);
    let area = edge(ua, ub, uc.x, uc.y);
    if area.abs() < 1e-9 {
        return;
    }
    for y in minimum_y..=maximum_y {
        for x in minimum_x..=maximum_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let wa = edge(ub, uc, px, py) / area;
            let wb = edge(uc, ua, px, py) / area;
            let wc = edge(ua, ub, px, py) / area;
            if wa < -1e-4 || wb < -1e-4 || wc < -1e-4 {
                continue;
            }
            let point = a.1 * wa + b.1 * wb + c.1 * wc;
            let uv = Vector2::new(
                a.0.x * wa + b.0.x * wb + c.0.x * wc,
                a.0.y * wa + b.0.y * wb + c.0.y * wc,
            );
            let normal = (b.1 - a.1).cross(c.1 - a.1).unit();
            visit(x, y, point, normal, uv);
        }
    }
}

/// The UV/position corners of one mesh triangle, if all attributes exist.
fn triangle_corners(
    mesh: &super::MeshState,
    triangle: &[super::mesh::Corner; 3],
) -> Option<[(Vector2, Vector3); 3]> {
    let mut result = [(Vector2::ZERO, Vector3::ZERO); 3];
    for (index, corner) in triangle.iter().enumerate() {
        let position = mesh.vertices.get(&corner.vertex).copied()?;
        let uv = mesh.uvs.get(&corner.uv).copied()?;
        result[index] = (uv, position);
    }
    Some(result)
}

/// Dispatches one `EditableImage` member on a live state.
pub(super) fn call(
    lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    state: &Rc<RefCell<ImageState>>,
    member: &str,
    args: &[Value],
) -> mlua::Result<MultiValue> {
    let mut image = state.borrow_mut();
    if member != "Destroy" {
        image.ensure_alive(member)?;
    }
    match member {
        "Destroy" => {
            image.destroyed = true;
            image.pixels.clear();
            Ok(MultiValue::new())
        }
        "DrawRectangle" => {
            let position = vector2_argument(args, 0, member)?;
            let size = vector2_argument(args, 1, member)?;
            let color = color3_argument(args, 2, member)?;
            let transparency = number_or(args, 3, member, 0.0)?.clamp(0.0, 1.0);
            let combine = enum_or(args, 4, "ImageCombineType", member, COMBINE_OVERWRITE)?;
            let alpha_type = enum_or(args, 5, "ImageAlphaType", member, ALPHA_DEFAULT)?;
            let left = position.x.floor() as i64;
            let top = position.y.floor() as i64;
            if left < 0 || top < 0 || left as usize >= image.width || top as usize >= image.height {
                return Err(mlua::Error::RuntimeError(
                    "EditableImage:DrawRectangle position must be inside the image bounds"
                        .to_owned(),
                ));
            }
            let width = size.x.max(0.0).round() as i64;
            let height = size.y.max(0.0).round() as i64;
            image.fill_rect(
                left,
                top,
                width,
                height,
                [color.r, color.g, color.b, 1.0 - transparency],
                combine,
                alpha_type,
            );
            Ok(MultiValue::new())
        }
        "DrawLine" => {
            let from = vector2_argument(args, 0, member)?;
            let to = vector2_argument(args, 1, member)?;
            let color = color3_argument(args, 2, member)?;
            let transparency = number_or(args, 3, member, 0.0)?.clamp(0.0, 1.0);
            let combine = enum_or(args, 4, "ImageCombineType", member, COMBINE_OVERWRITE)?;
            let _anti_aliasing = enum_or(args, 5, "AntiAliasing", member, 1)?;
            let alpha_type = enum_or(args, 6, "ImageAlphaType", member, ALPHA_DEFAULT)?;
            image.draw_line(
                from,
                to,
                [color.r, color.g, color.b, 1.0 - transparency],
                combine,
                alpha_type,
            );
            Ok(MultiValue::new())
        }
        "DrawCircle" => {
            let center = vector2_argument(args, 0, member)?;
            let radius = integer_argument(args, 1, member)? as f32;
            let color = color3_argument(args, 2, member)?;
            let transparency = number_or(args, 3, member, 0.0)?.clamp(0.0, 1.0);
            let combine = enum_or(args, 4, "ImageCombineType", member, COMBINE_OVERWRITE)?;
            let _anti_aliasing = enum_or(args, 5, "AntiAliasing", member, 1)?;
            let alpha_type = enum_or(args, 6, "ImageAlphaType", member, ALPHA_DEFAULT)?;
            image.draw_circle(
                center,
                radius,
                [color.r, color.g, color.b, 1.0 - transparency],
                combine,
                alpha_type,
            );
            Ok(MultiValue::new())
        }
        "DrawImage" => {
            let position = vector2_argument(args, 0, member)?;
            let source_value = required(args, 1, member)?;
            let source = super::image_state(source_value)
                .ok_or_else(|| invalid_argument(member, 1, "EditableImage"))?;
            let combine = enum_or(args, 2, "ImageCombineType", member, COMBINE_ALPHA_BLEND)?;
            let alpha_type = enum_or(args, 3, "ImageAlphaType", member, ALPHA_DEFAULT)?;
            let source = source_view(state, &image, &source);
            source.ensure_alive(member)?;
            image.draw_image(position, &source, combine, alpha_type);
            Ok(MultiValue::new())
        }
        "DrawImageTransformed" => {
            let position = vector2_argument(args, 0, member)?;
            let scale = vector2_argument(args, 1, member)?;
            let rotation = number_argument(args, 2, member)?;
            let source_value = required(args, 3, member)?;
            let source = super::image_state(source_value)
                .ok_or_else(|| invalid_argument(member, 3, "EditableImage"))?;
            let source = source_view(state, &image, &source);
            source.ensure_alive(member)?;
            let mut combine = COMBINE_ALPHA_BLEND;
            let mut pixelated = false;
            let mut pivot = Vector2::new(source.width as f32 * 0.5, source.height as f32 * 0.5);
            let mut alpha_type = ALPHA_DEFAULT;
            if let Some(Value::Table(options)) = optional(args, 4) {
                for pair in options.clone().pairs::<Value, Value>() {
                    let (key, value) = pair?;
                    let Value::String(key) = key else {
                        continue;
                    };
                    let key = key.to_str()?.to_string();
                    match key.as_str() {
                        "CombineType" => {
                            combine = enum_item_value(&value, "ImageCombineType")
                                .ok_or_else(|| invalid_argument(member, 4, "ImageCombineType"))?;
                        }
                        "SamplingMode" => {
                            let mode = enum_item_value(&value, "ResamplerMode")
                                .ok_or_else(|| invalid_argument(member, 4, "ResamplerMode"))?;
                            pixelated = mode != RESAMPLER_DEFAULT;
                        }
                        "PivotPoint" => {
                            pivot = crate::datatypes::userdata::<Vector2>(&value, "Vector2")
                                .map_err(|_| invalid_argument(member, 4, "Vector2"))?;
                        }
                        "AlphaBlendType" => {
                            alpha_type = enum_item_value(&value, "ImageAlphaType")
                                .ok_or_else(|| invalid_argument(member, 4, "ImageAlphaType"))?;
                        }
                        other => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "EditableImage:DrawImageTransformed: Unknown option parameter: {other}"
                            )));
                        }
                    }
                }
            }
            image.draw_image_transformed(
                position, scale, rotation, &source, combine, pixelated, pivot, alpha_type,
            );
            Ok(MultiValue::new())
        }
        "DrawImageProjected" => {
            let source_value = required(args, 0, member)?;
            let mesh = super::mesh_state(source_value)
                .ok_or_else(|| invalid_argument(member, 0, "EditableMesh"))?;
            let projection = projection_argument(args, 1, member)?;
            let brush = table_argument(args, 2, member)?;
            let mut decal = None;
            let mut combine = COMBINE_ALPHA_BLEND;
            let mut alpha_type = ALPHA_DEFAULT;
            let mut fade_angle = 0.0f32;
            let mut intensity = 1.0f32;
            for pair in brush.clone().pairs::<Value, Value>() {
                let (key, value) = pair?;
                let Value::String(key) = key else {
                    continue;
                };
                match key.to_str()?.as_ref() {
                    "Decal" => {
                        decal = super::image_state(&value);
                        if decal.is_none() {
                            return Err(invalid_argument(member, 2, "EditableImage"));
                        }
                    }
                    "ColorBlendType" => {
                        combine = enum_item_value(&value, "ImageCombineType")
                            .ok_or_else(|| invalid_argument(member, 2, "ImageCombineType"))?;
                    }
                    "AlphaBlendType" => {
                        alpha_type = enum_item_value(&value, "ImageAlphaType")
                            .ok_or_else(|| invalid_argument(member, 2, "ImageAlphaType"))?;
                    }
                    "FadeAngle" => {
                        fade_angle = crate::datatypes::number(&value)
                            .map_err(|_| invalid_argument(member, 2, "number"))?;
                    }
                    "BlendIntensity" => {
                        intensity = crate::datatypes::number(&value)
                            .map_err(|_| invalid_argument(member, 2, "number"))?
                            .clamp(0.0, 1.0);
                    }
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "EditableImage:DrawImageProjected: Unknown brush parameter: {other}"
                        )));
                    }
                }
            }
            let Some(decal) = decal else {
                return Err(mlua::Error::RuntimeError(
                    "EditableImage:DrawImageProjected requires brushConfig.Decal".to_owned(),
                ));
            };
            let decal = source_view(state, &image, &decal);
            decal.ensure_alive(member)?;
            let mesh = mesh.borrow();
            mesh.ensure_alive(member)?;
            let faces: Vec<_> = mesh.faces.values().cloned().collect();
            for corners in faces {
                for triangle in super::MeshState::sub_triangles(&corners) {
                    let Some(corner_uvs) = triangle_corners(&mesh, &triangle) else {
                        continue;
                    };
                    let limit = (image.width, image.height);
                    let mut samples = Vec::new();
                    rasterize_uv_triangle(corner_uvs, limit, |x, y, point, normal, _uv| {
                        if let Some((px, py, _)) = projection.project(point) {
                            let fade =
                                fade_factor(normal, projection.forward, fade_angle) * intensity;
                            if fade <= 0.0 {
                                return;
                            }
                            let decal_x = (px / projection.size.x) * decal.width as f32;
                            let decal_y = (py / projection.size.y) * decal.height as f32;
                            if let Some(pixel) = ImageState::sample(&decal, decal_x, decal_y, false)
                            {
                                let mut pixel = pixel;
                                pixel[3] *= fade;
                                samples.push((x, y, pixel));
                            }
                        }
                    });
                    for (x, y, pixel) in samples {
                        image.combine(x, y, pixel, combine, alpha_type);
                    }
                }
            }
            Ok(MultiValue::new())
        }
        "SampleImageProjected" => {
            let source_value = required(args, 0, member)?;
            let mesh = super::mesh_state(source_value)
                .ok_or_else(|| invalid_argument(member, 0, "EditableMesh"))?;
            let texture_value = required(args, 1, member)?;
            let texture = super::image_state(texture_value)
                .ok_or_else(|| invalid_argument(member, 1, "EditableImage"))?;
            let projection = projection_argument(args, 2, member)?;
            let brush = table_argument(args, 3, member)?;
            let mut combine = COMBINE_ALPHA_BLEND;
            let mut alpha_type = ALPHA_DEFAULT;
            let mut fade_angle = 180.0f32;
            for pair in brush.clone().pairs::<Value, Value>() {
                let (key, value) = pair?;
                let Value::String(key) = key else {
                    continue;
                };
                match key.to_str()?.as_ref() {
                    "ColorBlendType" => {
                        combine = enum_item_value(&value, "ImageCombineType")
                            .ok_or_else(|| invalid_argument(member, 3, "ImageCombineType"))?;
                    }
                    "AlphaBlendType" => {
                        alpha_type = enum_item_value(&value, "ImageAlphaType")
                            .ok_or_else(|| invalid_argument(member, 3, "ImageAlphaType"))?;
                    }
                    "FadeAngle" => {
                        fade_angle = crate::datatypes::number(&value)
                            .map_err(|_| invalid_argument(member, 3, "number"))?;
                    }
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "EditableImage:SampleImageProjected: Unknown brush parameter: {other}"
                        )));
                    }
                }
            }
            let texture = source_view(state, &image, &texture);
            texture.ensure_alive(member)?;
            let mesh = mesh.borrow();
            mesh.ensure_alive(member)?;
            // Nearest surface per destination pixel, then one composite.
            let mut hits: BTreeMap<(usize, usize), (f32, [f32; 4])> = BTreeMap::new();
            let faces: Vec<_> = mesh.faces.values().cloned().collect();
            for corners in faces {
                for triangle in super::MeshState::sub_triangles(&corners) {
                    let Some(corner_uvs) = triangle_corners(&mesh, &triangle) else {
                        continue;
                    };
                    let limit = (texture.width, texture.height);
                    rasterize_uv_triangle(corner_uvs, limit, |x, y, point, normal, _uv| {
                        let Some((px, py, depth)) = projection.project(point) else {
                            return;
                        };
                        if fade_factor(normal, projection.forward, fade_angle) <= 0.0 {
                            return;
                        }
                        let destination_x =
                            ((px / projection.size.x) * image.width as f32).floor() as i64;
                        let destination_y =
                            ((py / projection.size.y) * image.height as f32).floor() as i64;
                        if destination_x < 0
                            || destination_y < 0
                            || destination_x as usize >= image.width
                            || destination_y as usize >= image.height
                        {
                            return;
                        }
                        let pixel = texture.pixel(x, y);
                        let entry = (destination_y as usize, destination_x as usize);
                        match hits.get(&entry) {
                            Some((current, _)) if *current <= depth => {}
                            _ => {
                                hits.insert(entry, (depth, pixel));
                            }
                        }
                    });
                }
            }
            for ((y, x), (_, pixel)) in hits {
                image.combine(x, y, pixel, combine, alpha_type);
            }
            Ok(MultiValue::new())
        }
        "ReadPixelsBuffer" => {
            let position = vector2_argument(args, 0, member)?;
            let size = vector2_argument(args, 1, member)?;
            let (left, top, width, height) = pixel_region(position, size, member)?;
            let mut bytes = vec![0u8; width * height * 4];
            for y in 0..height {
                for x in 0..width {
                    let source_x = left + x as i64;
                    let source_y = top + y as i64;
                    if source_x < 0
                        || source_y < 0
                        || source_x as usize >= image.width
                        || source_y as usize >= image.height
                    {
                        continue;
                    }
                    // Copy the stored bytes exactly; a pixel written through
                    // `WritePixelsBuffer` reads back unchanged.
                    let source = image.index(source_x as usize, source_y as usize);
                    let index = (y * width + x) * 4;
                    bytes[index..index + 4].copy_from_slice(&image.pixels[source..source + 4]);
                }
            }
            Ok(MultiValue::from_vec(vec![Value::Buffer(
                lua.create_buffer(bytes)?,
            )]))
        }
        "WritePixelsBuffer" => {
            let position = vector2_argument(args, 0, member)?;
            let size = vector2_argument(args, 1, member)?;
            let Value::Buffer(buffer) = required(args, 2, member)? else {
                return Err(invalid_argument(member, 2, "buffer"));
            };
            let bytes = buffer.to_vec();
            let (left, top, width, height) = pixel_region(position, size, member)?;
            if bytes.len() < width * height * 4 {
                return Err(mlua::Error::RuntimeError(format!(
                    "EditableImage:WritePixelsBuffer expects a buffer of at least {} bytes",
                    width * height * 4
                )));
            }
            for y in 0..height {
                let target_y = top + y as i64;
                if target_y < 0 || target_y as usize >= image.height {
                    continue;
                }
                for x in 0..width {
                    let target_x = left + x as i64;
                    if target_x < 0 || target_x as usize >= image.width {
                        continue;
                    }
                    let index = (y * width + x) * 4;
                    let target = image.index(target_x as usize, target_y as usize);
                    image.pixels[target..target + 4].copy_from_slice(&bytes[index..index + 4]);
                }
            }
            Ok(MultiValue::new())
        }
        _ => Err(mlua::Error::RuntimeError(format!(
            "EditableImage:{member} is not implemented"
        ))),
    }
}

/// Validates a pixel region and returns its integer position and size.
///
/// Coordinates outside the canvas are clipped by the caller; a component
/// outside the documented region bound raises.
fn pixel_region(
    position: Vector2,
    size: Vector2,
    member: &str,
) -> mlua::Result<(i64, i64, usize, usize)> {
    if !position.x.is_finite()
        || !position.y.is_finite()
        || !size.x.is_finite()
        || !size.y.is_finite()
        || size.x < 0.0
        || size.y < 0.0
    {
        return Err(mlua::Error::RuntimeError(format!(
            "EditableImage:{member} expects a finite position and non-negative size"
        )));
    }
    let width_requested = size.x.floor() as usize;
    let height_requested = size.y.floor() as usize;
    if width_requested > MAX_REGION || height_requested > MAX_REGION {
        return Err(mlua::Error::RuntimeError(format!(
            "EditableImage:{member} supports regions of at most {MAX_REGION} pixels per axis"
        )));
    }
    Ok((
        position.x.floor() as i64,
        position.y.floor() as i64,
        width_requested,
        height_requested,
    ))
}

/// The numeric value of an enum item, when it belongs to `enum_name`.
fn enum_item_value(value: &Value, enum_name: &str) -> Option<u32> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    let item = userdata.borrow::<crate::enum_api::EnumItemData>().ok()?;
    (item.enum_name == enum_name).then_some(item.value)
}
