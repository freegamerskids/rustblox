//! PNG, JPEG and TGA decoding to top-left-origin, straight-alpha RGBA8.

use std::io::Cursor;

use crate::error::{LoadError, decode, too_large, unsupported};

/// The largest accepted image width or height.
pub const MAX_IMAGE_DIMENSION: u32 = 4096;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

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
