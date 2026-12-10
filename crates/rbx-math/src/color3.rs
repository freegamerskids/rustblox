use std::error::Error;
use std::fmt;

/// A color with 32-bit floating-point red, green and blue channels.
///
/// The engine stores channels as open-ended floats. Most properties expect
/// values in the `0.0..=1.0` range, but out-of-range values are preserved by
/// the constructors rather than clamped. Conversions such as [`Color3::to_hex`]
/// that cannot express out-of-range channels define their own clamping rule.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Color3 {
    /// Red channel.
    pub r: f32,
    /// Green channel.
    pub g: f32,
    /// Blue channel.
    pub b: f32,
}

impl Color3 {
    /// Builds a color from channel values stored exactly as given.
    ///
    /// The engine documentation describes channels as being in the range
    /// `0.0..=1.0`, but it does not clamp them: a color built from
    /// byte-scale values or HDR values keeps them.
    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    /// Builds a color from byte-scale components, dividing each by 255.
    ///
    /// No rounding or clamping is applied to the inputs. Passing `255.0`
    /// yields a channel of `1.0`; passing `128.0` yields `128.0 / 255.0`.
    pub fn from_rgb(r: f32, g: f32, b: f32) -> Self {
        Self::new(r / 255.0, g / 255.0, b / 255.0)
    }

    /// Builds a color from hue, saturation and value, each on a `0.0..=1.0`
    /// scale for conventional colors.
    ///
    /// The hue wraps modulo one (so `1.0` and `-0.25` name the same hue as
    /// `0.0` and `0.75`), while saturation and value are used directly. The
    /// documentation only defines inputs in `0.0..=1.0`; out-of-range
    /// saturation or value values are evaluated by the same sector formula
    /// and can produce out-of-gamut channels.
    pub fn from_hsv(hue: f32, saturation: f32, value: f32) -> Self {
        let sector_position = hue.rem_euclid(1.0) * 6.0;
        let sector = sector_position.floor();
        let fraction = sector_position - sector;
        let p = value * (1.0 - saturation);
        let q = value * (1.0 - saturation * fraction);
        let t = value * (1.0 - saturation * (1.0 - fraction));
        // For a finite hue the sector is in 0..=5 after wrapping; the fallback
        // arm keeps the function total for NaN and infinite hues.
        match sector as i32 {
            0 => Self::new(value, t, p),
            1 => Self::new(q, value, p),
            2 => Self::new(p, value, t),
            3 => Self::new(p, q, value),
            4 => Self::new(t, p, value),
            _ => Self::new(value, p, q),
        }
    }

    /// Converts the color to `(hue, saturation, value)`, each on a
    /// `0.0..=1.0` scale for conventional colors.
    ///
    /// Grey colors report a hue of `0.0`; black reports saturation `0.0` and
    /// value `0.0`. Out-of-range channels are converted by the same formulas,
    /// which can yield values outside `0.0..=1.0`.
    pub fn to_hsv(self) -> (f32, f32, f32) {
        let max = self.r.max(self.g).max(self.b);
        let min = self.r.min(self.g).min(self.b);
        let delta = max - min;
        let value = max;
        let saturation = if max == 0.0 { 0.0 } else { delta / max };
        let hue = if delta == 0.0 {
            0.0
        } else if max == self.r {
            ((self.g - self.b) / delta).rem_euclid(6.0) / 6.0
        } else if max == self.g {
            (((self.b - self.r) / delta) + 2.0) / 6.0
        } else {
            (((self.r - self.g) / delta) + 4.0) / 6.0
        };
        (hue, saturation, value)
    }

    /// Parses a web-style hexadecimal color.
    ///
    /// The input may start with one `#`, followed by either six hexadecimal
    /// digits (`RRGGBB`) or three (`RGB`, with each digit doubled so that
    /// `FA0` means `FFAA00`). ASCII letter digits are case insensitive. Any
    /// other shape is rejected.
    pub fn from_hex(hex: &str) -> Result<Self, HexColorError> {
        let digits = hex.strip_prefix('#').unwrap_or(hex).as_bytes();
        match digits.len() {
            3 => {
                let r = hex_digit(digits[0])?;
                let g = hex_digit(digits[1])?;
                let b = hex_digit(digits[2])?;
                Ok(Self::new(
                    f32::from(r * 17) / 255.0,
                    f32::from(g * 17) / 255.0,
                    f32::from(b * 17) / 255.0,
                ))
            }
            6 => {
                let mut channels = [0_u8; 3];
                for (index, channel) in channels.iter_mut().enumerate() {
                    *channel =
                        hex_digit(digits[index * 2])? * 16 + hex_digit(digits[index * 2 + 1])?;
                }
                Ok(Self::from_rgb(
                    f32::from(channels[0]),
                    f32::from(channels[1]),
                    f32::from(channels[2]),
                ))
            }
            _ => Err(HexColorError::InvalidLength),
        }
    }

    /// Formats the color as six lowercase hexadecimal digits without a `#`.
    ///
    /// Each channel is clamped to `0.0..=1.0`, scaled by 255 and rounded half
    /// away from zero. This makes every in-range color, including colors
    /// produced by [`Color3::from_rgb`], round-trip through
    /// [`Color3::from_hex`]; out-of-range channels are clamped to the nearest
    /// representable endpoint.
    pub fn to_hex(self) -> String {
        let [r, g, b] =
            [self.r, self.g, self.b].map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
        format!("{r:02x}{g:02x}{b:02x}")
    }

    /// Linearly interpolates from this color toward `goal`.
    ///
    /// `alpha` is not constrained or clamped: `0.0` returns this color, `1.0`
    /// returns `goal`, and values outside that range extrapolate.
    pub fn lerp(self, goal: Self, alpha: f32) -> Self {
        Self::new(
            self.r + (goal.r - self.r) * alpha,
            self.g + (goal.g - self.g) * alpha,
            self.b + (goal.b - self.b) * alpha,
        )
    }
}

fn hex_digit(byte: u8) -> Result<u8, HexColorError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(HexColorError::InvalidDigit),
    }
}

/// Why [`Color3::from_hex`] rejected its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HexColorError {
    /// After an optional leading `#`, the string was not three or six bytes long.
    InvalidLength,
    /// A character was not an ASCII hexadecimal digit.
    InvalidDigit,
}

impl fmt::Display for HexColorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength => {
                f.write_str("hex color must have three or six digits after an optional '#'")
            }
            Self::InvalidDigit => f.write_str("hex color contains a non-hexadecimal character"),
        }
    }
}

impl Error for HexColorError {}

#[cfg(test)]
mod tests {
    use super::{Color3, HexColorError};

    const EPSILON: f32 = 1e-6;

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() <= EPSILON,
            "expected {expected}, got {actual}"
        );
    }

    fn assert_color(actual: Color3, expected: Color3) {
        assert_close(actual.r, expected.r);
        assert_close(actual.g, expected.g);
        assert_close(actual.b, expected.b);
    }

    #[test]
    fn stores_components_as_given() {
        let color = Color3::new(1.0, 0.5, 0.0);
        assert_eq!(color.r, 1.0);
        assert_eq!(color.g, 0.5);
        assert_eq!(color.b, 0.0);
    }

    #[test]
    fn from_rgb_divides_by_255() {
        assert_color(
            Color3::from_rgb(255.0, 128.0, 0.0),
            Color3::new(1.0, 128.0 / 255.0, 0.0),
        );
        assert_color(
            Color3::from_rgb(0.0, 0.0, 255.0),
            Color3::new(0.0, 0.0, 1.0),
        );
    }

    #[test]
    fn from_rgb_does_not_clamp() {
        let color = Color3::from_rgb(500.0, 100.0, -10.0);
        assert_close(color.r, 500.0 / 255.0);
        assert_close(color.g, 100.0 / 255.0);
        assert_close(color.b, -10.0 / 255.0);
    }

    #[test]
    fn from_hsv_primaries() {
        assert_color(Color3::from_hsv(0.0, 1.0, 1.0), Color3::new(1.0, 0.0, 0.0));
        assert_color(
            Color3::from_hsv(1.0 / 3.0, 1.0, 1.0),
            Color3::new(0.0, 1.0, 0.0),
        );
        assert_color(
            Color3::from_hsv(2.0 / 3.0, 1.0, 1.0),
            Color3::new(0.0, 0.0, 1.0),
        );
        assert_color(Color3::from_hsv(0.0, 0.0, 1.0), Color3::new(1.0, 1.0, 1.0));
        assert_color(Color3::from_hsv(0.0, 1.0, 0.5), Color3::new(0.5, 0.0, 0.0));
    }

    #[test]
    fn from_hsv_wraps_hue() {
        assert_color(Color3::from_hsv(1.0, 1.0, 1.0), Color3::new(1.0, 0.0, 0.0));
        assert_color(
            Color3::from_hsv(-0.25, 1.0, 1.0),
            Color3::new(0.5, 0.0, 1.0),
        );
    }

    #[test]
    fn from_hsv_evaluates_out_of_range_saturation_and_value() {
        assert_color(Color3::from_hsv(0.0, 0.0, 2.0), Color3::new(2.0, 2.0, 2.0));
        assert_color(Color3::from_hsv(0.0, 1.0, 2.0), Color3::new(2.0, 0.0, 0.0));
    }

    #[test]
    fn hsv_round_trip() {
        let orange = Color3::from_rgb(255.0, 128.0, 0.0);
        let (hue, saturation, value) = orange.to_hsv();
        assert_close(hue, 0.083_660_13);
        assert_close(saturation, 1.0);
        assert_close(value, 1.0);
        assert_color(
            Color3::from_hsv(hue, saturation, value),
            Color3::new(1.0, 128.0 / 255.0, 0.0),
        );
        assert_eq!(
            Color3::from_hsv(hue, saturation, value * 0.5).to_hex(),
            "804000"
        );
    }

    #[test]
    fn to_hsv_primaries_and_greys() {
        let (hue, saturation, value) = Color3::new(0.0, 1.0, 0.0).to_hsv();
        assert_close(hue, 1.0 / 3.0);
        assert_close(saturation, 1.0);
        assert_close(value, 1.0);

        let (hue, saturation, value) = Color3::new(0.0, 0.0, 1.0).to_hsv();
        assert_close(hue, 2.0 / 3.0);
        assert_close(saturation, 1.0);
        assert_close(value, 1.0);

        let (hue, saturation, value) = Color3::new(1.0, 1.0, 1.0).to_hsv();
        assert_close(hue, 0.0);
        assert_close(saturation, 0.0);
        assert_close(value, 1.0);

        let (hue, saturation, value) = Color3::new(0.0, 0.0, 0.0).to_hsv();
        assert_close(hue, 0.0);
        assert_close(saturation, 0.0);
        assert_close(value, 0.0);
    }

    #[test]
    fn from_hex_accepts_both_lengths_and_optional_hash() {
        let orange = Color3::from_rgb(255.0, 128.0, 0.0);
        assert_color(Color3::from_hex("#FF8000").unwrap(), orange);
        assert_color(Color3::from_hex("FF8000").unwrap(), orange);
        assert_color(Color3::from_hex("0f0").unwrap(), Color3::new(0.0, 1.0, 0.0));
        assert_color(
            Color3::from_hex("#FFF").unwrap(),
            Color3::new(1.0, 1.0, 1.0),
        );
        assert_color(
            Color3::from_hex("abc").unwrap(),
            Color3::from_rgb(170.0, 187.0, 204.0),
        );
        assert_eq!(
            Color3::from_hex("ec008c").unwrap(),
            Color3::from_rgb(236.0, 0.0, 140.0)
        );
    }

    #[test]
    fn from_hex_rejects_bad_input() {
        assert_eq!(Color3::from_hex(""), Err(HexColorError::InvalidLength));
        assert_eq!(Color3::from_hex("#"), Err(HexColorError::InvalidLength));
        assert_eq!(
            Color3::from_hex("#12345"),
            Err(HexColorError::InvalidLength)
        );
        assert_eq!(
            Color3::from_hex("1234567"),
            Err(HexColorError::InvalidLength)
        );
        assert_eq!(Color3::from_hex("ggg"), Err(HexColorError::InvalidDigit));
        assert_eq!(Color3::from_hex("##fff"), Err(HexColorError::InvalidLength));
        assert_eq!(Color3::from_hex("ff#000"), Err(HexColorError::InvalidDigit));
        assert_eq!(Color3::from_hex("0x00ff"), Err(HexColorError::InvalidDigit));
    }

    #[test]
    fn to_hex_uses_lowercase_and_rounds() {
        assert_eq!(Color3::from_rgb(0.0, 128.0, 128.0).to_hex(), "008080");
        assert_eq!(Color3::from_rgb(255.0, 0.0, 0.0).to_hex(), "ff0000");
        assert_eq!(Color3::from_rgb(236.0, 0.0, 140.0).to_hex(), "ec008c");
        assert_eq!(Color3::from_rgb(255.0, 128.0, 0.0).to_hex(), "ff8000");
    }

    #[test]
    fn to_hex_clamps_out_of_range_channels() {
        assert_eq!(Color3::new(2.0, 0.5, -1.0).to_hex(), "ff8000");
    }

    #[test]
    fn to_hex_round_trips_byte_colors() {
        for (r, g, b) in [(0_u8, 128_u8, 128_u8), (255, 255, 255), (18, 52, 86)] {
            let color = Color3::from_rgb(f32::from(r), f32::from(g), f32::from(b));
            assert_eq!(Color3::from_hex(&color.to_hex()).unwrap(), color);
        }
    }

    #[test]
    fn lerp_interpolates_and_extrapolates() {
        let white = Color3::new(1.0, 1.0, 1.0);
        let black = Color3::new(0.0, 0.0, 0.0);
        assert_color(white.lerp(black, 0.5), Color3::new(0.5, 0.5, 0.5));
        assert_color(white.lerp(black, 0.0), white);
        assert_color(white.lerp(black, 1.0), black);
        assert_color(white.lerp(black, 2.0), Color3::new(-1.0, -1.0, -1.0));
    }
}
