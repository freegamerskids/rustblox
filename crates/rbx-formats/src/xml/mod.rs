//! XML place and model documents (`.rbxlx`, `.rbxmx`).
//!
//! [`read`] parses version 4 of the XML container into a [`Tree`]; [`write()`] serialises a [`Tree`]
//! back to XML. The reader never resolves DTDs or external entities, and it reports malformed
//! values through [`XmlError`] instead of panicking.
//!
//! The reader has a descriptor-first mode and a tag-fallback mode. With no [`PropertyTypes`]
//! provider it decodes every property from its element tag, which keeps unknown classes loadable
//! but cannot tell apart pairs like `Part.BrickColor` ([`rbx_variant::Variant::BrickColor`]) and an ordinary
//! `int` ([`rbx_variant::Variant::Int32`]). Pass a provider to [`XmlReader::with_property_types`] once the
//! reflection database is available.

mod read;
mod write;

use std::fmt;
use std::io;

use crate::Tree;
use read::parse_document;
use write::write_document;

/// Parses an XML place or model document.
///
/// The input may be a `&str`, a `String`, a `&[u8]` or a `Vec<u8>`. It must be UTF-8; an optional
/// byte-order mark and XML declaration are accepted. Non-UTF-8 input, malformed XML and malformed
/// property values all produce an [`XmlError`].
///
/// The returned tree is decoded by element tag. Use [`XmlReader::with_property_types`] to enable
/// descriptor-first decoding.
pub fn read(input: impl AsRef<[u8]>) -> Result<Tree, XmlError> {
    XmlReader::new().read(input)
}

/// Parses an XML document, also returning the non-fatal diagnostics the reader emitted.
///
/// See [`read`] for the accepted input and [`Diagnostic`] for what a diagnostic reports.
pub fn read_with_diagnostics(input: impl AsRef<[u8]>) -> Result<(Tree, Vec<Diagnostic>), XmlError> {
    XmlReader::new().read_with_diagnostics(input)
}

/// Serialises a tree as a version 4 XML document.
///
/// Output is deterministic: items follow the tree's root and child order, metadata and properties
/// are sorted by key, and shared strings are collected and emitted after the items. The writer
/// never emits self-closing tags, writes a trailing newline and does not write an XML declaration.
///
/// # Errors
///
/// Fails with [`XmlError::InvalidTree`] when a root or child reference names no item, when the
/// same item is reachable twice, or when nesting is deeper than the writer supports. Fails with
/// [`XmlError::UnsupportedValue`] for value types that have no XML encoding in the format, and
/// with [`XmlError::UnrepresentableCharacter`] when a string cannot be represented in XML 1.0.
pub fn write(tree: &Tree, output: &mut impl io::Write) -> Result<(), XmlError> {
    write_document(tree, output)
}

/// A reader configured with limits and an optional property-type provider.
///
/// ```
/// # use rbx_formats::xml::{XmlReader, XmlReadOptions};
/// let tree = XmlReader::new()
///     .with_options(XmlReadOptions {
///         max_depth: 64,
///         ..XmlReadOptions::default()
///     })
///     .read("<roblox version=\"4\"></roblox>")
///     .unwrap();
/// assert!(tree.items.is_empty());
/// ```
#[derive(Clone)]
pub struct XmlReader<'types> {
    options: XmlReadOptions,
    property_types: &'types dyn PropertyTypes,
}

impl fmt::Debug for XmlReader<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("XmlReader")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl Default for XmlReader<'static> {
    fn default() -> Self {
        Self::new()
    }
}

impl XmlReader<'static> {
    /// Creates a reader with default limits and tag-fallback decoding.
    pub fn new() -> Self {
        Self {
            options: XmlReadOptions::default(),
            property_types: &NoPropertyTypes,
        }
    }
}

impl<'types> XmlReader<'types> {
    /// Replaces the reader limits.
    pub fn with_options(mut self, options: XmlReadOptions) -> Self {
        self.options = options;
        self
    }

    /// Supplies a provider that knows which classes and properties exist.
    ///
    /// When the provider knows a class, its answer is authoritative: unknown properties are
    /// skipped and known properties are decoded by the descriptor's type, ignoring the element
    /// tag. When it does not know the class, decoding falls back to the element tag.
    pub fn with_property_types<'next>(
        self,
        property_types: &'next dyn PropertyTypes,
    ) -> XmlReader<'next> {
        XmlReader {
            options: self.options,
            property_types,
        }
    }

    /// Parses a document, discarding diagnostics. See [`read`].
    pub fn read(&self, input: impl AsRef<[u8]>) -> Result<Tree, XmlError> {
        self.read_with_diagnostics(input).map(|(tree, _)| tree)
    }

    /// Parses a document and returns collected diagnostics. See [`read_with_diagnostics`].
    pub fn read_with_diagnostics(
        &self,
        input: impl AsRef<[u8]>,
    ) -> Result<(Tree, Vec<Diagnostic>), XmlError> {
        parse_document(input.as_ref(), self.options, self.property_types)
    }
}

/// Limits applied to an untrusted document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XmlReadOptions {
    /// Maximum element nesting depth. Deeper documents are rejected.
    pub max_depth: usize,
    /// Maximum number of start and empty elements in the document.
    pub max_elements: usize,
    /// Maximum decoded size, in bytes, of one Base64 value.
    pub max_base64_bytes: usize,
}

impl Default for XmlReadOptions {
    fn default() -> Self {
        Self {
            max_depth: 1024,
            max_elements: 4_000_000,
            max_base64_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Answers whether a class exists and, if so, the serialized type of its properties.
///
/// Implementations are expected to describe only serializable properties: returning `None` for a
/// property the class knows but does not serialize makes the reader skip it with a diagnostic.
/// This is the integration point for the reflection database; the XML format itself does not
/// depend on `rbx-reflection`.
pub trait PropertyTypes {
    /// Returns whether `class` is known to the metadata database.
    fn knows_class(&self, class: &str) -> bool;

    /// Returns the serialized type of `property` on `class`, or `None` when the class has no such
    /// serializable property.
    fn property_type(&self, class: &str, property: &str) -> Option<PropertyType>;
}

/// A [`PropertyTypes`] provider that knows no classes, forcing tag-fallback decoding.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPropertyTypes;

impl PropertyTypes for NoPropertyTypes {
    fn knows_class(&self, _class: &str) -> bool {
        false
    }

    fn property_type(&self, _class: &str, _property: &str) -> Option<PropertyType> {
        None
    }
}

/// A property type as it appears in reflection metadata and the XML wire format.
///
/// The variant names are engine type names; use [`PropertyType::canonical_tag`] for the element
/// tag a writer emits and [`PropertyType::from_tag`] for the reader's fallback mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PropertyType {
    /// Boolean.
    Bool,
    /// Signed 32-bit integer.
    Int32,
    /// Signed 64-bit integer.
    Int64,
    /// 32-bit float.
    Float32,
    /// 64-bit float.
    Float64,
    /// Text string.
    String,
    /// Script source text.
    ProtectedString,
    /// Enum item numeric value.
    Enum,
    /// Palette colour number.
    BrickColor,
    /// Opaque Base64 bytes.
    BinaryString,
    /// Key into the file's shared-string table.
    SharedString,
    /// Key into the file's shared-string table, with the engine's `NetAssetRef` type.
    NetAssetRef,
    /// Legacy content URI.
    ContentId,
    /// Content: none, URI or object reference.
    Content,
    /// Instance reference.
    Ref,
    /// Two floats.
    Vector2,
    /// Three floats.
    Vector3,
    /// Two signed 16-bit integers.
    Vector2int16,
    /// Three signed 16-bit integers.
    Vector3int16,
    /// Position and row-major rotation.
    CFrame,
    /// Three floats.
    Color3,
    /// Packed `0xFFRRGGBB` colour.
    Color3uint8,
    /// Two floats.
    NumberRange,
    /// Number keypoints.
    NumberSequence,
    /// Colour keypoints.
    ColorSequence,
    /// Scale and offset.
    UDim,
    /// Two scales and two offsets.
    UDim2,
    /// Two 2D vectors.
    Rect,
    /// Origin and direction.
    Ray,
    /// Three-bit axis set.
    Axes,
    /// Six-bit face set.
    Faces,
    /// Font family, weight, style and optional cached face.
    Font,
    /// Custom physical material values.
    PhysicalProperties,
    /// Saved identity.
    UniqueId,
    /// Script capability bitset.
    SecurityCapabilities,
    /// Optional coordinate frame.
    OptionalCFrame,
    /// Key-to-bytes asset map.
    AssetContentMap,
}

impl PropertyType {
    /// The element tag this project writes for the type.
    pub const fn canonical_tag(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Int32 => "int",
            Self::Int64 => "int64",
            Self::Float32 => "float",
            Self::Float64 => "double",
            Self::String => "string",
            Self::ProtectedString => "ProtectedString",
            Self::Enum => "token",
            Self::BrickColor => "int",
            Self::BinaryString => "BinaryString",
            Self::SharedString => "SharedString",
            Self::NetAssetRef => "NetAssetRef",
            Self::ContentId => "ContentId",
            Self::Content => "Content",
            Self::Ref => "Ref",
            Self::Vector2 => "Vector2",
            Self::Vector3 => "Vector3",
            Self::Vector2int16 => "Vector2int16",
            Self::Vector3int16 => "Vector3int16",
            Self::CFrame => "CoordinateFrame",
            Self::Color3 => "Color3",
            Self::Color3uint8 => "Color3uint8",
            Self::NumberRange => "NumberRange",
            Self::NumberSequence => "NumberSequence",
            Self::ColorSequence => "ColorSequence",
            Self::UDim => "UDim",
            Self::UDim2 => "UDim2",
            Self::Rect => "Rect2D",
            Self::Ray => "Ray",
            Self::Axes => "Axes",
            Self::Faces => "Faces",
            Self::Font => "Font",
            Self::PhysicalProperties => "PhysicalProperties",
            Self::UniqueId => "UniqueId",
            Self::SecurityCapabilities => "SecurityCapabilities",
            Self::OptionalCFrame => "OptionalCoordinateFrame",
            Self::AssetContentMap => "AssetContentMap",
        }
    }

    /// Maps an element tag to the type used when no descriptor is available.
    ///
    /// Returns `None` for tags that are not part of the documented wire format. The mapping is
    /// case-sensitive, and `int` maps to [`PropertyType::Int32`] because a bare `int` element can
    /// only be a 32-bit integer without a descriptor.
    pub fn from_tag(tag: &str) -> Option<Self> {
        Some(match tag {
            "bool" => Self::Bool,
            "int" => Self::Int32,
            "int64" => Self::Int64,
            "float" => Self::Float32,
            "double" => Self::Float64,
            "string" => Self::String,
            "ProtectedString" => Self::ProtectedString,
            "token" => Self::Enum,
            "BrickColor" => Self::BrickColor,
            "BinaryString" => Self::BinaryString,
            "SharedString" => Self::SharedString,
            "NetAssetRef" => Self::NetAssetRef,
            "ContentId" => Self::ContentId,
            "Content" => Self::Content,
            "Ref" => Self::Ref,
            "Vector2" => Self::Vector2,
            "Vector3" => Self::Vector3,
            "Vector2int16" => Self::Vector2int16,
            "Vector3int16" => Self::Vector3int16,
            "CoordinateFrame" => Self::CFrame,
            "Color3" => Self::Color3,
            "Color3uint8" => Self::Color3uint8,
            "NumberRange" => Self::NumberRange,
            "NumberSequence" => Self::NumberSequence,
            "ColorSequence" => Self::ColorSequence,
            "UDim" => Self::UDim,
            "UDim2" => Self::UDim2,
            "Rect2D" => Self::Rect,
            "Ray" => Self::Ray,
            "Axes" => Self::Axes,
            "Faces" => Self::Faces,
            "Font" => Self::Font,
            "PhysicalProperties" => Self::PhysicalProperties,
            "UniqueId" => Self::UniqueId,
            "SecurityCapabilities" => Self::SecurityCapabilities,
            "OptionalCoordinateFrame" => Self::OptionalCFrame,
            "AssetContentMap" => Self::AssetContentMap,
            _ => return None,
        })
    }
}

pub(crate) fn is_xml_character(character: char) -> bool {
    matches!(
        character,
        '\u{9}'
            | '\u{A}'
            | '\u{D}'
            | '\u{20}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}'
    )
}

/// A byte offset resolved to a 1-based line and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    /// 1-based line number.
    pub line: u64,
    /// 1-based column, counted in Unicode scalar values.
    pub column: u64,
}

impl fmt::Display for Position {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "line {}, column {}", self.line, self.column)
    }
}

/// A non-fatal report about a construct the reader skipped or tolerated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Where the construct started.
    pub position: Position,
    /// What was skipped or assumed, naming the element or property.
    pub message: String,
}

/// Why an XML document could not be read, or a tree could not be written.
#[derive(Debug)]
#[non_exhaustive]
pub enum XmlError {
    /// The output could not be written.
    Io(io::Error),
    /// The input is not valid UTF-8.
    NotUtf8 {
        /// Where the first invalid byte appeared.
        position: Position,
    },
    /// The input contains a character XML 1.0 does not allow.
    IllegalCharacter {
        /// The offending character.
        character: char,
        /// Where it appeared.
        position: Position,
    },
    /// The document contains a DTD. DTDs and external entities are rejected.
    DtdRejected {
        /// Where the DTD started.
        position: Position,
    },
    /// The XML is not well-formed.
    MalformedXml {
        /// Parser message.
        message: String,
        /// Where the parser stopped.
        position: Position,
    },
    /// The document's root element is not `roblox`.
    WrongRoot {
        /// The root element's local name.
        found: String,
        /// Where the root element started.
        position: Position,
    },
    /// The root element has no `version` attribute, or its value is not `4`.
    UnsupportedVersion {
        /// The value that was present, if any.
        value: Option<String>,
        /// Where the root element started.
        position: Position,
    },
    /// A required attribute is missing.
    MissingAttribute {
        /// Element local name.
        element: String,
        /// Attribute local name.
        attribute: &'static str,
        /// Where the element started.
        position: Position,
    },
    /// An attribute value could not be decoded.
    InvalidAttribute {
        /// Element local name.
        element: String,
        /// Attribute local name, when known.
        attribute: String,
        /// Decoder message.
        message: String,
        /// Where the element started.
        position: Position,
    },
    /// More than one root element follows the document element.
    MultipleRoots {
        /// Where the extra root element started.
        position: Position,
    },
    /// Element nesting exceeds [`XmlReadOptions::max_depth`].
    DepthLimit {
        /// The configured limit.
        limit: usize,
        /// Where the limit was exceeded.
        position: Position,
    },
    /// The document holds more than [`XmlReadOptions::max_elements`] elements.
    ElementLimit {
        /// The configured limit.
        limit: usize,
        /// Where the limit was exceeded.
        position: Position,
    },
    /// Two items share a referent.
    DuplicateReferent {
        /// The repeated referent.
        referent: String,
        /// Where the second item started.
        position: Position,
    },
    /// An item uses the reserved referent `null`.
    ReservedReferent {
        /// Where the item started.
        position: Position,
    },
    /// An item has no `class` attribute.
    MissingClass {
        /// Where the item started.
        position: Position,
    },
    /// A reference names no item in the document.
    DanglingReference {
        /// The missing referent.
        referent: String,
        /// Where the reference appeared.
        position: Position,
    },
    /// A property appears twice in one `Properties` element.
    DuplicateProperty {
        /// The repeated property name.
        name: String,
        /// Where the second property started.
        position: Position,
    },
    /// An `Item` has more than one `Properties` child.
    DuplicateProperties {
        /// Where the second `Properties` element started.
        position: Position,
    },
    /// More than one `SharedStrings` section is present.
    DuplicateSharedStrings {
        /// Where the second section started.
        position: Position,
    },
    /// A shared-string definition repeats a key.
    DuplicateSharedString {
        /// The repeated key.
        key: String,
        /// Where the second definition started.
        position: Position,
    },
    /// A shared-string property names no definition.
    UndefinedSharedString {
        /// The key used by the property.
        key: String,
        /// Where the property appeared.
        position: Position,
    },
    /// A `Meta` element repeats a name.
    DuplicateMetadata {
        /// The repeated metadata name.
        name: String,
        /// Where the second element started.
        position: Position,
    },
    /// A shared-string definition is malformed.
    InvalidSharedString {
        /// Decoder message.
        message: String,
        /// Where the definition started.
        position: Position,
    },
    /// Text appears where only child elements are allowed.
    UnexpectedText {
        /// The containing element's local name.
        element: String,
        /// Where the text started.
        position: Position,
    },
    /// An unknown child element appears where the format requires a fixed shape.
    UnexpectedElement {
        /// The containing element's local name.
        element: String,
        /// The child's local name.
        child: String,
        /// Where the child started.
        position: Position,
    },
    /// An `Item` element appears inside `Properties`.
    ItemInProperties {
        /// Where the `Item` started.
        position: Position,
    },
    /// A property value does not match its type's required shape.
    InvalidProperty {
        /// Property name.
        property: String,
        /// Element tag.
        tag: String,
        /// What is wrong with the value.
        message: String,
        /// Where the property element started.
        position: Position,
    },
    /// A value cannot be represented by the shared [`rbx_variant::Variant`] contract.
    UnsupportedValue {
        /// Property name.
        property: String,
        /// What cannot be represented.
        detail: String,
    },
    /// A tree passed to the writer is internally inconsistent.
    InvalidTree {
        /// What is inconsistent.
        message: String,
    },
    /// XML 1.0 cannot represent a character that appears in an output value.
    UnrepresentableCharacter {
        /// Property or attribute being written.
        context: String,
        /// The offending character.
        character: char,
    },
}

impl fmt::Display for XmlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::NotUtf8 { position } => write!(formatter, "input is not UTF-8 at {position}"),
            Self::IllegalCharacter {
                character,
                position,
            } => write!(
                formatter,
                "character U+{:04X} is not allowed in XML at {position}",
                u32::from(*character)
            ),
            Self::DtdRejected { position } => {
                write!(
                    formatter,
                    "document type definitions are not allowed at {position}"
                )
            }
            Self::MalformedXml { message, position } => {
                write!(formatter, "malformed XML at {position}: {message}")
            }
            Self::WrongRoot { found, position } => {
                write!(
                    formatter,
                    "root element is <{found}>, not <roblox>, at {position}"
                )
            }
            Self::UnsupportedVersion { value, position } => match value {
                Some(value) => write!(formatter, "unsupported version {value:?} at {position}"),
                None => write!(formatter, "missing version attribute at {position}"),
            },
            Self::MissingAttribute {
                element,
                attribute,
                position,
            } => write!(
                formatter,
                "<{element}> is missing {attribute:?} at {position}"
            ),
            Self::InvalidAttribute {
                element,
                attribute,
                message,
                position,
            } => write!(
                formatter,
                "invalid attribute {attribute:?} on <{element}> at {position}: {message}"
            ),
            Self::MultipleRoots { position } => {
                write!(formatter, "extra root element at {position}")
            }
            Self::DepthLimit { limit, position } => {
                write!(formatter, "element nesting exceeds {limit} at {position}")
            }
            Self::ElementLimit { limit, position } => {
                write!(formatter, "document exceeds {limit} elements at {position}")
            }
            Self::DuplicateReferent { referent, position } => {
                write!(formatter, "duplicate referent {referent:?} at {position}")
            }
            Self::ReservedReferent { position } => {
                write!(formatter, "referent \"null\" is reserved, at {position}")
            }
            Self::MissingClass { position } => {
                write!(
                    formatter,
                    "<Item> is missing its class attribute at {position}"
                )
            }
            Self::DanglingReference { referent, position } => {
                write!(
                    formatter,
                    "reference {referent:?} names no item, at {position}"
                )
            }
            Self::DuplicateProperty { name, position } => {
                write!(formatter, "duplicate property {name:?} at {position}")
            }
            Self::DuplicateProperties { position } => {
                write!(formatter, "second <Properties> element at {position}")
            }
            Self::DuplicateSharedStrings { position } => {
                write!(formatter, "second <SharedStrings> section at {position}")
            }
            Self::DuplicateSharedString { key, position } => {
                write!(formatter, "duplicate shared string {key:?} at {position}")
            }
            Self::UndefinedSharedString { key, position } => {
                write!(
                    formatter,
                    "shared string {key:?} is not defined, at {position}"
                )
            }
            Self::DuplicateMetadata { name, position } => {
                write!(formatter, "duplicate metadata key {name:?} at {position}")
            }
            Self::InvalidSharedString { message, position } => {
                write!(formatter, "invalid <SharedString> at {position}: {message}")
            }
            Self::UnexpectedText { element, position } => {
                write!(
                    formatter,
                    "unexpected text inside <{element}> at {position}"
                )
            }
            Self::UnexpectedElement {
                element,
                child,
                position,
            } => write!(
                formatter,
                "unexpected <{child}> inside <{element}> at {position}"
            ),
            Self::ItemInProperties { position } => {
                write!(
                    formatter,
                    "<Item> is not allowed inside <Properties>, at {position}"
                )
            }
            Self::InvalidProperty {
                property,
                tag,
                message,
                position,
            } => write!(
                formatter,
                "property {property:?} (<{tag}>) at {position}: {message}"
            ),
            Self::UnsupportedValue { property, detail } => {
                write!(
                    formatter,
                    "property {property:?} cannot be written as XML: {detail}"
                )
            }
            Self::InvalidTree { message } => write!(formatter, "invalid tree: {message}"),
            Self::UnrepresentableCharacter { context, character } => write!(
                formatter,
                "character U+{:04X} in {context} cannot be represented in XML 1.0",
                u32::from(*character)
            ),
        }
    }
}

impl std::error::Error for XmlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for XmlError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(test)]
mod tests;
