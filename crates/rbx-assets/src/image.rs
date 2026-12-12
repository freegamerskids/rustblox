//! PNG, JPEG, TGA and DDS decoding to top-left-origin, straight-alpha RGBA8.

use std::io::Cursor;

use crate::error::{LoadError, decode, too_large, unsupported};

/// The largest accepted image width or height.
pub const MAX_IMAGE_DIMENSION: u32 = 4096;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
/// The four-byte magic at the start of a DDS file, which official content
/// packages use for sky, material and water maps (`.dds` and `.tex`).
const DDS_SIGNATURE: [u8; 4] = *b"DDS ";

/// A decoded image: tightly packed RGBA8 pixels with a top-left origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Image {
    pub(crate) fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, LoadError> {
        if width == 0 || height == 0 {
            return Err(decode("image has a zero dimension"));
        }
        if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
            return Err(too_large(format!("image is {width}x{height}")));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| too_large("image dimensions overflow"))?;
        if rgba.len() != expected {
            return Err(decode("RGBA buffer has the wrong length"));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// The width in pixels, at least one.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The height in pixels, at least one.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Tightly packed RGBA8 pixels, `width * height * 4` bytes.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The RGBA8 texel at `(x, y)`, or `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        Some([
            self.rgba[offset],
            self.rgba[offset + 1],
            self.rgba[offset + 2],
            self.rgba[offset + 3],
        ])
    }
}

/// Decodes an image, using `extension` only to recognise TGA.
pub(crate) fn decode_image(bytes: &[u8], extension: Option<&str>) -> Result<Image, LoadError> {
    if bytes.starts_with(&PNG_SIGNATURE) {
        return decode_png(bytes);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return decode_jpeg(bytes);
    }
    if bytes.starts_with(&DDS_SIGNATURE) {
        return decode_dds(bytes);
    }
    if extension.is_some_and(|extension| extension.eq_ignore_ascii_case("tga")) {
        return decode_tga(bytes);
    }
    Err(unsupported("unrecognised image format"))
}

fn decode_png(bytes: &[u8]) -> Result<Image, LoadError> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder
        .read_info()
        .map_err(|error| decode(format!("PNG header: {error}")))?;
    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    check_dimensions(width, height)?;
    let buffer_size = reader
        .output_buffer_size()
        .ok_or_else(|| too_large("PNG output buffer is too large"))?;
    let mut buffer = vec![0u8; buffer_size];
    let output = reader
        .next_frame(&mut buffer)
        .map_err(|error| decode(format!("PNG data: {error}")))?;
    check_dimensions(output.width, output.height)?;
    let used = &buffer[..output.buffer_size()];
    let rgba = png_to_rgba(&output, used)?;
    Image::new(output.width, output.height, rgba)
}

fn check_dimensions(width: u32, height: u32) -> Result<(), LoadError> {
    if width == 0 || height == 0 {
        return Err(decode("image has a zero dimension"));
    }
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(too_large(format!("image is {width}x{height}")));
    }
    Ok(())
}

fn png_to_rgba(output: &png::OutputInfo, bytes: &[u8]) -> Result<Vec<u8>, LoadError> {
    use png::{BitDepth, ColorType};

    let pixels = (output.width as usize) * (output.height as usize);
    let samples_per_pixel = match output.color_type {
        ColorType::Grayscale => 1,
        ColorType::GrayscaleAlpha => 2,
        ColorType::Rgb => 3,
        ColorType::Rgba => 4,
        ColorType::Indexed => return Err(decode("PNG palette was not expanded")),
    };
    let bytes_per_sample = match output.bit_depth {
        BitDepth::Eight => 1,
        BitDepth::Sixteen => 2,
        _ => return Err(decode("PNG bit depth was not expanded")),
    };
    let expected = pixels
        .checked_mul(samples_per_pixel * bytes_per_sample)
        .ok_or_else(|| too_large("PNG size overflow"))?;
    if bytes.len() < expected {
        return Err(decode("PNG frame is truncated"));
    }
    let bytes = &bytes[..expected];
    let mut rgba = Vec::with_capacity(pixels * 4);
    if bytes_per_sample == 1 {
        for pixel in bytes.chunks_exact(samples_per_pixel) {
            match output.color_type {
                ColorType::Grayscale => {
                    rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], 255]);
                }
                ColorType::GrayscaleAlpha => {
                    rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
                }
                ColorType::Rgb => {
                    rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
                }
                ColorType::Rgba => rgba.extend_from_slice(pixel),
                ColorType::Indexed => unreachable!("checked above"),
            }
        }
    } else {
        let sample = |offset: usize| -> u8 {
            let value = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]);
            ((u32::from(value) + 128) / 257) as u8
        };
        let stride = samples_per_pixel * 2;
        for offset in (0..bytes.len()).step_by(stride) {
            match output.color_type {
                ColorType::Grayscale => {
                    let gray = sample(offset);
                    rgba.extend_from_slice(&[gray, gray, gray, 255]);
                }
                ColorType::GrayscaleAlpha => {
                    let gray = sample(offset);
                    rgba.extend_from_slice(&[gray, gray, gray, sample(offset + 2)]);
                }
                ColorType::Rgb => {
                    rgba.extend_from_slice(&[
                        sample(offset),
                        sample(offset + 2),
                        sample(offset + 4),
                        255,
                    ]);
                }
                ColorType::Rgba => {
                    rgba.extend_from_slice(&[
                        sample(offset),
                        sample(offset + 2),
                        sample(offset + 4),
                        sample(offset + 6),
                    ]);
                }
                ColorType::Indexed => unreachable!("checked above"),
            }
        }
    }
    Ok(rgba)
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut index = 2;
    while index + 1 < bytes.len() {
        if bytes[index] != 0xFF {
            index += 1;
            continue;
        }
        let marker = bytes[index + 1];
        if marker == 0xFF {
            index += 1;
            continue;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            index += 2;
            continue;
        }
        if index + 4 > bytes.len() {
            return None;
        }
        let length = u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]) as usize;
        if length < 2 || index + 2 + length > bytes.len() {
            return None;
        }
        let is_start_of_frame = matches!(
            marker,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        );
        if is_start_of_frame {
            if length < 7 || index + 9 > bytes.len() {
                return None;
            }
            let height = u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]) as u32;
            let width = u16::from_be_bytes([bytes[index + 7], bytes[index + 8]]) as u32;
            return Some((width, height));
        }
        if marker == 0xDA {
            return None;
        }
        index += 2 + length;
    }
    None
}

fn decode_jpeg(bytes: &[u8]) -> Result<Image, LoadError> {
    let Some((width, height)) = jpeg_dimensions(bytes) else {
        return Err(decode("JPEG header has no frame"));
    };
    check_dimensions(width, height)?;
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    let pixels = decoder
        .decode()
        .map_err(|error| decode(format!("JPEG data: {error}")))?;
    let info = decoder
        .info()
        .ok_or_else(|| decode("JPEG decoder reported no image info"))?;
    let width = u32::from(info.width);
    let height = u32::from(info.height);
    check_dimensions(width, height)?;
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => {
            for gray in pixels {
                rgba.extend_from_slice(&[gray, gray, gray, 255]);
            }
        }
        jpeg_decoder::PixelFormat::L16 => {
            let (chunks, _) = pixels.as_chunks::<2>();
            for chunk in chunks {
                let value = u16::from_ne_bytes([chunk[0], chunk[1]]);
                let gray = ((u32::from(value) + 128) / 257) as u8;
                rgba.extend_from_slice(&[gray, gray, gray, 255]);
            }
        }
        jpeg_decoder::PixelFormat::RGB24 => {
            let (chunks, _) = pixels.as_chunks::<3>();
            for pixel in chunks {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        jpeg_decoder::PixelFormat::CMYK32 => {
            let (chunks, _) = pixels.as_chunks::<4>();
            for pixel in chunks {
                let key = u32::from(pixel[3]);
                let channel = |value: u8| ((u32::from(255 - value) * (255 - key)) / 255) as u8;
                rgba.extend_from_slice(&[
                    channel(pixel[0]),
                    channel(pixel[1]),
                    channel(pixel[2]),
                    255,
                ]);
            }
        }
    }
    Image::new(width, height, rgba)
}

fn decode_tga(bytes: &[u8]) -> Result<Image, LoadError> {
    if bytes.len() < 18 {
        return Err(decode("TGA header is truncated"));
    }
    let id_length = bytes[0] as usize;
    let color_map_type = bytes[1];
    let image_type = bytes[2];
    if color_map_type != 0 {
        return Err(unsupported("colormapped TGA is not supported"));
    }
    if image_type != 2 && image_type != 10 {
        return Err(unsupported("TGA image type is not true-colour"));
    }
    let width = u16::from_le_bytes([bytes[12], bytes[13]]) as u32;
    let height = u16::from_le_bytes([bytes[14], bytes[15]]) as u32;
    check_dimensions(width, height)?;
    let depth = bytes[16];
    let bytes_per_pixel = match depth {
        24 => 3,
        32 => 4,
        _ => return Err(unsupported("TGA pixel depth is not 24 or 32 bits")),
    };
    let descriptor = bytes[17];
    let top_origin = descriptor & 0x20 != 0;
    let right_origin = descriptor & 0x10 != 0;
    let start = 18 + id_length;
    if start > bytes.len() {
        return Err(decode("TGA image data is truncated"));
    }
    let mut data = bytes[start..].to_vec();
    if image_type == 10 {
        data = decode_tga_rle(&data, width as usize * height as usize, bytes_per_pixel)?;
    }
    let expected = width as usize * height as usize * bytes_per_pixel;
    if data.len() < expected {
        return Err(decode("TGA image data is truncated"));
    }
    let data = &data[..expected];
    let width_usize = width as usize;
    let height_usize = height as usize;
    let mut rgba = vec![0u8; width_usize * height_usize * 4];
    for row in 0..height_usize {
        let destination_row = if top_origin {
            row
        } else {
            height_usize - 1 - row
        };
        for column in 0..width_usize {
            let source_index = (row * width_usize + column) * bytes_per_pixel;
            let destination_column = if right_origin {
                width_usize - 1 - column
            } else {
                column
            };
            let destination = (destination_row * width_usize + destination_column) * 4;
            rgba[destination] = data[source_index + 2];
            rgba[destination + 1] = data[source_index + 1];
            rgba[destination + 2] = data[source_index];
            rgba[destination + 3] = if bytes_per_pixel == 4 {
                data[source_index + 3]
            } else {
                255
            };
        }
    }
    Image::new(width, height, rgba)
}

fn decode_tga_rle(
    data: &[u8],
    pixel_count: usize,
    bytes_per_pixel: usize,
) -> Result<Vec<u8>, LoadError> {
    let mut output = Vec::with_capacity(pixel_count * bytes_per_pixel);
    let mut index = 0;
    while output.len() < pixel_count * bytes_per_pixel {
        let Some(&header) = data.get(index) else {
            return Err(decode("TGA RLE packet is truncated"));
        };
        index += 1;
        let count = usize::from(header & 0x7F) + 1;
        if header & 0x80 != 0 {
            let Some(pixel) = data.get(index..index + bytes_per_pixel) else {
                return Err(decode("TGA RLE packet is truncated"));
            };
            index += bytes_per_pixel;
            for _ in 0..count {
                output.extend_from_slice(pixel);
            }
        } else {
            let packet_bytes = count * bytes_per_pixel;
            let Some(pixels) = data.get(index..index + packet_bytes) else {
                return Err(decode("TGA RLE packet is truncated"));
            };
            index += packet_bytes;
            output.extend_from_slice(pixels);
        }
        if output.len() > pixel_count * bytes_per_pixel {
            return Err(decode("TGA RLE stream overruns the image"));
        }
    }
    Ok(output)
}

/// The DirectDraw pixel format flags used by the DDS header.
const DDPF_FOURCC: u32 = 0x4;
const DDPF_RGB: u32 = 0x40;

/// One compressed block family used by the official content packages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockFormat {
    /// BC1 / DXT1: 4x4 colour, optional one-bit transparency.
    Bc1,
    /// BC2 / DXT3: 4x4 colour with explicit 4-bit alpha.
    Bc2,
    /// BC3 / DXT5: 4x4 colour with interpolated alpha.
    Bc3,
    /// BC5 / ATI2: two interpolated channels, the usual normal-map block.
    Bc5,
}

fn decode_dds(bytes: &[u8]) -> Result<Image, LoadError> {
    const HEADER_BYTES: usize = 128;
    if bytes.len() < HEADER_BYTES {
        return Err(decode("DDS header is truncated"));
    }
    if u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) != 124 {
        return Err(decode("DDS header size is not 124"));
    }
    let height = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let width = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    check_dimensions(width, height)?;
    let pixel_format_size = u32::from_le_bytes([bytes[76], bytes[77], bytes[78], bytes[79]]);
    if pixel_format_size != 32 {
        return Err(decode("DDS pixel format size is not 32"));
    }
    let pixel_flags = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]);
    let four_cc = &bytes[84..88];
    let data = &bytes[HEADER_BYTES..];
    if pixel_flags & DDPF_FOURCC != 0 {
        let format = match four_cc {
            b"DXT1" => BlockFormat::Bc1,
            b"DXT3" => BlockFormat::Bc2,
            b"DXT5" => BlockFormat::Bc3,
            b"ATI2" | b"BC5U" => BlockFormat::Bc5,
            b"DX10" => return Err(unsupported("DDS DX10 header blocks are not supported")),
            _ => return Err(unsupported("DDS compression is not supported")),
        };
        return decode_dds_blocks(width, height, data, format);
    }
    if pixel_flags & DDPF_RGB == 0 {
        return Err(unsupported("DDS pixel format is not RGB"));
    }
    let bit_count = u32::from_le_bytes([bytes[88], bytes[89], bytes[90], bytes[91]]);
    if bit_count != 32 {
        return Err(unsupported("DDS uncompressed depth is not 32 bits"));
    }
    let masks = [
        u32::from_le_bytes([bytes[92], bytes[93], bytes[94], bytes[95]]),
        u32::from_le_bytes([bytes[96], bytes[97], bytes[98], bytes[99]]),
        u32::from_le_bytes([bytes[100], bytes[101], bytes[102], bytes[103]]),
        u32::from_le_bytes([bytes[104], bytes[105], bytes[106], bytes[107]]),
    ];
    decode_dds_uncompressed(width, height, data, masks)
}

fn decode_dds_blocks(
    width: u32,
    height: u32,
    data: &[u8],
    format: BlockFormat,
) -> Result<Image, LoadError> {
    let block_bytes = match format {
        BlockFormat::Bc1 => 8,
        BlockFormat::Bc2 | BlockFormat::Bc3 | BlockFormat::Bc5 => 16,
    };
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let expected = (blocks_x as usize)
        .checked_mul(blocks_y as usize)
        .and_then(|blocks| blocks.checked_mul(block_bytes))
        .ok_or_else(|| too_large("DDS block count overflows"))?;
    if data.len() < expected {
        return Err(decode("DDS image data is truncated"));
    }
    let width_usize = width as usize;
    let height_usize = height as usize;
    let mut rgba = vec![0u8; width_usize * height_usize * 4];
    for block_y in 0..blocks_y {
        for block_x in 0..blocks_x {
            let offset = ((block_y * blocks_x + block_x) as usize) * block_bytes;
            let block = &data[offset..offset + block_bytes];
            let pixels = decode_dds_block(block, format);
            for row in 0..4 {
                let y = block_y * 4 + row;
                if y >= height {
                    break;
                }
                for column in 0..4 {
                    let x = block_x * 4 + column;
                    if x >= width {
                        break;
                    }
                    let destination = ((y as usize) * width_usize + x as usize) * 4;
                    rgba[destination..destination + 4]
                        .copy_from_slice(&pixels[(row * 4 + column) as usize]);
                }
            }
        }
    }
    Image::new(width, height, rgba)
}

/// Decodes one compressed block into sixteen RGBA pixels in row-major order.
fn decode_dds_block(block: &[u8], format: BlockFormat) -> [[u8; 4]; 16] {
    let mut pixels = [[0u8; 4]; 16];
    let (colours, transparent) = if format == BlockFormat::Bc5 {
        // The first half of a BC5 block is the red channel and the second the
        // green channel; reconstruct the tangent-space Z in blue.
        let red = decode_bc3_alpha(&block[0..8], 0);
        let green = decode_bc3_alpha(&block[8..16], 0);
        for index in 0..16 {
            let value = |channel: i32| channel.clamp(0, 255) as u8;
            let nx = i32::from(red[index]) * 2 - 255;
            let ny = i32::from(green[index]) * 2 - 255;
            let nz = (255 * 255 - nx * nx - ny * ny).max(0).isqrt();
            pixels[index] = [
                value((nx + 255) / 2),
                value((ny + 255) / 2),
                value((nz + 255) / 2),
                255,
            ];
        }
        return pixels;
    } else if format == BlockFormat::Bc1 {
        decode_bc1_colours(block)
    } else {
        decode_bc1_colours(&block[8..16])
    };
    for (index, pixel) in pixels.iter_mut().enumerate() {
        *pixel = colours[index];
    }
    match format {
        BlockFormat::Bc1 => {
            for (index, pixel) in pixels.iter_mut().enumerate() {
                if transparent[index] {
                    pixel[3] = 0;
                }
            }
        }
        BlockFormat::Bc2 => {
            let alpha = u64::from_le_bytes(block[0..8].try_into().expect("eight bytes"));
            for (index, pixel) in pixels.iter_mut().enumerate() {
                pixel[3] = ((alpha >> (4 * index)) & 0xF) as u8 * 17;
            }
        }
        BlockFormat::Bc3 => {
            let alpha = decode_bc3_alpha(&block[0..8], 0);
            for (index, pixel) in pixels.iter_mut().enumerate() {
                pixel[3] = alpha[index];
            }
        }
        BlockFormat::Bc5 => unreachable!("BC5 is decoded above"),
    }
    pixels
}

/// Decodes the eight-byte colour half of a BC1/BC2/BC3 block.
fn decode_bc1_colours(block: &[u8]) -> ([[u8; 4]; 16], [bool; 16]) {
    let first = u16::from_le_bytes([block[0], block[1]]);
    let second = u16::from_le_bytes([block[2], block[3]]);
    let indices = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
    let a = rgb565(first);
    let b = rgb565(second);
    let mut palette = [[0u8; 4]; 4];
    palette[0] = [a.0, a.1, a.2, 255];
    palette[1] = [b.0, b.1, b.2, 255];
    let mut transparent = [false; 16];
    if first > second {
        palette[2] = [
            ((2 * u16::from(a.0) + u16::from(b.0)) / 3) as u8,
            ((2 * u16::from(a.1) + u16::from(b.1)) / 3) as u8,
            ((2 * u16::from(a.2) + u16::from(b.2)) / 3) as u8,
            255,
        ];
        palette[3] = [
            ((u16::from(a.0) + 2 * u16::from(b.0)) / 3) as u8,
            ((u16::from(a.1) + 2 * u16::from(b.1)) / 3) as u8,
            ((u16::from(a.2) + 2 * u16::from(b.2)) / 3) as u8,
            255,
        ];
    } else {
        palette[2] = [
            ((u16::from(a.0) + u16::from(b.0)) / 2) as u8,
            ((u16::from(a.1) + u16::from(b.1)) / 2) as u8,
            ((u16::from(a.2) + u16::from(b.2)) / 2) as u8,
            255,
        ];
        palette[3] = [0, 0, 0, 255];
    }
    let mut pixels = [[0u8; 4]; 16];
    for (index, pixel) in pixels.iter_mut().enumerate() {
        let choice = ((indices >> (2 * index)) & 3) as usize;
        *pixel = palette[choice];
        transparent[index] = choice == 3 && first <= second;
    }
    (pixels, transparent)
}

fn decode_bc3_alpha(block: &[u8], offset: usize) -> [u8; 16] {
    let a0 = block[offset];
    let a1 = block[offset + 1];
    let mut palette = [0u8; 8];
    palette[0] = a0;
    palette[1] = a1;
    if a0 > a1 {
        for step in 1..7 {
            let left = u16::from(a0) * (7 - step) as u16;
            let right = u16::from(a1) * step as u16;
            palette[step + 1] = ((left + right) / 7) as u8;
        }
    } else {
        for step in 1..5 {
            let left = u16::from(a0) * (5 - step) as u16;
            let right = u16::from(a1) * step as u16;
            palette[step + 1] = ((left + right) / 5) as u8;
        }
        palette[6] = 0;
        palette[7] = 255;
    }
    let mut bits = 0u64;
    for (index, byte) in block[offset + 2..offset + 8].iter().enumerate() {
        bits |= u64::from(*byte) << (8 * index);
    }
    let mut alpha = [0u8; 16];
    for (index, value) in alpha.iter_mut().enumerate() {
        *value = palette[((bits >> (3 * index)) & 7) as usize];
    }
    alpha
}

fn rgb565(value: u16) -> (u8, u8, u8) {
    let red = ((value >> 11) & 0x1F) * 255 / 31;
    let green = ((value >> 5) & 0x3F) * 255 / 63;
    let blue = (value & 0x1F) * 255 / 31;
    (red as u8, green as u8, blue as u8)
}

fn decode_dds_uncompressed(
    width: u32,
    height: u32,
    data: &[u8],
    masks: [u32; 4],
) -> Result<Image, LoadError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| too_large("DDS dimensions overflow"))?;
    if data.len() < expected {
        return Err(decode("DDS image data is truncated"));
    }
    let channels: Vec<Option<(u32, u32)>> = masks
        .iter()
        .map(|mask| {
            if *mask == 0 {
                None
            } else {
                Some((mask.trailing_zeros(), mask.count_ones()))
            }
        })
        .collect();
    let mut rgba = vec![0u8; expected];
    for (index, pixel) in data[..expected].as_chunks::<4>().0.iter().enumerate() {
        let word = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
        for channel in 0..4 {
            let Some((shift, bits)) = channels[channel] else {
                rgba[index * 4 + channel] = if channel == 3 { 255 } else { 0 };
                continue;
            };
            let raw = (word >> shift) & ((1u32 << bits) - 1);
            let maximum = (1u32 << bits) - 1;
            rgba[index * 4 + channel] = ((u64::from(raw) * 255) / u64::from(maximum)) as u8;
        }
    }
    Image::new(width, height, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_png(
        width: u32,
        height: u32,
        color: png::ColorType,
        depth: png::BitDepth,
        data: &[u8],
    ) -> Vec<u8> {
        let mut output = Vec::new();
        {
            let mut encoder = png::Encoder::new(Cursor::new(&mut output), width, height);
            encoder.set_color(color);
            encoder.set_depth(depth);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(data).unwrap();
        }
        output
    }

    #[test]
    fn decodes_one_pixel_rgba_png() {
        let png = encode_png(
            1,
            1,
            png::ColorType::Rgba,
            png::BitDepth::Eight,
            &[10, 20, 30, 40],
        );
        let image = decode_image(&png, Some("png")).unwrap();
        assert_eq!((image.width(), image.height()), (1, 1));
        assert_eq!(image.rgba(), &[10, 20, 30, 40]);
    }

    #[test]
    fn rounds_sixteen_bit_gray() {
        let png = encode_png(
            1,
            1,
            png::ColorType::Grayscale,
            png::BitDepth::Sixteen,
            &[0x80, 0x00],
        );
        let image = decode_image(&png, Some("png")).unwrap();
        assert_eq!(image.pixel(0, 0), Some([128, 128, 128, 255]));
    }

    #[test]
    fn decodes_bottom_left_tga() {
        // Two rows stored bottom-first: blue, green then red, white.
        let mut tga = vec![0u8; 18];
        tga[2] = 2;
        tga[12..14].copy_from_slice(&2u16.to_le_bytes());
        tga[14..16].copy_from_slice(&2u16.to_le_bytes());
        tga[16] = 24;
        tga.extend_from_slice(&[
            255, 0, 0, // blue
            0, 255, 0, // green
            0, 0, 255, // red
            255, 255, 255, // white
        ]);
        let image = decode_image(&tga, Some("tga")).unwrap();
        assert_eq!(image.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(image.pixel(1, 0), Some([255, 255, 255, 255]));
        assert_eq!(image.pixel(0, 1), Some([0, 0, 255, 255]));
        assert_eq!(image.pixel(1, 1), Some([0, 255, 0, 255]));
    }

    #[test]
    fn decodes_rle_tga_identically() {
        let mut tga = vec![0u8; 18];
        tga[2] = 10;
        tga[12..14].copy_from_slice(&2u16.to_le_bytes());
        tga[14..16].copy_from_slice(&2u16.to_le_bytes());
        tga[16] = 24;
        tga.extend_from_slice(&[
            0x80, 255, 0, 0, // blue
            0x80, 0, 255, 0, // green
            0x80, 0, 0, 255, // red
            0x80, 255, 255, 255, // white
        ]);
        let image = decode_image(&tga, Some("tga")).unwrap();
        assert_eq!(image.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(image.pixel(1, 0), Some([255, 255, 255, 255]));
        assert_eq!(image.pixel(0, 1), Some([0, 0, 255, 255]));
        assert_eq!(image.pixel(1, 1), Some([0, 255, 0, 255]));
    }

    #[test]
    fn preserves_tga_alpha() {
        let mut tga = vec![0u8; 18];
        tga[2] = 2;
        tga[12..14].copy_from_slice(&2u16.to_le_bytes());
        tga[14..16].copy_from_slice(&2u16.to_le_bytes());
        tga[16] = 32;
        tga[17] = 0x20;
        tga.extend_from_slice(&[0, 0, 255, 0x00, 0, 255, 0, 0x7F]);
        tga.extend_from_slice(&[255, 0, 0, 0x80, 255, 255, 255, 0xFF]);
        let image = decode_image(&tga, Some("tga")).unwrap();
        assert_eq!(image.pixel(0, 0), Some([255, 0, 0, 0x00]));
        assert_eq!(image.pixel(1, 0), Some([0, 255, 0, 0x7F]));
        assert_eq!(image.pixel(0, 1), Some([0, 0, 255, 0x80]));
        assert_eq!(image.pixel(1, 1), Some([255, 255, 255, 0xFF]));
    }

    #[test]
    fn rejects_large_zero_and_truncated_pngs() {
        let data = vec![1, 2, 3, 4];
        let wide_data = vec![0u8; 4097 * 4];
        let wide = encode_png(
            4097,
            1,
            png::ColorType::Rgba,
            png::BitDepth::Eight,
            &wide_data,
        );
        assert_eq!(
            decode_image(&wide, Some("png")).unwrap_err().kind(),
            crate::LoadErrorKind::TooLarge
        );

        let truncated = encode_png(1, 1, png::ColorType::Rgba, png::BitDepth::Eight, &data);
        assert_eq!(
            decode_image(&truncated[..20], Some("png"))
                .unwrap_err()
                .kind(),
            crate::LoadErrorKind::Decode
        );

        let mut zero = truncated.clone();
        zero[16..20].copy_from_slice(&0u32.to_be_bytes());
        assert!(decode_image(&zero, Some("png")).is_err());
    }

    #[test]
    fn extension_controls_tga_sniffing() {
        let mut tga = vec![0u8; 18];
        tga[2] = 2;
        tga[12..14].copy_from_slice(&1u16.to_le_bytes());
        tga[14..16].copy_from_slice(&1u16.to_le_bytes());
        tga[16] = 24;
        tga.extend_from_slice(&[0, 0, 255]);
        assert_eq!(
            decode_image(&tga, None).unwrap_err().kind(),
            crate::LoadErrorKind::UnsupportedFormat
        );
        assert_eq!(
            decode_image(&tga, Some("png")).unwrap_err().kind(),
            crate::LoadErrorKind::UnsupportedFormat
        );
        assert_eq!(
            decode_image(b"BMxxxx", Some("png")).unwrap_err().kind(),
            crate::LoadErrorKind::UnsupportedFormat
        );
    }

    #[test]
    fn decodes_grayscale_and_cmyk_jpegs() {
        let gray = decode_image(include_bytes!("../testdata/gray_8x8.jpg"), Some("jpg")).unwrap();
        let [red, green, blue, alpha] = gray.pixel(0, 0).unwrap();
        assert!(red.abs_diff(green) <= 2);
        assert!(green.abs_diff(blue) <= 2);
        assert!(red.abs_diff(128) <= 3);
        assert_eq!(alpha, 255);

        let cmyk = decode_image(include_bytes!("../testdata/cmyk_8x8.jpg"), Some("jpg")).unwrap();
        for y in 0..8 {
            for x in 0..8 {
                let [red, green, blue, alpha] = cmyk.pixel(x, y).unwrap();
                assert!(red >= 200, "red {red}");
                assert!(green <= 60, "green {green}");
                assert!(blue <= 60, "blue {blue}");
                assert_eq!(alpha, 255);
            }
        }
    }

    #[test]
    fn honours_tga_right_origin() {
        let mut tga = vec![0u8; 18];
        tga[2] = 2;
        tga[12..14].copy_from_slice(&2u16.to_le_bytes());
        tga[14..16].copy_from_slice(&2u16.to_le_bytes());
        tga[16] = 24;
        tga[17] = 0x10;
        // Bottom row stored right-to-left, then the top row.
        tga.extend_from_slice(&[
            0, 0, 255, // red, bottom-right
            255, 0, 0, // blue, bottom-left
            255, 255, 255, // white, top-right
            0, 255, 0, // green, top-left
        ]);
        let image = decode_image(&tga, Some("tga")).unwrap();
        assert_eq!(image.pixel(0, 0), Some([0, 255, 0, 255]));
        assert_eq!(image.pixel(1, 0), Some([255, 255, 255, 255]));
        assert_eq!(image.pixel(0, 1), Some([0, 0, 255, 255]));
        assert_eq!(image.pixel(1, 1), Some([255, 0, 0, 255]));
    }

    fn dds_header(width: u32, height: u32, four_cc: &[u8; 4], pixel_flags: u32) -> Vec<u8> {
        let mut header = vec![0u8; 128];
        header[0..4].copy_from_slice(b"DDS ");
        header[4..8].copy_from_slice(&124u32.to_le_bytes());
        header[12..16].copy_from_slice(&height.to_le_bytes());
        header[16..20].copy_from_slice(&width.to_le_bytes());
        header[76..80].copy_from_slice(&32u32.to_le_bytes());
        header[80..84].copy_from_slice(&pixel_flags.to_le_bytes());
        header[84..88].copy_from_slice(four_cc);
        header
    }

    fn bc1_block(first: u16, second: u16, indices: u32) -> Vec<u8> {
        let mut block = Vec::with_capacity(8);
        block.extend_from_slice(&first.to_le_bytes());
        block.extend_from_slice(&second.to_le_bytes());
        block.extend_from_slice(&indices.to_le_bytes());
        block
    }

    #[test]
    fn decodes_a_bc1_colour_block() {
        // c0 is pure red, c1 pure blue; every index is c0.
        let mut bytes = dds_header(4, 4, b"DXT1", 0x4);
        bytes.extend_from_slice(&bc1_block(0xF800, 0x001F, 0));
        let image = decode_image(&bytes, Some("dds")).unwrap();
        assert_eq!((image.width(), image.height()), (4, 4));
        for y in 0..4 {
            for x in 0..4 {
                assert_eq!(image.pixel(x, y), Some([255, 0, 0, 255]));
            }
        }
    }

    #[test]
    fn bc1_three_colour_mode_has_a_transparent_index() {
        // c0 < c1 selects the three-colour mode; index 3 is transparent.
        let mut bytes = dds_header(4, 4, b"DXT1", 0x4);
        bytes.extend_from_slice(&bc1_block(0x001F, 0xF800, u32::MAX));
        let image = decode_image(&bytes, Some("tex")).unwrap();
        assert_eq!(image.pixel(0, 0), Some([0, 0, 0, 0]));
    }

    #[test]
    fn decodes_bc3_interpolated_alpha() {
        let mut block = vec![255u8, 0];
        let mut bits = 0u64;
        // Pixel 0 index 0 (255), pixel 1 index 1 (0), pixel 2 index 7
        // (one seventh of a0, the six-to-one interpolation endpoint).
        bits |= 1 << 3;
        bits |= 7 << 6;
        for index in 0..6 {
            block.push(((bits >> (8 * index)) & 0xFF) as u8);
        }
        block.extend_from_slice(&bc1_block(0xF800, 0xF800, 0));
        let mut bytes = dds_header(4, 4, b"DXT5", 0x4);
        bytes.extend_from_slice(&block);
        let image = decode_image(&bytes, Some("dds")).unwrap();
        assert_eq!(image.pixel(0, 0).unwrap()[3], 255);
        assert_eq!(image.pixel(1, 0).unwrap()[3], 0);
        assert_eq!(image.pixel(2, 0).unwrap()[3], 36);
        assert_eq!(image.pixel(0, 0).unwrap()[0], 255);
    }

    #[test]
    fn decodes_uncompressed_bgra_dds() {
        let mut header = vec![0u8; 128];
        header[0..4].copy_from_slice(b"DDS ");
        header[4..8].copy_from_slice(&124u32.to_le_bytes());
        header[12..16].copy_from_slice(&1u32.to_le_bytes());
        header[16..20].copy_from_slice(&1u32.to_le_bytes());
        header[76..80].copy_from_slice(&32u32.to_le_bytes());
        header[80..84].copy_from_slice(&0x41u32.to_le_bytes()); // RGB | alphapixels
        header[88..92].copy_from_slice(&32u32.to_le_bytes());
        header[92..96].copy_from_slice(&0x00FF0000u32.to_le_bytes());
        header[96..100].copy_from_slice(&0x0000FF00u32.to_le_bytes());
        header[100..104].copy_from_slice(&0x000000FFu32.to_le_bytes());
        header[104..108].copy_from_slice(&0xFF000000u32.to_le_bytes());
        header.extend_from_slice(&[10, 20, 30, 40]);
        let image = decode_image(&header, Some("dds")).unwrap();
        assert_eq!(image.pixel(0, 0), Some([30, 20, 10, 40]));
    }

    #[test]
    fn rejects_a_truncated_dds_block() {
        let mut bytes = dds_header(4, 4, b"DXT1", 0x4);
        bytes.extend_from_slice(&[0, 0, 0]);
        assert_eq!(
            decode_image(&bytes, Some("dds")).unwrap_err().kind(),
            crate::LoadErrorKind::Decode
        );
    }

    #[test]
    fn decodes_red_jpeg_fixture() {
        let jpeg = include_bytes!("../testdata/red_8x8.jpg");
        let image = decode_image(jpeg, Some("jpg")).unwrap();
        assert_eq!((image.width(), image.height()), (8, 8));
        for y in 0..8 {
            for x in 0..8 {
                let [red, green, blue, alpha] = image.pixel(x, y).unwrap();
                assert!(red.abs_diff(255) <= 2, "red {red}");
                assert!(green <= 2, "green {green}");
                assert!(blue <= 2, "blue {blue}");
                assert_eq!(alpha, 255);
            }
        }
    }
}
