//! Content-reference parsing and canonicalisation, following
//! `docs/spec/assets.md` section 4.
//!
//! Parsing never touches the filesystem or the network. It produces a stable
//! canonical key used by the status map, the request queue, the decoded cache
//! and the manifest.

use std::path::PathBuf;

use crate::percent;

/// `rbxassetid` scheme name.
pub const SCHEME_ASSET_ID: &str = "rbxassetid";
/// `rbxasset` scheme name.
pub const SCHEME_ASSET: &str = "rbxasset";
/// `rbxlocal` scheme name.
pub const SCHEME_LOCAL: &str = "rbxlocal";
/// `file` scheme name.
pub const SCHEME_FILE: &str = "file";
/// `rbxthumb` scheme name.
pub const SCHEME_THUMBNAIL: &str = "rbxthumb";
/// `http` scheme name.
pub const SCHEME_HTTP: &str = "http";
/// `https` scheme name.
pub const SCHEME_HTTPS: &str = "https";

/// The thumbnail types accepted by `rbxthumb://` references.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThumbnailType {
    /// A single asset thumbnail.
    Asset,
    /// A full avatar thumbnail.
    Avatar,
    /// A bust (head and shoulders) avatar thumbnail.
    AvatarBust,
    /// A square avatar head-shot thumbnail.
    AvatarHeadShot,
    /// A badge icon.
    BadgeIcon,
    /// A bundle thumbnail.
    BundleThumbnail,
    /// A font-family sample, 1200 by 80.
    FontFamily,
    /// A game icon.
    GameIcon,
    /// A game pass icon.
    GamePass,
    /// A game thumbnail.
    GameThumbnail,
    /// A group icon.
    GroupIcon,
    /// A look thumbnail.
    Look,
    /// An outfit thumbnail.
    Outfit,
}

impl ThumbnailType {
    /// Every accepted thumbnail type, in specification order.
    pub const ALL: [Self; 13] = [
        Self::Asset,
        Self::Avatar,
        Self::AvatarBust,
        Self::AvatarHeadShot,
        Self::BadgeIcon,
        Self::BundleThumbnail,
        Self::FontFamily,
        Self::GameIcon,
        Self::GamePass,
        Self::GameThumbnail,
        Self::GroupIcon,
        Self::Look,
        Self::Outfit,
    ];

    /// The canonical (Pascal-case) type name used in keys and paths.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asset => "Asset",
            Self::Avatar => "Avatar",
            Self::AvatarBust => "AvatarBust",
            Self::AvatarHeadShot => "AvatarHeadShot",
            Self::BadgeIcon => "BadgeIcon",
            Self::BundleThumbnail => "BundleThumbnail",
            Self::FontFamily => "FontFamily",
            Self::GameIcon => "GameIcon",
            Self::GamePass => "GamePass",
            Self::GameThumbnail => "GameThumbnail",
            Self::GroupIcon => "GroupIcon",
            Self::Look => "Look",
            Self::Outfit => "Outfit",
        }
    }

    /// Parses a type name case-insensitively.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|candidate| candidate.as_str().eq_ignore_ascii_case(name))
    }

    /// The document-supported `(width, height)` pairs for this type.
    pub fn sizes(self) -> &'static [(u32, u32)] {
        match self {
            Self::Asset => &[(150, 150), (420, 420)],
            Self::Avatar => &[
                (48, 48),
                (60, 60),
                (100, 100),
                (150, 150),
                (180, 180),
                (352, 352),
                (420, 420),
                (720, 720),
            ],
            Self::AvatarBust => &[
                (50, 50),
                (60, 60),
                (75, 75),
                (100, 100),
                (150, 150),
                (180, 180),
                (352, 352),
                (420, 420),
            ],
            Self::AvatarHeadShot => &[
                (48, 48),
                (60, 60),
                (100, 100),
                (150, 150),
                (180, 180),
                (352, 352),
                (420, 420),
            ],
            Self::BadgeIcon => &[(150, 150)],
            Self::BundleThumbnail => &[(150, 150), (420, 420)],
            Self::FontFamily => &[(1200, 80)],
            Self::GameIcon => &[(50, 50), (150, 150)],
            Self::GamePass => &[(150, 150)],
            Self::GameThumbnail => &[(256, 144), (384, 216), (480, 270), (576, 324), (768, 432)],
            Self::GroupIcon => &[(150, 150), (420, 420)],
            Self::Look => &[
                (150, 150),
                (150, 200),
                (150, 225),
                (180, 180),
                (250, 250),
                (300, 450),
                (352, 352),
                (420, 420),
                (720, 720),
            ],
            Self::Outfit => &[(150, 150), (420, 420)],
        }
    }

    /// Whether `width` by `height` is one of the documented size pairs.
    pub fn supports_size(self, width: u32, height: u32) -> bool {
        self.sizes().contains(&(width, height))
    }
}

/// A parsed `rbxthumb://` reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThumbnailRef {
    /// The thumbnail type.
    pub thumbnail_type: ThumbnailType,
    /// The asset or user id as normalised decimal digits.
    pub id: String,
    /// Requested width in pixels.
    pub width: u32,
    /// Requested height in pixels.
    pub height: u32,
}

impl ThumbnailRef {
    /// The canonical key, always in `type`, `id`, `w`, `h` order.
    pub fn canonical_key(&self) -> String {
        format!(
            "rbxthumb://type={}&id={}&w={}&h={}",
            self.thumbnail_type.as_str(),
            self.id,
            self.width,
            self.height
        )
    }

    /// The file stem, `<id>_<w>x<h>`, used by the thumbnail fallback tree.
    pub fn file_stem(&self) -> String {
        format!("{}_{}x{}", self.id, self.width, self.height)
    }
}

/// Why a reference could not be canonicalised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InvalidReason {
    /// No `://` separator was present.
    NoScheme,
    /// The scheme is not a syntactically valid URI scheme.
    BadScheme,
    /// The `rbxassetid` payload was empty.
    EmptyAssetId,
    /// The `rbxassetid` payload was not decimal digits.
    NonDecimalAssetId,
    /// The path became empty after normalisation.
    EmptyPath,
    /// A `..` segment escaped its root.
    PathEscapesRoot,
    /// A `file://` path was not absolute.
    NotAbsolute,
    /// A `%` was not followed by two hexadecimal digits.
    MalformedEscape,
    /// A percent-decoded path was not valid UTF-8.
    InvalidUtf8,
    /// A raw ASCII space was present.
    RawSpace,
    /// An ASCII control character was present.
    ControlCharacter,
    /// A NUL byte was present.
    Nul,
    /// The `rbxthumb` query was missing or malformed.
    BadThumbnail,
    /// An `http` or `https` URL had no authority.
    MissingAuthority,
}

impl InvalidReason {
    /// A short stable category used in failure reasons.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoScheme => "no_scheme",
            Self::BadScheme => "bad_scheme",
            Self::EmptyAssetId => "empty_asset_id",
            Self::NonDecimalAssetId => "non_decimal_asset_id",
            Self::EmptyPath => "empty_path",
            Self::PathEscapesRoot => "path_escapes_root",
            Self::NotAbsolute => "not_absolute",
            Self::MalformedEscape => "malformed_escape",
            Self::InvalidUtf8 => "invalid_utf8",
            Self::RawSpace => "raw_space",
            Self::ControlCharacter => "control_character",
            Self::Nul => "nul",
            Self::BadThumbnail => "bad_thumbnail",
            Self::MissingAuthority => "missing_authority",
        }
    }
}

/// The scheme-specific meaning of a parsed reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentSource {
    /// The empty reference.
    Empty,
    /// A reference that failed canonicalisation.
    Invalid(InvalidReason),
    /// A syntactically valid scheme rustblox does not support.
    UnsupportedScheme,
    /// `rbxassetid://<digits>`.
    AssetId(String),
    /// A normalised path relative to `<content>/rbxasset/`.
    AssetPath(String),
    /// A normalised path relative to the project root.
    LocalPath(String),
    /// An absolute local path.
    FilePath(PathBuf),
    /// A `rbxthumb://` reference.
    Thumbnail(ThumbnailRef),
    /// An `http` or `https` URL used as a manifest key.
    RemoteUrl(String),
}

impl ContentSource {
    /// The canonical scheme name for this source, when it has one.
    pub fn scheme(&self) -> Option<&'static str> {
        match self {
            Self::Empty => None,
            Self::Invalid(_) => None,
            Self::UnsupportedScheme => None,
            Self::AssetId(_) => Some(SCHEME_ASSET_ID),
            Self::AssetPath(_) => Some(SCHEME_ASSET),
            Self::LocalPath(_) => Some(SCHEME_LOCAL),
            Self::FilePath(_) => Some(SCHEME_FILE),
            Self::Thumbnail(_) => Some(SCHEME_THUMBNAIL),
            Self::RemoteUrl(url) => {
                if url.starts_with("https://") {
                    Some(SCHEME_HTTPS)
                } else {
                    Some(SCHEME_HTTP)
                }
            }
        }
    }
}

/// A parsed content reference and its canonical key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentRef {
    raw: String,
    key: Option<String>,
    source: ContentSource,
}

impl ContentRef {
    /// The empty reference.
    pub fn empty() -> Self {
        Self {
            raw: String::new(),
            key: None,
            source: ContentSource::Empty,
        }
    }

    /// Parses and canonicalises `input` as described in spec section 4.2.
    pub fn parse(input: &str) -> Self {
        let raw = input.trim_matches([' ', '\t', '\r', '\n']);
        if raw.is_empty() {
            return Self::empty();
        }
        let Some(separator) = raw.find("://") else {
            return Self::invalid(raw, InvalidReason::NoScheme);
        };
        let scheme_text = &raw[..separator];
        if !valid_scheme(scheme_text) {
            return Self::invalid(raw, InvalidReason::BadScheme);
        }
        if raw.bytes().any(|byte| byte == 0) {
            return Self::invalid(raw, InvalidReason::Nul);
        }
        if raw.chars().any(|character| character.is_ascii_control()) {
            return Self::invalid(raw, InvalidReason::ControlCharacter);
        }
        if raw.contains(' ') {
            return Self::invalid(raw, InvalidReason::RawSpace);
        }
        let scheme = scheme_text.to_ascii_lowercase();
        let rest = &raw[separator + 3..];
        match scheme.as_str() {
            SCHEME_ASSET_ID => match parse_asset_id(rest) {
                Ok(id) => {
                    let key = format!("{SCHEME_ASSET_ID}://{id}");
                    Self::valid(raw, key, ContentSource::AssetId(id))
                }
                Err(reason) => Self::invalid(raw, reason),
            },
            SCHEME_ASSET | SCHEME_LOCAL => match percent::decode(rest) {
                Ok(decoded) => match normalise_relative(&decoded) {
                    Ok(path) => {
                        let key = format!("{scheme}://{path}");
                        let source = if scheme == SCHEME_ASSET {
                            ContentSource::AssetPath(path)
                        } else {
                            ContentSource::LocalPath(path)
                        };
                        Self::valid(raw, key, source)
                    }
                    Err(reason) => Self::invalid(raw, reason),
                },
                Err(error) => Self::invalid(raw, percent_reason(error)),
            },
            SCHEME_FILE => match percent::decode(rest) {
                Ok(decoded) => match normalise_file(&decoded) {
                    Ok((path, key)) => Self::valid(raw, key, ContentSource::FilePath(path)),
                    Err(reason) => Self::invalid(raw, reason),
                },
                Err(error) => Self::invalid(raw, percent_reason(error)),
            },
            SCHEME_THUMBNAIL => match parse_thumbnail(rest) {
                Ok(thumbnail) => {
                    let key = thumbnail.canonical_key();
                    Self::valid(raw, key, ContentSource::Thumbnail(thumbnail))
                }
                Err(reason) => Self::invalid(raw, reason),
            },
            SCHEME_HTTP | SCHEME_HTTPS => match parse_remote(rest) {
                Ok(remote) => {
                    let key = format!("{scheme}://{remote}");
                    let source = ContentSource::RemoteUrl(key.clone());
                    Self::valid(raw, key, source)
                }
                Err(reason) => Self::invalid(raw, reason),
            },
            _ => Self {
                raw: raw.to_owned(),
                key: Some(format!("{scheme}://{rest}")),
                source: ContentSource::UnsupportedScheme,
            },
        }
    }

    fn valid(raw: &str, key: String, source: ContentSource) -> Self {
        Self {
            raw: raw.to_owned(),
            key: Some(key),
            source,
        }
    }

    fn invalid(raw: &str, reason: InvalidReason) -> Self {
        Self {
            raw: raw.to_owned(),
            key: Some(raw.to_owned()),
            source: ContentSource::Invalid(reason),
        }
    }

    /// The trimmed original string, before canonicalisation.
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// The canonical key, or `None` for the empty reference.
    ///
    /// Invalid references use the trimmed original string and unsupported
    /// schemes use `<lowercase scheme>://<rest>`.
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// The scheme-specific source.
    pub fn source(&self) -> &ContentSource {
        &self.source
    }

    /// Whether this is the empty reference, which creates no request.
    pub fn is_empty(&self) -> bool {
        matches!(self.source, ContentSource::Empty)
    }

    /// Whether canonicalisation rejected the reference.
    pub fn is_invalid(&self) -> bool {
        matches!(self.source, ContentSource::Invalid(_))
    }

    /// Whether the reference uses a valid but unsupported scheme.
    pub fn is_unsupported(&self) -> bool {
        matches!(self.source, ContentSource::UnsupportedScheme)
    }

    /// The thumbnail details, when this is an `rbxthumb` reference.
    pub fn thumbnail(&self) -> Option<&ThumbnailRef> {
        match &self.source {
            ContentSource::Thumbnail(thumbnail) => Some(thumbnail),
            _ => None,
        }
    }
}

fn valid_scheme(scheme: &str) -> bool {
    let mut characters = scheme.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
        })
}

fn percent_reason(error: percent::PercentError) -> InvalidReason {
    match error {
        percent::PercentError::MalformedEscape => InvalidReason::MalformedEscape,
        percent::PercentError::InvalidUtf8 => InvalidReason::InvalidUtf8,
        percent::PercentError::Nul => InvalidReason::Nul,
    }
}

fn parse_asset_id(rest: &str) -> Result<String, InvalidReason> {
    if rest.is_empty() {
        return Err(InvalidReason::EmptyAssetId);
    }
    if !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(InvalidReason::NonDecimalAssetId);
    }
    Ok(normalise_digits(rest))
}

fn normalise_digits(digits: &str) -> String {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn normalise_relative(path: &str) -> Result<String, InvalidReason> {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err(InvalidReason::PathEscapesRoot);
                }
            }
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        return Err(InvalidReason::EmptyPath);
    }
    Ok(segments.join("/"))
}

#[cfg(not(windows))]
fn normalise_file(path: &str) -> Result<(PathBuf, String), InvalidReason> {
    if !path.starts_with('/') {
        return Err(InvalidReason::NotAbsolute);
    }
    let segments = normalise_absolute(path)?;
    let mut file_path = PathBuf::from("/");
    for segment in &segments {
        file_path.push(segment);
    }
    let key = format!("file:///{}", segments.join("/"));
    Ok((file_path, key))
}

#[cfg(windows)]
fn normalise_file(path: &str) -> Result<(PathBuf, String), InvalidReason> {
    if !path.starts_with('/') {
        return Err(InvalidReason::NotAbsolute);
    }
    let trimmed = path.trim_start_matches(['/', '\\']);
    let mut segments = Vec::new();
    let mut remainder = trimmed;
    let mut drive = None;
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive_text = &trimmed[..2];
        drive = Some(drive_text.to_owned());
        remainder = &trimmed[2..];
    }
    for segment in remainder.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err(InvalidReason::PathEscapesRoot);
                }
            }
            other => segments.push(other.to_owned()),
        }
    }
    if segments.is_empty() {
        return Err(InvalidReason::EmptyPath);
    }
    let mut file_path = PathBuf::new();
    let mut key_segments = Vec::new();
    if let Some(drive) = &drive {
        file_path.push(format!("{drive}\\"));
        key_segments.push(drive.clone());
    } else {
        file_path.push("\\");
    }
    for segment in &segments {
        file_path.push(segment);
        key_segments.push(segment.clone());
    }
    let key = format!("file:///{}", key_segments.join("/"));
    Ok((file_path, key))
}

fn normalise_absolute(path: &str) -> Result<Vec<String>, InvalidReason> {
    let mut segments: Vec<String> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err(InvalidReason::PathEscapesRoot);
                }
            }
            other => segments.push(other.to_owned()),
        }
    }
    if segments.is_empty() {
        return Err(InvalidReason::EmptyPath);
    }
    Ok(segments)
}

fn parse_thumbnail(rest: &str) -> Result<ThumbnailRef, InvalidReason> {
    let mut thumbnail_type = None;
    let mut id = None;
    let mut width = None;
    let mut height = None;
    for item in rest.split('&') {
        let Some((key, value)) = item.split_once('=') else {
            continue;
        };
        let key = percent::decode(key).map_err(percent_reason)?;
        let value = percent::decode(value).map_err(percent_reason)?;
        match key.as_str() {
            "type" => {
                thumbnail_type =
                    Some(ThumbnailType::parse(&value).ok_or(InvalidReason::BadThumbnail)?);
            }
            "id" => {
                if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(InvalidReason::BadThumbnail);
                }
                id = Some(normalise_digits(&value));
            }
            "w" => width = Some(parse_dimension(&value)?),
            "h" => height = Some(parse_dimension(&value)?),
            _ => {}
        }
    }
    let thumbnail_type = thumbnail_type.ok_or(InvalidReason::BadThumbnail)?;
    let id = id.ok_or(InvalidReason::BadThumbnail)?;
    let width = width.ok_or(InvalidReason::BadThumbnail)?;
    let height = height.ok_or(InvalidReason::BadThumbnail)?;
    if !thumbnail_type.supports_size(width, height) {
        return Err(InvalidReason::BadThumbnail);
    }
    Ok(ThumbnailRef {
        thumbnail_type,
        id,
        width,
        height,
    })
}

fn parse_dimension(value: &str) -> Result<u32, InvalidReason> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(InvalidReason::BadThumbnail);
    }
    let parsed = value
        .parse::<u32>()
        .map_err(|_| InvalidReason::BadThumbnail)?;
    if parsed == 0 {
        return Err(InvalidReason::BadThumbnail);
    }
    Ok(parsed)
}

fn parse_remote(rest: &str) -> Result<String, InvalidReason> {
    let without_fragment = match rest.find('#') {
        Some(index) => &rest[..index],
        None => rest,
    };
    percent::validate(without_fragment).map_err(percent_reason)?;
    let authority_end = without_fragment
        .find(['/', '?'])
        .unwrap_or(without_fragment.len());
    if authority_end == 0 {
        return Err(InvalidReason::MissingAuthority);
    }
    Ok(without_fragment.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(input: &str) -> Option<String> {
        ContentRef::parse(input).key().map(str::to_owned)
    }

    fn invalid(input: &str) -> bool {
        ContentRef::parse(input).is_invalid()
    }

    #[test]
    fn empty_references_have_no_key() {
        assert_eq!(key(""), None);
        assert_eq!(key("   "), None);
        assert!(ContentRef::parse("").is_empty());
    }

    #[test]
    fn asset_ids_are_normalised() {
        assert_eq!(key("rbxassetid://123").unwrap(), "rbxassetid://123");
        assert_eq!(key("  RBXASSETID://000123  ").unwrap(), "rbxassetid://123");
        assert_eq!(key("rbxassetid://0").unwrap(), "rbxassetid://0");
        assert_eq!(key("rbxassetid://0000").unwrap(), "rbxassetid://0");
        assert!(invalid("rbxassetid://12a"));
        assert!(invalid("rbxassetid://123/"));
        assert!(invalid("rbxassetid://"));
        assert!(invalid("rbxassetid://12?x=1"));
        assert_eq!(key("rbxassetid://12a").unwrap(), "rbxassetid://12a");
    }

    #[test]
    fn asset_paths_are_normalised() {
        assert_eq!(
            key("rbxasset://textures/face.png").unwrap(),
            "rbxasset://textures/face.png"
        );
        assert_eq!(
            key("rbxasset://textures/../textures/face.png").unwrap(),
            "rbxasset://textures/face.png"
        );
        assert!(invalid("rbxasset://../face.png"));
        assert_eq!(
            key("rbxasset://textures/a%20b.png").unwrap(),
            "rbxasset://textures/a b.png"
        );
        assert_eq!(
            key("rbxlocal://models/../models/crate.glb").unwrap(),
            "rbxlocal://models/crate.glb"
        );
        assert!(invalid("rbxlocal://../../etc/passwd"));
        assert!(invalid("rbxasset://"));
        assert_eq!(
            key("rbxasset:///textures/face.PNG").unwrap(),
            "rbxasset://textures/face.PNG"
        );
    }

    #[test]
    fn file_paths_are_absolute_and_normalised() {
        assert_eq!(key("file:///tmp/a.png").unwrap(), "file:///tmp/a.png");
        assert!(invalid("file://relative.png"));
        assert!(invalid("file://host/path.png"));
        assert_eq!(key("file:///tmp/a%20b.png").unwrap(), "file:///tmp/a b.png");
        assert_eq!(key("file:///tmp/x/../a.png").unwrap(), "file:///tmp/a.png");
        assert!(invalid("file:///../a.png"));
        assert_eq!(
            ContentRef::parse("file:///tmp/a.png").source(),
            &ContentSource::FilePath(PathBuf::from("/tmp/a.png"))
        );
    }

    #[test]
    fn remote_urls_keep_everything_but_the_fragment() {
        assert_eq!(
            key("https://example.invalid/a.png").unwrap(),
            "https://example.invalid/a.png"
        );
        assert_eq!(
            key("https://example.invalid/a.png#frag").unwrap(),
            "https://example.invalid/a.png"
        );
        assert_eq!(
            key("HTTP://Example.Invalid/A%2fB").unwrap(),
            "http://Example.Invalid/A%2fB"
        );
        assert!(invalid("http://example.invalid/a b.png"));
        assert!(invalid("https:///a.png"));
        assert!(invalid("https://%zz/a.png"));
    }

    #[test]
    fn thumbnails_are_canonicalised_and_checked() {
        let expected = "rbxthumb://type=Asset&id=24813339&w=150&h=150";
        assert_eq!(
            key("rbxthumb://type=Asset&id=24813339&w=150&h=150").unwrap(),
            expected
        );
        assert_eq!(
            key("rbxthumb://h=150&w=150&id=24813339&type=asset").unwrap(),
            expected
        );
        assert_eq!(
            key("rbxthumb://type=asset&id=0001&w=150&h=150").unwrap(),
            "rbxthumb://type=Asset&id=1&w=150&h=150"
        );
        assert!(invalid("rbxthumb://type=Asset&id=1&w=150&h=200"));
        assert!(invalid("rbxthumb://type=Nope&id=1&w=150&h=150"));
        assert!(invalid("rbxthumb://type=Asset&id=1&w=0&h=0"));
        assert!(invalid("rbxthumb://type=Asset&id=x&w=150&h=150"));
        assert!(invalid("rbxthumb://type=Asset&id=1&w=150"));
        assert!(invalid("rbxthumb://"));
    }

    #[test]
    fn unsupported_schemes_keep_a_stable_key() {
        assert_eq!(key("rbxhttp://Thumbs/x").unwrap(), "rbxhttp://Thumbs/x");
        assert_eq!(key("rbxtemp://1").unwrap(), "rbxtemp://1");
        assert_eq!(
            key("rbxgameasset://Images/Potion").unwrap(),
            "rbxgameasset://Images/Potion"
        );
        assert_eq!(key("asset://pixel").unwrap(), "asset://pixel");
        assert!(ContentRef::parse("RBXHTTP://X").is_unsupported());
        assert_eq!(key("RBXHTTP://X").unwrap(), "rbxhttp://X");
    }

    #[test]
    fn references_without_a_scheme_are_invalid() {
        assert!(invalid("images/a.png"));
        assert!(invalid("asset:pixel"));
        assert_eq!(key("images/a.png").unwrap(), "images/a.png");
    }

    #[test]
    fn rejects_control_characters_and_spaces() {
        assert!(invalid("http://example.invalid/a b.png"));
        assert!(invalid("rbxasset://a\tb.png"));
        assert!(invalid("rbxasset://a\u{0}b.png"));
        assert!(invalid("rbxasset://a%00b.png"));
        assert!(invalid("rbxasset://a%2.png"));
        assert!(invalid("rbxasset://a%FF.png"));
    }
}
