//! Streaming version 4 XML reader.

use std::collections::{BTreeMap, HashMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::reader::Reader;
use rbx_math::{ColorSequenceKeypoint, NumberSequenceKeypoint};
use rbx_variant::{
    AssetContentMap, AssetContentMapEntry, Axes, BrickColor, CFrame, Color3, Color3uint8,
    ColorSequence, Content, ContentId, CustomPhysicalProperties, EnumValue, Faces, Font, FontStyle,
    NetAssetRef, NumberRange, NumberSequence, ProtectedString, Ray, Rect, SecurityCapabilities,
    SharedString, UDim, UDim2, UniqueId, Variant, Vector2, Vector2int16, Vector3, Vector3int16,
};

use super::{
    Diagnostic, Position, PropertyType, PropertyTypes, XmlError, XmlReadOptions, is_xml_character,
};
use crate::{Item, Tree};
use rbx_variant::Ref;

/// A parsed element, kept only while one property or section is decoded.
#[derive(Debug)]
struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    text: String,
    children: Vec<Element>,
    offset: usize,
}

struct PendingReference {
    item: Ref,
    property: String,
    referent: String,
    offset: usize,
}

struct PendingContent {
    item: Ref,
    property: String,
    referent: String,
    offset: usize,
}

struct PendingShared {
    item: Ref,
    property: String,
    key: String,
    offset: usize,
    net_asset_ref: bool,
}

/// Parses one document; the public entry point.
pub(crate) fn parse_document(
    bytes: &[u8],
    options: XmlReadOptions,
    property_types: &dyn PropertyTypes,
) -> Result<(Tree, Vec<Diagnostic>), XmlError> {
    let text = decode_input(bytes)?;
    let mut parser = Parser::new(text, options, property_types);
    parser.run()?;
    Ok(parser.finish())
}

fn decode_input(bytes: &[u8]) -> Result<&str, XmlError> {
    let text = std::str::from_utf8(bytes).map_err(|error| XmlError::NotUtf8 {
        position: position_at(bytes, error.valid_up_to()),
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (offset, character) in text.char_indices() {
        if !is_xml_character(character) {
            return Err(XmlError::IllegalCharacter {
                character,
                position: position_at(text.as_bytes(), offset),
            });
        }
    }
    Ok(text)
}

fn is_xml_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\r' | '\n')
}

fn is_all_whitespace(text: &str) -> bool {
    text.chars().all(is_xml_whitespace)
}

fn trim_xml_whitespace(text: &str) -> &str {
    text.trim_matches(is_xml_whitespace)
}

fn position_at(input: &[u8], offset: usize) -> Position {
    let offset = offset.min(input.len());
    let mut line = 1_u64;
    let mut line_start = 0_usize;
    for (index, byte) in input[..offset].iter().enumerate() {
        if *byte == b'\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    Position {
        line,
        column: (offset - line_start) as u64 + 1,
    }
}

fn name_of(start: &BytesStart<'_>) -> String {
    // The input was validated as UTF-8, so an XML name's bytes are UTF-8 too.
    start.name().local_name().as_ref().to_owned()
}

fn attribute_value<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

struct Parser<'input, 'types> {
    reader: Reader<&'input [u8]>,
    input: &'input str,
    line_starts: Vec<usize>,
    options: XmlReadOptions,
    property_types: &'types dyn PropertyTypes,
    diagnostics: Vec<Diagnostic>,
    depth: usize,
    elements: usize,
    next_ref: u64,
    referents: HashMap<String, Ref>,
    items: HashMap<Ref, Item>,
    roots: Vec<Ref>,
    metadata: BTreeMap<String, String>,
    shared_strings: HashMap<String, SharedString>,
    seen_shared_strings: bool,
    pending_refs: Vec<PendingReference>,
    pending_contents: Vec<PendingContent>,
    pending_shared: Vec<PendingShared>,
}

impl<'input, 'types> Parser<'input, 'types> {
    fn new(
        input: &'input str,
        options: XmlReadOptions,
        property_types: &'types dyn PropertyTypes,
    ) -> Self {
        let mut reader = Reader::from_str(input);
        reader.config_mut().check_comments = true;
        reader.config_mut().trim_text(false);
        let mut line_starts = vec![0];
        for (index, byte) in input.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }
        Self {
            reader,
            input,
            line_starts,
            options,
            property_types,
            diagnostics: Vec::new(),
            depth: 0,
            elements: 0,
            next_ref: 1,
            referents: HashMap::new(),
            items: HashMap::new(),
            roots: Vec::new(),
            metadata: BTreeMap::new(),
            shared_strings: HashMap::new(),
            seen_shared_strings: false,
            pending_refs: Vec::new(),
            pending_contents: Vec::new(),
            pending_shared: Vec::new(),
        }
    }

    fn run(&mut self) -> Result<(), XmlError> {
        self.parse_prolog()?;
        self.resolve_pending()
    }

    fn finish(self) -> (Tree, Vec<Diagnostic>) {
        (
            Tree {
                roots: self.roots,
                items: self.items,
                metadata: self.metadata,
            },
            self.diagnostics,
        )
    }

    fn offset(&self) -> usize {
        self.reader.buffer_position() as usize
    }

    fn position_at(&self, offset: usize) -> Position {
        let offset = offset.min(self.input.len());
        let index = self
            .line_starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1);
        let line_start = self.line_starts.get(index).copied().unwrap_or(0);
        Position {
            line: index as u64 + 1,
            column: (offset - line_start) as u64 + 1,
        }
    }

    fn malformed(&self, offset: usize, message: impl Into<String>) -> XmlError {
        XmlError::MalformedXml {
            message: message.into(),
            position: self.position_at(offset),
        }
    }

    fn dtd_error(&self, offset: usize) -> XmlError {
        XmlError::DtdRejected {
            position: self.position_at(offset),
        }
    }

    fn diagnose(&mut self, offset: usize, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            position: self.position_at(offset),
            message: message.into(),
        });
    }

    fn enter_depth(&mut self, offset: usize) -> Result<(), XmlError> {
        self.depth += 1;
        if self.depth > self.options.max_depth {
            return Err(XmlError::DepthLimit {
                limit: self.options.max_depth,
                position: self.position_at(offset),
            });
        }
        Ok(())
    }

    fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn allocate_ref(&mut self) -> Result<Ref, XmlError> {
        let reference = Ref::new(self.next_ref).ok_or_else(|| XmlError::InvalidTree {
            message: "instance identifier space exhausted".to_owned(),
        })?;
        self.next_ref = self.next_ref.saturating_add(1);
        Ok(reference)
    }

    fn next_event(&mut self) -> Result<Event<'input>, XmlError> {
        let offset = self.offset();
        let event = match self.reader.read_event() {
            Ok(event) => event,
            Err(error) => {
                let position = self.position_at(self.reader.error_position() as usize);
                return Err(XmlError::MalformedXml {
                    message: error.to_string(),
                    position,
                });
            }
        };
        if matches!(event, Event::Start(_) | Event::Empty(_)) {
            self.elements = self.elements.saturating_add(1);
            if self.elements > self.options.max_elements {
                return Err(XmlError::ElementLimit {
                    limit: self.options.max_elements,
                    position: self.position_at(offset),
                });
            }
        }
        Ok(event)
    }

    fn require_whitespace(&self, element: &str, text: &str, offset: usize) -> Result<(), XmlError> {
        if is_all_whitespace(text) {
            Ok(())
        } else {
            Err(XmlError::UnexpectedText {
                element: element.to_owned(),
                position: self.position_at(offset),
            })
        }
    }

    fn resolve_general_ref(
        &self,
        reference: &BytesRef<'_>,
        offset: usize,
    ) -> Result<String, XmlError> {
        if reference.is_char_ref() {
            let character = reference
                .resolve_char_ref()
                .map_err(|error| self.malformed(offset, error.to_string()))?;
            match character {
                Some(character) if is_xml_character(character) => Ok(character.to_string()),
                Some(character) => Err(XmlError::IllegalCharacter {
                    character,
                    position: self.position_at(offset),
                }),
                None => Err(self.malformed(offset, "invalid character reference")),
            }
        } else {
            match reference.as_ref() {
                "lt" => Ok("<".to_owned()),
                "gt" => Ok(">".to_owned()),
                "amp" => Ok("&".to_owned()),
                "apos" => Ok("'".to_owned()),
                "quot" => Ok("\"".to_owned()),
                other => Err(self.malformed(offset, format!("undefined entity &{other};"))),
            }
        }
    }

    fn parse_prolog(&mut self) -> Result<(), XmlError> {
        loop {
            let offset = self.offset();
            match self.next_event()? {
                Event::Decl(_) => {}
                Event::Comment(_) | Event::PI(_) => {}
                Event::Text(text) => {
                    self.require_whitespace("document", &text.xml10_content(), offset)?;
                }
                Event::CData(text) => {
                    self.require_whitespace("document", &text.xml10_content(), offset)?;
                }
                Event::GeneralRef(reference) => {
                    let resolved = self.resolve_general_ref(&reference, offset)?;
                    self.require_whitespace("document", &resolved, offset)?;
                }
                Event::DocType(_) => return Err(self.dtd_error(offset)),
                Event::Start(start) => {
                    let name = name_of(&start);
                    if name != "roblox" {
                        return Err(XmlError::WrongRoot {
                            found: name,
                            position: self.position_at(offset),
                        });
                    }
                    return self.parse_roblox(&start);
                }
                Event::Empty(start) => {
                    let name = name_of(&start);
                    if name != "roblox" {
                        return Err(XmlError::WrongRoot {
                            found: name,
                            position: self.position_at(offset),
                        });
                    }
                    self.validate_roblox(&start, offset)?;
                    return self.finish_document();
                }
                Event::End(_) => {
                    return Err(self.malformed(offset, "unexpected end tag"));
                }
                Event::Eof => return Err(self.malformed(offset, "missing <roblox> root element")),
            }
        }
    }

    fn validate_roblox(&self, start: &BytesStart<'_>, offset: usize) -> Result<(), XmlError> {
        let attributes = self.attributes(start, "roblox", offset)?;
        match attribute_value(&attributes, "version") {
            Some("4") => Ok(()),
            Some(other) => Err(XmlError::UnsupportedVersion {
                value: Some(other.to_owned()),
                position: self.position_at(offset),
            }),
            None => Err(XmlError::UnsupportedVersion {
                value: None,
                position: self.position_at(offset),
            }),
        }
    }

    fn attributes(
        &self,
        start: &BytesStart<'_>,
        element: &str,
        offset: usize,
    ) -> Result<Vec<(String, String)>, XmlError> {
        let mut attributes = Vec::new();
        for attribute in start.attributes() {
            let attribute = attribute.map_err(|error| XmlError::InvalidAttribute {
                element: element.to_owned(),
                attribute: String::new(),
                message: error.to_string(),
                position: self.position_at(offset),
            })?;
            let key = attribute.key.local_name().as_ref().to_owned();
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|error| XmlError::InvalidAttribute {
                    element: element.to_owned(),
                    attribute: key.clone(),
                    message: error.to_string(),
                    position: self.position_at(offset),
                })?;
            attributes.push((key, value.into_owned()));
        }
        Ok(attributes)
    }

    fn parse_roblox(&mut self, start: &BytesStart<'input>) -> Result<(), XmlError> {
        let offset = self.offset();
        self.validate_roblox(start, offset)?;
        loop {
            let child_offset = self.offset();
            match self.next_event()? {
                Event::Start(child) => {
                    let name = name_of(&child);
                    match name.as_str() {
                        "Meta" => self.parse_meta(&child, false, child_offset)?,
                        "External" => self.skip_element()?,
                        "Item" => {
                            let reference = self.parse_item(&child, false, None, child_offset)?;
                            self.roots.push(reference);
                        }
                        "SharedStrings" => {
                            self.parse_shared_strings(&child, false, child_offset)?;
                        }
                        other => {
                            self.diagnose(
                                child_offset,
                                format!("skipping unknown element <{other}> inside <roblox>"),
                            );
                            self.skip_element()?;
                        }
                    }
                }
                Event::Empty(child) => {
                    let name = name_of(&child);
                    match name.as_str() {
                        "Meta" => self.parse_meta(&child, true, child_offset)?,
                        "External" => {}
                        "Item" => {
                            let reference = self.parse_item(&child, true, None, child_offset)?;
                            self.roots.push(reference);
                        }
                        "SharedStrings" => {
                            self.parse_shared_strings(&child, true, child_offset)?;
                        }
                        other => self.diagnose(
                            child_offset,
                            format!("skipping unknown element <{other}> inside <roblox>"),
                        ),
                    }
                }
                Event::Text(text) => {
                    self.require_whitespace("roblox", &text.xml10_content(), child_offset)?;
                }
                Event::CData(text) => {
                    self.require_whitespace("roblox", &text.xml10_content(), child_offset)?;
                }
                Event::GeneralRef(reference) => {
                    let resolved = self.resolve_general_ref(&reference, child_offset)?;
                    self.require_whitespace("roblox", &resolved, child_offset)?;
                }
                Event::End(_) => return self.finish_document(),
                Event::Comment(_) | Event::PI(_) => {}
                Event::Decl(_) => {
                    return Err(self.malformed(
                        child_offset,
                        "XML declaration is not allowed inside the document element",
                    ));
                }
                Event::DocType(_) => return Err(self.dtd_error(child_offset)),
                Event::Eof => return Err(self.malformed(child_offset, "missing </roblox>")),
            }
        }
    }

    fn finish_document(&mut self) -> Result<(), XmlError> {
        loop {
            let offset = self.offset();
            match self.next_event()? {
                Event::Eof => return Ok(()),
                Event::Comment(_) | Event::PI(_) => {}
                Event::Text(text) => {
                    self.require_whitespace("document", &text.xml10_content(), offset)?;
                }
                Event::CData(text) => {
                    self.require_whitespace("document", &text.xml10_content(), offset)?;
                }
                Event::GeneralRef(reference) => {
                    let resolved = self.resolve_general_ref(&reference, offset)?;
                    self.require_whitespace("document", &resolved, offset)?;
                }
                Event::Decl(_) => {
                    return Err(self.malformed(offset, "XML declaration after the root element"));
                }
                Event::DocType(_) => return Err(self.dtd_error(offset)),
                Event::Start(_) | Event::Empty(_) => {
                    return Err(XmlError::MultipleRoots {
                        position: self.position_at(offset),
                    });
                }
                Event::End(_) => return Err(self.malformed(offset, "unexpected end tag")),
            }
        }
    }

    fn skip_element(&mut self) -> Result<(), XmlError> {
        let mut depth = 1_usize;
        loop {
            let offset = self.offset();
            match self.next_event()? {
                Event::Start(_) => depth += 1,
                Event::End(_) => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                Event::Empty(_) => {}
                Event::DocType(_) => return Err(self.dtd_error(offset)),
                Event::GeneralRef(reference) => {
                    let _ = self.resolve_general_ref(&reference, offset)?;
                }
                Event::Decl(_) => {
                    return Err(self.malformed(offset, "XML declaration inside an element"));
                }
                Event::Eof => return Err(self.malformed(offset, "missing end tag")),
                _ => {}
            }
        }
    }

    fn parse_meta(
        &mut self,
        start: &BytesStart<'input>,
        empty: bool,
        offset: usize,
    ) -> Result<(), XmlError> {
        let attributes = self.attributes(start, "Meta", offset)?;
        let name = attribute_value(&attributes, "name")
            .ok_or_else(|| XmlError::MissingAttribute {
                element: "Meta".to_owned(),
                attribute: "name",
                position: self.position_at(offset),
            })?
            .to_owned();
        let mut value = String::new();
        if !empty {
            loop {
                let child_offset = self.offset();
                match self.next_event()? {
                    Event::End(_) => break,
                    Event::Text(text) => value.push_str(&text.xml10_content()),
                    Event::CData(text) => value.push_str(&text.xml10_content()),
                    Event::GeneralRef(reference) => {
                        value.push_str(&self.resolve_general_ref(&reference, child_offset)?);
                    }
                    Event::Comment(_) | Event::PI(_) => {}
                    Event::Start(child) => {
                        return Err(XmlError::UnexpectedElement {
                            element: "Meta".to_owned(),
                            child: name_of(&child),
                            position: self.position_at(child_offset),
                        });
                    }
                    Event::Empty(child) => {
                        return Err(XmlError::UnexpectedElement {
                            element: "Meta".to_owned(),
                            child: name_of(&child),
                            position: self.position_at(child_offset),
                        });
                    }
                    Event::Decl(_) => {
                        return Err(self.malformed(child_offset, "XML declaration inside <Meta>"));
                    }
                    Event::DocType(_) => return Err(self.dtd_error(child_offset)),
                    Event::Eof => return Err(self.malformed(child_offset, "missing </Meta>")),
                }
            }
        }
        if self.metadata.insert(name.clone(), value).is_some() {
            return Err(XmlError::DuplicateMetadata {
                name,
                position: self.position_at(offset),
            });
        }
        Ok(())
    }

    fn parse_item(
        &mut self,
        start: &BytesStart<'input>,
        empty: bool,
        parent: Option<Ref>,
        offset: usize,
    ) -> Result<Ref, XmlError> {
        self.enter_depth(offset)?;
        let attributes = self.attributes(start, "Item", offset)?;
        let class = attribute_value(&attributes, "class")
            .ok_or_else(|| XmlError::MissingClass {
                position: self.position_at(offset),
            })?
            .to_owned();
        let reference = self.allocate_ref()?;
        if let Some(referent) = attribute_value(&attributes, "referent") {
            if referent == "null" {
                return Err(XmlError::ReservedReferent {
                    position: self.position_at(offset),
                });
            }
            if self
                .referents
                .insert(referent.to_owned(), reference)
                .is_some()
            {
                return Err(XmlError::DuplicateReferent {
                    referent: referent.to_owned(),
                    position: self.position_at(offset),
                });
            }
        } else {
            self.diagnose(
                offset,
                format!("<Item class={class:?}> has no referent; synthesised one"),
            );
        }
        let mut item = Item {
            referent: reference,
            class: class.clone(),
            properties: BTreeMap::new(),
            children: Vec::new(),
            parent,
        };
        let mut saw_properties = false;
        if !empty {
            loop {
                let child_offset = self.offset();
                match self.next_event()? {
                    Event::Start(child) => {
                        let name = name_of(&child);
                        match name.as_str() {
                            "Properties" => {
                                if saw_properties {
                                    return Err(XmlError::DuplicateProperties {
                                        position: self.position_at(child_offset),
                                    });
                                }
                                saw_properties = true;
                                item.properties = self.parse_properties(
                                    &child,
                                    false,
                                    reference,
                                    &class,
                                    child_offset,
                                )?;
                            }
                            "Item" => {
                                let child_reference =
                                    self.parse_item(&child, false, Some(reference), child_offset)?;
                                item.children.push(child_reference);
                            }
                            other => {
                                self.diagnose(
                                    child_offset,
                                    format!("skipping unknown element <{other}> inside <Item>"),
                                );
                                self.skip_element()?;
                            }
                        }
                    }
                    Event::Empty(child) => {
                        let name = name_of(&child);
                        match name.as_str() {
                            "Properties" => {
                                if saw_properties {
                                    return Err(XmlError::DuplicateProperties {
                                        position: self.position_at(child_offset),
                                    });
                                }
                                saw_properties = true;
                                item.properties = self.parse_properties(
                                    &child,
                                    true,
                                    reference,
                                    &class,
                                    child_offset,
                                )?;
                            }
                            "Item" => {
                                let child_reference =
                                    self.parse_item(&child, true, Some(reference), child_offset)?;
                                item.children.push(child_reference);
                            }
                            other => self.diagnose(
                                child_offset,
                                format!("skipping unknown element <{other}> inside <Item>"),
                            ),
                        }
                    }
                    Event::Text(text) => {
                        self.require_whitespace("Item", &text.xml10_content(), child_offset)?;
                    }
                    Event::CData(text) => {
                        self.require_whitespace("Item", &text.xml10_content(), child_offset)?;
                    }
                    Event::GeneralRef(general) => {
                        let resolved = self.resolve_general_ref(&general, child_offset)?;
                        self.require_whitespace("Item", &resolved, child_offset)?;
                    }
                    Event::End(_) => break,
                    Event::Comment(_) | Event::PI(_) => {}
                    Event::Decl(_) => {
                        return Err(self.malformed(child_offset, "XML declaration inside <Item>"));
                    }
                    Event::DocType(_) => return Err(self.dtd_error(child_offset)),
                    Event::Eof => return Err(self.malformed(child_offset, "missing </Item>")),
                }
            }
        }
        if !saw_properties {
            self.diagnose(
                offset,
                format!("<Item class={class:?}> has no <Properties>; treating it as empty"),
            );
        }
        self.items.insert(reference, item);
        self.leave_depth();
        Ok(reference)
    }

    fn parse_element(
        &mut self,
        start: BytesStart<'input>,
        empty: bool,
        offset: usize,
    ) -> Result<Element, XmlError> {
        self.enter_depth(offset)?;
        let name = name_of(&start);
        let attributes = self.attributes(&start, &name, offset)?;
        let mut element = Element {
            name,
            attributes,
            text: String::new(),
            children: Vec::new(),
            offset,
        };
        if empty {
            self.leave_depth();
            return Ok(element);
        }
        loop {
            let child_offset = self.offset();
            match self.next_event()? {
                Event::Start(child) => {
                    let child = self.parse_element(child, false, child_offset)?;
                    element.children.push(child);
                }
                Event::Empty(child) => {
                    let child = self.empty_element(child, child_offset)?;
                    element.children.push(child);
                }
                Event::End(_) => break,
                Event::Text(text) => element.text.push_str(&text.xml10_content()),
                Event::CData(text) => element.text.push_str(&text.xml10_content()),
                Event::GeneralRef(general) => {
                    let resolved = self.resolve_general_ref(&general, child_offset)?;
                    element.text.push_str(&resolved);
                }
                Event::Comment(_) | Event::PI(_) => {}
                Event::Decl(_) => {
                    return Err(self.malformed(child_offset, "XML declaration inside an element"));
                }
                Event::DocType(_) => return Err(self.dtd_error(child_offset)),
                Event::Eof => return Err(self.malformed(child_offset, "missing end tag")),
            }
        }
        self.leave_depth();
        Ok(element)
    }

    fn empty_element(
        &mut self,
        start: BytesStart<'input>,
        offset: usize,
    ) -> Result<Element, XmlError> {
        self.enter_depth(offset)?;
        let name = name_of(&start);
        let attributes = self.attributes(&start, &name, offset)?;
        self.leave_depth();
        Ok(Element {
            name,
            attributes,
            text: String::new(),
            children: Vec::new(),
            offset,
        })
    }

    fn parse_properties(
        &mut self,
        start: &BytesStart<'input>,
        empty: bool,
        item: Ref,
        class: &str,
        offset: usize,
    ) -> Result<BTreeMap<String, Variant>, XmlError> {
        let _ = self.attributes(start, "Properties", offset)?;
        let mut properties = BTreeMap::new();
        let mut names = HashSet::new();
        if empty {
            return Ok(properties);
        }
        loop {
            let child_offset = self.offset();
            match self.next_event()? {
                Event::Start(child) => {
                    let name = name_of(&child);
                    if name == "Item" {
                        return Err(XmlError::ItemInProperties {
                            position: self.position_at(child_offset),
                        });
                    }
                    let element = self.parse_element(child, false, child_offset)?;
                    self.accept_property(element, item, class, &mut properties, &mut names)?;
                }
                Event::Empty(child) => {
                    let name = name_of(&child);
                    if name == "Item" {
                        return Err(XmlError::ItemInProperties {
                            position: self.position_at(child_offset),
                        });
                    }
                    let attributes = self.attributes(&child, "Properties", child_offset)?;
                    let element = Element {
                        name,
                        attributes,
                        text: String::new(),
                        children: Vec::new(),
                        offset: child_offset,
                    };
                    self.accept_property(element, item, class, &mut properties, &mut names)?;
                }
                Event::End(_) => return Ok(properties),
                Event::Text(text) => {
                    self.require_whitespace("Properties", &text.xml10_content(), child_offset)?;
                }
                Event::CData(text) => {
                    self.require_whitespace("Properties", &text.xml10_content(), child_offset)?;
                }
                Event::GeneralRef(general) => {
                    let resolved = self.resolve_general_ref(&general, child_offset)?;
                    self.require_whitespace("Properties", &resolved, child_offset)?;
                }
                Event::Comment(_) | Event::PI(_) => {}
                Event::Decl(_) => {
                    return Err(self.malformed(child_offset, "XML declaration inside <Properties>"));
                }
                Event::DocType(_) => return Err(self.dtd_error(child_offset)),
                Event::Eof => {
                    return Err(self.malformed(child_offset, "missing </Properties>"));
                }
            }
        }
    }

    fn accept_property(
        &mut self,
        element: Element,
        item: Ref,
        class: &str,
        properties: &mut BTreeMap<String, Variant>,
        names: &mut HashSet<String>,
    ) -> Result<(), XmlError> {
        let Some(name) = attribute_value(&element.attributes, "name") else {
            if PropertyType::from_tag(&element.name).is_some() {
                return Err(XmlError::MissingAttribute {
                    element: element.name.clone(),
                    attribute: "name",
                    position: self.position_at(element.offset),
                });
            }
            self.diagnose(
                element.offset,
                format!(
                    "skipping unknown property element <{}> without a name",
                    element.name
                ),
            );
            return Ok(());
        };
        let name = name.to_owned();
        if !names.insert(name.clone()) {
            return Err(XmlError::DuplicateProperty {
                name,
                position: self.position_at(element.offset),
            });
        }
        if name == "Parent" {
            self.diagnose(
                element.offset,
                "ignoring <Parent> property; tree nesting decides the parent",
            );
            return Ok(());
        }
        let known_class = self.property_types.knows_class(class);
        let (property_type, fallback_content) = if known_class {
            match self.property_types.property_type(class, &name) {
                Some(property_type) => (property_type, false),
                None => {
                    self.diagnose(
                        element.offset,
                        format!("skipping unknown property {name:?} on class {class:?}"),
                    );
                    return Ok(());
                }
            }
        } else {
            match PropertyType::from_tag(&element.name) {
                Some(property_type) => (property_type, property_type == PropertyType::Content),
                None => {
                    self.diagnose(
                        element.offset,
                        format!(
                            "skipping property {name:?} with unknown element type <{}>",
                            element.name
                        ),
                    );
                    return Ok(());
                }
            }
        };
        let value = self.decode_value(property_type, fallback_content, element, &name, item)?;
        properties.insert(name, value);
        Ok(())
    }

    fn decode_value(
        &mut self,
        property_type: PropertyType,
        fallback_content: bool,
        element: Element,
        property: &str,
        item: Ref,
    ) -> Result<Variant, XmlError> {
        let mut element = element;
        let decoded = self.decode_inner(
            property_type,
            fallback_content,
            &mut element,
            property,
            item,
        );
        decoded.map_err(|message| XmlError::InvalidProperty {
            property: property.to_owned(),
            tag: element.name.clone(),
            message,
            position: self.position_at(element.offset),
        })
    }

    #[allow(clippy::too_many_lines)]
    fn decode_inner(
        &mut self,
        property_type: PropertyType,
        fallback_content: bool,
        element: &mut Element,
        property: &str,
        item: Ref,
    ) -> Result<Variant, String> {
        match property_type {
            PropertyType::Bool => {
                leaf(element)?;
                Ok(Variant::Bool(parse_bool(&element.text)?))
            }
            PropertyType::Int32 => {
                leaf(element)?;
                Ok(Variant::Int32(parse_i32(&element.text)?))
            }
            PropertyType::Int64 => {
                leaf(element)?;
                Ok(Variant::Int64(parse_i64(&element.text)?))
            }
            PropertyType::Float32 => {
                leaf(element)?;
                Ok(Variant::Float32(parse_f32(&element.text)?))
            }
            PropertyType::Float64 => {
                leaf(element)?;
                Ok(Variant::Float64(parse_f64(&element.text)?))
            }
            PropertyType::String => {
                leaf(element)?;
                Ok(Variant::String(std::mem::take(&mut element.text)))
            }
            PropertyType::ProtectedString => {
                leaf(element)?;
                Ok(Variant::ProtectedString(ProtectedString(std::mem::take(
                    &mut element.text,
                ))))
            }
            PropertyType::Enum => {
                leaf(element)?;
                let value = parse_i32(&element.text)?;
                let value = u32::try_from(value).map_err(|_| {
                    format!("enum token {value} is outside the signed 32-bit range")
                })?;
                Ok(Variant::Enum(EnumValue(value)))
            }
            PropertyType::BrickColor => {
                leaf(element)?;
                let number = parse_i64(&element.text)?;
                let number = u16::try_from(number).map_err(|_| {
                    format!("BrickColor number {number} is outside the 16-bit range")
                })?;
                Ok(Variant::BrickColor(BrickColor::from_number(number)))
            }
            PropertyType::BinaryString => {
                leaf(element)?;
                Ok(Variant::BinaryString(self.decode_base64(&element.text)?))
            }
            PropertyType::SharedString | PropertyType::NetAssetRef => {
                leaf(element)?;
                let key = trim_xml_whitespace(&element.text).to_owned();
                if key.is_empty() {
                    return Err("shared string key is empty".to_owned());
                }
                self.pending_shared.push(PendingShared {
                    item,
                    property: property.to_owned(),
                    key,
                    offset: element.offset,
                    net_asset_ref: property_type == PropertyType::NetAssetRef,
                });
                Ok(if property_type == PropertyType::NetAssetRef {
                    Variant::NetAssetRef(NetAssetRef::default())
                } else {
                    Variant::SharedString(SharedString::new(Vec::new()))
                })
            }
            PropertyType::ContentId => {
                if fallback_content {
                    self.decode_content_fallback(element, property, item)
                } else {
                    self.decode_content(element, property, item, true)
                }
            }
            PropertyType::Content => {
                if fallback_content {
                    self.decode_content_fallback(element, property, item)
                } else {
                    self.decode_content(element, property, item, false)
                }
            }
            PropertyType::Ref => {
                leaf(element)?;
                let referent = trim_xml_whitespace(&element.text);
                if referent.is_empty() {
                    self.diagnose(
                        element.offset,
                        format!(
                            "empty reference for property {property:?}; treating it as no value"
                        ),
                    );
                    return Ok(Variant::Ref(None));
                }
                if referent == "null" {
                    return Ok(Variant::Ref(None));
                }
                self.pending_refs.push(PendingReference {
                    item,
                    property: property.to_owned(),
                    referent: referent.to_owned(),
                    offset: element.offset,
                });
                Ok(Variant::Ref(None))
            }
            PropertyType::Vector2 => Ok(Variant::Vector2(vector2(element)?)),
            PropertyType::Vector3 => Ok(Variant::Vector3(vector3(element)?)),
            PropertyType::Vector2int16 => {
                let children = expect_children(element, &["X", "Y"])?;
                Ok(Variant::Vector2int16(Vector2int16::new(
                    parse_i16(&children[0].text)?,
                    parse_i16(&children[1].text)?,
                )))
            }
            PropertyType::Vector3int16 => {
                let children = expect_children(element, &["X", "Y", "Z"])?;
                Ok(Variant::Vector3int16(Vector3int16::new(
                    parse_i16(&children[0].text)?,
                    parse_i16(&children[1].text)?,
                    parse_i16(&children[2].text)?,
                )))
            }
            PropertyType::CFrame => Ok(Variant::CFrame(cframe(element)?)),
            PropertyType::Color3 => color3(element),
            PropertyType::Color3uint8 => color3uint8(element),
            PropertyType::NumberRange => number_range(element),
            PropertyType::NumberSequence => number_sequence(element),
            PropertyType::ColorSequence => color_sequence(element),
            PropertyType::UDim => {
                let children = expect_children(element, &["S", "O"])?;
                Ok(Variant::UDim(UDim {
                    scale: parse_f32(&children[0].text)?,
                    offset: parse_i32(&children[1].text)?,
                }))
            }
            PropertyType::UDim2 => {
                let children = expect_children(element, &["XS", "XO", "YS", "YO"])?;
                Ok(Variant::UDim2(UDim2 {
                    x: UDim {
                        scale: parse_f32(&children[0].text)?,
                        offset: parse_i32(&children[1].text)?,
                    },
                    y: UDim {
                        scale: parse_f32(&children[2].text)?,
                        offset: parse_i32(&children[3].text)?,
                    },
                }))
            }
            PropertyType::Rect => {
                let children = expect_children(element, &["min", "max"])?;
                Ok(Variant::Rect(Rect::new(
                    vector2(children[0])?,
                    vector2(children[1])?,
                )))
            }
            PropertyType::Ray => {
                let children = expect_children(element, &["origin", "direction"])?;
                Ok(Variant::Ray(Ray::new(
                    vector3(children[0])?,
                    vector3(children[1])?,
                )))
            }
            PropertyType::Axes => {
                let children = expect_children(element, &["axes"])?;
                let bits = parse_i32(&children[0].text)?;
                if !(0..=7).contains(&bits) {
                    return Err(format!("Axes value {bits} is outside 0..=7"));
                }
                Ok(Variant::Axes(Axes {
                    x: bits & 1 != 0,
                    y: bits & 2 != 0,
                    z: bits & 4 != 0,
                }))
            }
            PropertyType::Faces => {
                let children = expect_children(element, &["faces"])?;
                let bits = parse_i32(&children[0].text)?;
                if !(0..=63).contains(&bits) {
                    return Err(format!("Faces value {bits} is outside 0..=63"));
                }
                Ok(Variant::Faces(Faces {
                    right: bits & 1 != 0,
                    top: bits & 2 != 0,
                    back: bits & 4 != 0,
                    left: bits & 8 != 0,
                    bottom: bits & 16 != 0,
                    front: bits & 32 != 0,
                }))
            }
            PropertyType::Font => self.decode_font(element),
            PropertyType::PhysicalProperties => self.decode_physical_properties(element),
            PropertyType::UniqueId => unique_id(element),
            PropertyType::SecurityCapabilities => {
                leaf(element)?;
                Ok(Variant::SecurityCapabilities(SecurityCapabilities(
                    parse_u64(&element.text)?,
                )))
            }
            PropertyType::OptionalCFrame => {
                if element.children.is_empty() {
                    require_whitespace_text(element)?;
                    Ok(Variant::OptionalCFrame(None))
                } else {
                    let children = expect_children(element, &["CFrame"])?;
                    Ok(Variant::OptionalCFrame(Some(cframe(children[0])?)))
                }
            }
            PropertyType::AssetContentMap => self.asset_content_map(element),
        }
    }

    fn decode_content(
        &mut self,
        element: &Element,
        property: &str,
        item: Ref,
        content_id: bool,
    ) -> Result<Variant, String> {
        require_whitespace_text(element)?;
        if element.children.len() != 1 {
            return Err(format!(
                "expected exactly one content child, found {}",
                element.children.len()
            ));
        }
        let child = &element.children[0];
        if content_id {
            match child.name.as_str() {
                "url" => {
                    leaf(child)?;
                    Ok(Variant::ContentId(ContentId(
                        trim_xml_whitespace(&child.text).to_owned(),
                    )))
                }
                "null" => {
                    leaf(child)?;
                    Ok(Variant::ContentId(ContentId(String::new())))
                }
                "binary" | "hash" => Ok(Variant::ContentId(ContentId(String::new()))),
                other => Err(format!("unsupported ContentId child <{other}>")),
            }
        } else {
            match child.name.as_str() {
                "null" => {
                    leaf(child)?;
                    Ok(Variant::Content(Content::None))
                }
                "uri" => {
                    leaf(child)?;
                    Ok(Variant::Content(Content::Uri(
                        trim_xml_whitespace(&child.text).to_owned(),
                    )))
                }
                "Ref" => {
                    leaf(child)?;
                    let referent = trim_xml_whitespace(&child.text);
                    if referent.is_empty() {
                        self.diagnose(
                            element.offset,
                            format!(
                                "empty object reference for property {property:?}; treating it as no value"
                            ),
                        );
                        return Ok(Variant::Content(Content::None));
                    }
                    if referent == "null" {
                        return Ok(Variant::Content(Content::None));
                    }
                    self.pending_contents.push(PendingContent {
                        item,
                        property: property.to_owned(),
                        referent: referent.to_owned(),
                        offset: element.offset,
                    });
                    Ok(Variant::Content(Content::None))
                }
                other => Err(format!("unsupported Content child <{other}>")),
            }
        }
    }

    fn decode_content_fallback(
        &mut self,
        element: &Element,
        property: &str,
        item: Ref,
    ) -> Result<Variant, String> {
        require_whitespace_text(element)?;
        if element.children.len() != 1 {
            return Err(format!(
                "expected exactly one content child, found {}",
                element.children.len()
            ));
        }
        let child = &element.children[0];
        match child.name.as_str() {
            "uri" => {
                leaf(child)?;
                Ok(Variant::Content(Content::Uri(
                    trim_xml_whitespace(&child.text).to_owned(),
                )))
            }
            "Ref" => self.decode_content(element, property, item, false),
            "null" | "url" | "binary" | "hash" => {
                if child.name == "null" {
                    self.diagnose(
                        element.offset,
                        format!(
                            "ambiguous <Content> with a null child for property {property:?}; reading it as ContentId"
                        ),
                    );
                }
                self.decode_content(element, property, item, true)
            }
            other => Err(format!("unsupported Content child <{other}>")),
        }
    }

    fn decode_font(&mut self, element: &Element) -> Result<Variant, String> {
        require_whitespace_text(element)?;
        let mut family = None;
        let mut weight = None;
        let mut style = None;
        let mut cached_face_id: Option<Option<String>> = None;
        for child in &element.children {
            match child.name.as_str() {
                "Family" => {
                    if family
                        .replace(font_content(child)?.unwrap_or_default())
                        .is_some()
                    {
                        return Err("duplicate <Family> child".to_owned());
                    }
                }
                "Weight" => {
                    leaf(child)?;
                    let value = u16::try_from(parse_i64(&child.text)?).map_err(|_| {
                        "Font weight is outside the unsigned 16-bit range".to_owned()
                    })?;
                    if weight.replace(value).is_some() {
                        return Err("duplicate <Weight> child".to_owned());
                    }
                }
                "Style" => {
                    leaf(child)?;
                    let value = match trim_xml_whitespace(&child.text) {
                        "Normal" => FontStyle::Normal,
                        "Italic" => FontStyle::Italic,
                        other => {
                            return Err(format!(
                                "unknown Font style {other:?}; expected Normal or Italic"
                            ));
                        }
                    };
                    if style.replace(value).is_some() {
                        return Err("duplicate <Style> child".to_owned());
                    }
                }
                "CachedFaceId" => {
                    let value = font_content(child)?;
                    if cached_face_id.replace(value).is_some() {
                        return Err("duplicate <CachedFaceId> child".to_owned());
                    }
                }
                other => self.diagnose(
                    child.offset,
                    format!("skipping unknown <Font> child <{other}>"),
                ),
            }
        }
        Ok(Variant::Font(Font {
            family: family.ok_or_else(|| "missing <Family> child".to_owned())?,
            weight: weight.ok_or_else(|| "missing <Weight> child".to_owned())?,
            style: style.ok_or_else(|| "missing <Style> child".to_owned())?,
            cached_face_id: cached_face_id.flatten(),
        }))
    }

    fn decode_physical_properties(&mut self, element: &Element) -> Result<Variant, String> {
        require_whitespace_text(element)?;
        let mut custom_physics = None;
        for child in &element.children {
            if child.name == "CustomPhysics" {
                leaf(child)?;
                if custom_physics.replace(parse_bool(&child.text)?).is_some() {
                    return Err("duplicate <CustomPhysics> child".to_owned());
                }
            }
        }
        let custom_physics =
            custom_physics.ok_or_else(|| "missing <CustomPhysics> child".to_owned())?;
        if !custom_physics {
            for child in &element.children {
                match child.name.as_str() {
                    "CustomPhysics" => {}
                    "Density" | "Friction" | "Elasticity" | "FrictionWeight"
                    | "ElasticityWeight" | "AcousticAbsorption" => {}
                    other => self.diagnose(
                        child.offset,
                        format!("skipping unknown <PhysicalProperties> child <{other}>"),
                    ),
                }
            }
            return Ok(Variant::PhysicalProperties(None));
        }
        let mut density = None;
        let mut friction = None;
        let mut elasticity = None;
        let mut friction_weight = None;
        let mut elasticity_weight = None;
        let mut acoustic_absorption = None;
        for child in &element.children {
            match child.name.as_str() {
                "CustomPhysics" => {}
                "Density" => set_float(&mut density, child)?,
                "Friction" => set_float(&mut friction, child)?,
                "Elasticity" => set_float(&mut elasticity, child)?,
                "FrictionWeight" => set_float(&mut friction_weight, child)?,
                "ElasticityWeight" => set_float(&mut elasticity_weight, child)?,
                "AcousticAbsorption" => set_float(&mut acoustic_absorption, child)?,
                other => self.diagnose(
                    child.offset,
                    format!("skipping unknown <PhysicalProperties> child <{other}>"),
                ),
            }
        }
        Ok(Variant::PhysicalProperties(Some(
            CustomPhysicalProperties {
                density: density.ok_or_else(|| "missing <Density> child".to_owned())?,
                friction: friction.ok_or_else(|| "missing <Friction> child".to_owned())?,
                elasticity: elasticity.ok_or_else(|| "missing <Elasticity> child".to_owned())?,
                friction_weight: friction_weight
                    .ok_or_else(|| "missing <FrictionWeight> child".to_owned())?,
                elasticity_weight: elasticity_weight
                    .ok_or_else(|| "missing <ElasticityWeight> child".to_owned())?,
                // The field is optional and absent means the 1.0 default.
                acoustic_absorption: acoustic_absorption.unwrap_or(1.0),
            },
        )))
    }

    fn asset_content_map(&mut self, element: &Element) -> Result<Variant, String> {
        leaf(element)?;
        let value: serde_json::Value = serde_json::from_str(&element.text)
            .map_err(|error| format!("invalid AssetContentMap JSON: {error}"))?;
        let serde_json::Value::Array(entries) = value else {
            return Err("AssetContentMap must be a JSON array".to_owned());
        };
        let mut map = AssetContentMap::default();
        let mut seen = HashSet::new();
        for entry in entries {
            let serde_json::Value::Object(members) = entry else {
                return Err("AssetContentMap entry must be a JSON object".to_owned());
            };
            let key = match members.get("key") {
                Some(serde_json::Value::String(key)) => key.clone(),
                _ => return Err("AssetContentMap entry is missing a string key".to_owned()),
            };
            let data = match members.get("data") {
                Some(serde_json::Value::String(data)) => data,
                _ => return Err("AssetContentMap entry is missing string data".to_owned()),
            };
            let bytes = self
                .decode_base64(data)
                .map_err(|message| format!("AssetContentMap data for key {key:?}: {message}"))?;
            if !seen.insert(key.clone()) {
                return Err(format!("duplicate AssetContentMap key {key:?}"));
            }
            map.entries.push(AssetContentMapEntry { key, data: bytes });
        }
        Ok(Variant::AssetContentMap(map))
    }

    fn decode_base64(&self, text: &str) -> Result<Vec<u8>, String> {
        let mut stripped = String::with_capacity(text.len());
        for character in text.chars() {
            if !is_xml_whitespace(character) {
                stripped.push(character);
            }
        }
        if !stripped.len().is_multiple_of(4) {
            return Err("Base64 text length is not a multiple of four".to_owned());
        }
        let maximum_encoded = self.options.max_base64_bytes.div_ceil(3).saturating_mul(4);
        if stripped.len() > maximum_encoded {
            return Err(format!(
                "Base64 value decodes to more than {} bytes",
                self.options.max_base64_bytes
            ));
        }
        let decoded = STANDARD
            .decode(stripped.as_bytes())
            .map_err(|error| format!("invalid Base64: {error}"))?;
        if decoded.len() > self.options.max_base64_bytes {
            return Err(format!(
                "Base64 value decodes to more than {} bytes",
                self.options.max_base64_bytes
            ));
        }
        Ok(decoded)
    }

    fn parse_shared_strings(
        &mut self,
        start: &BytesStart<'input>,
        empty: bool,
        offset: usize,
    ) -> Result<(), XmlError> {
        let _ = self.attributes(start, "SharedStrings", offset)?;
        if self.seen_shared_strings {
            return Err(XmlError::DuplicateSharedStrings {
                position: self.position_at(offset),
            });
        }
        self.seen_shared_strings = true;
        if empty {
            return Ok(());
        }
        loop {
            let child_offset = self.offset();
            match self.next_event()? {
                Event::Start(child) => {
                    let name = name_of(&child);
                    match name.as_str() {
                        "SharedString" => {
                            self.parse_shared_string(&child, false, child_offset)?;
                        }
                        other => {
                            self.diagnose(
                                child_offset,
                                format!(
                                    "skipping unknown element <{other}> inside <SharedStrings>"
                                ),
                            );
                            self.skip_element()?;
                        }
                    }
                }
                Event::Empty(child) => {
                    let name = name_of(&child);
                    match name.as_str() {
                        "SharedString" => {
                            self.parse_shared_string(&child, true, child_offset)?;
                        }
                        other => self.diagnose(
                            child_offset,
                            format!("skipping unknown element <{other}> inside <SharedStrings>"),
                        ),
                    }
                }
                Event::End(_) => return Ok(()),
                Event::Text(text) => {
                    self.require_whitespace("SharedStrings", &text.xml10_content(), child_offset)?;
                }
                Event::CData(text) => {
                    self.require_whitespace("SharedStrings", &text.xml10_content(), child_offset)?;
                }
                Event::GeneralRef(general) => {
                    let resolved = self.resolve_general_ref(&general, child_offset)?;
                    self.require_whitespace("SharedStrings", &resolved, child_offset)?;
                }
                Event::Comment(_) | Event::PI(_) => {}
                Event::Decl(_) => {
                    return Err(
                        self.malformed(child_offset, "XML declaration inside <SharedStrings>")
                    );
                }
                Event::DocType(_) => return Err(self.dtd_error(child_offset)),
                Event::Eof => {
                    return Err(self.malformed(child_offset, "missing </SharedStrings>"));
                }
            }
        }
    }

    fn parse_shared_string(
        &mut self,
        start: &BytesStart<'input>,
        empty: bool,
        offset: usize,
    ) -> Result<(), XmlError> {
        let attributes = self.attributes(start, "SharedString", offset)?;
        let key = attribute_value(&attributes, "md5")
            .ok_or_else(|| XmlError::MissingAttribute {
                element: "SharedString".to_owned(),
                attribute: "md5",
                position: self.position_at(offset),
            })?
            .to_owned();
        if key.is_empty() {
            return Err(XmlError::InvalidSharedString {
                message: "the md5 key is empty".to_owned(),
                position: self.position_at(offset),
            });
        }
        if self.shared_strings.contains_key(&key) {
            return Err(XmlError::DuplicateSharedString {
                key,
                position: self.position_at(offset),
            });
        }
        let mut text = String::new();
        if !empty {
            loop {
                let child_offset = self.offset();
                match self.next_event()? {
                    Event::End(_) => break,
                    Event::Text(value) => text.push_str(&value.xml10_content()),
                    Event::CData(value) => text.push_str(&value.xml10_content()),
                    Event::GeneralRef(reference) => {
                        text.push_str(&self.resolve_general_ref(&reference, child_offset)?);
                    }
                    Event::Comment(_) | Event::PI(_) => {}
                    Event::Start(child) => {
                        return Err(XmlError::InvalidSharedString {
                            message: format!(
                                "unexpected child <{}>; expected Base64 text",
                                name_of(&child)
                            ),
                            position: self.position_at(child_offset),
                        });
                    }
                    Event::Empty(child) => {
                        return Err(XmlError::InvalidSharedString {
                            message: format!(
                                "unexpected child <{}>; expected Base64 text",
                                name_of(&child)
                            ),
                            position: self.position_at(child_offset),
                        });
                    }
                    Event::Decl(_) => {
                        return Err(
                            self.malformed(child_offset, "XML declaration inside <SharedString>")
                        );
                    }
                    Event::DocType(_) => return Err(self.dtd_error(child_offset)),
                    Event::Eof => {
                        return Err(self.malformed(child_offset, "missing </SharedString>"));
                    }
                }
            }
        }
        let bytes = self
            .decode_base64(&text)
            .map_err(|message| XmlError::InvalidSharedString {
                message,
                position: self.position_at(offset),
            })?;
        self.shared_strings.insert(key, SharedString::new(bytes));
        Ok(())
    }

    fn resolve_pending(&mut self) -> Result<(), XmlError> {
        for pending in std::mem::take(&mut self.pending_refs) {
            let target = self
                .referents
                .get(&pending.referent)
                .copied()
                .ok_or_else(|| XmlError::DanglingReference {
                    referent: pending.referent,
                    position: self.position_at(pending.offset),
                })?;
            let item = self
                .items
                .get_mut(&pending.item)
                .ok_or_else(|| XmlError::InvalidTree {
                    message: "item vanished while resolving references".to_owned(),
                })?;
            item.properties
                .insert(pending.property, Variant::Ref(Some(target)));
        }
        for pending in std::mem::take(&mut self.pending_contents) {
            let target = self
                .referents
                .get(&pending.referent)
                .copied()
                .ok_or_else(|| XmlError::DanglingReference {
                    referent: pending.referent,
                    position: self.position_at(pending.offset),
                })?;
            let item = self
                .items
                .get_mut(&pending.item)
                .ok_or_else(|| XmlError::InvalidTree {
                    message: "item vanished while resolving content references".to_owned(),
                })?;
            item.properties
                .insert(pending.property, Variant::Content(Content::Object(target)));
        }
        for pending in std::mem::take(&mut self.pending_shared) {
            let value = self
                .shared_strings
                .get(&pending.key)
                .cloned()
                .ok_or_else(|| XmlError::UndefinedSharedString {
                    key: pending.key,
                    position: self.position_at(pending.offset),
                })?;
            let item = self
                .items
                .get_mut(&pending.item)
                .ok_or_else(|| XmlError::InvalidTree {
                    message: "item vanished while resolving shared strings".to_owned(),
                })?;
            let value = if pending.net_asset_ref {
                Variant::NetAssetRef(NetAssetRef(value))
            } else {
                Variant::SharedString(value)
            };
            item.properties.insert(pending.property, value);
        }
        Ok(())
    }
}

fn leaf(element: &Element) -> Result<(), String> {
    if element.children.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "expected text only, found child <{}>",
            element.children[0].name
        ))
    }
}

fn require_whitespace_text(element: &Element) -> Result<(), String> {
    if is_all_whitespace(&element.text) {
        Ok(())
    } else {
        Err(format!(
            "unexpected text {:?}; only child elements are allowed",
            trim_xml_whitespace(&element.text)
        ))
    }
}

fn expect_children<'element>(
    element: &'element Element,
    expected: &[&str],
) -> Result<Vec<&'element Element>, String> {
    require_whitespace_text(element)?;
    let mut slots: Vec<Option<&Element>> = vec![None; expected.len()];
    for child in &element.children {
        let index = expected
            .iter()
            .position(|name| *name == child.name)
            .ok_or_else(|| format!("unexpected child <{}>", child.name))?;
        if slots[index].replace(child).is_some() {
            return Err(format!("duplicate child <{}>", child.name));
        }
    }
    expected
        .iter()
        .enumerate()
        .map(|(index, name)| {
            slots[index]
                .take()
                .ok_or_else(|| format!("missing child <{name}>"))
        })
        .collect()
}

fn vector2(element: &Element) -> Result<Vector2, String> {
    let children = expect_children(element, &["X", "Y"])?;
    Ok(Vector2::new(
        parse_f32(&children[0].text)?,
        parse_f32(&children[1].text)?,
    ))
}

fn vector3(element: &Element) -> Result<Vector3, String> {
    let children = expect_children(element, &["X", "Y", "Z"])?;
    Ok(Vector3::new(
        parse_f32(&children[0].text)?,
        parse_f32(&children[1].text)?,
        parse_f32(&children[2].text)?,
    ))
}

fn cframe(element: &Element) -> Result<CFrame, String> {
    let children = expect_children(
        element,
        &[
            "X", "Y", "Z", "R00", "R01", "R02", "R10", "R11", "R12", "R20", "R21", "R22",
        ],
    )?;
    let value = |index: usize| parse_f32(&children[index].text);
    Ok(CFrame::from_components(
        value(0)?,
        value(1)?,
        value(2)?,
        value(3)?,
        value(4)?,
        value(5)?,
        value(6)?,
        value(7)?,
        value(8)?,
        value(9)?,
        value(10)?,
        value(11)?,
    ))
}

fn color3(element: &Element) -> Result<Variant, String> {
    if element.children.is_empty() {
        let packed = parse_u32(&element.text)?;
        Ok(Variant::Color3(Color3::new(
            f32::from((packed >> 16) as u8) / 255.0,
            f32::from((packed >> 8) as u8) / 255.0,
            f32::from(packed as u8) / 255.0,
        )))
    } else {
        let children = expect_children(element, &["R", "G", "B"])?;
        Ok(Variant::Color3(Color3::new(
            parse_f32(&children[0].text)?,
            parse_f32(&children[1].text)?,
            parse_f32(&children[2].text)?,
        )))
    }
}

fn color3uint8(element: &Element) -> Result<Variant, String> {
    if element.children.is_empty() {
        let packed = parse_u32(&element.text)?;
        Ok(Variant::Color3uint8(Color3uint8 {
            r: (packed >> 16) as u8,
            g: (packed >> 8) as u8,
            b: packed as u8,
        }))
    } else {
        let children = expect_children(element, &["R", "G", "B"])?;
        let component = |index: usize| -> Result<u8, String> {
            let value = parse_u32(&children[index].text)?;
            u8::try_from(value).map_err(|_| format!("colour byte {value} is outside 0..=255"))
        };
        Ok(Variant::Color3uint8(Color3uint8 {
            r: component(0)?,
            g: component(1)?,
            b: component(2)?,
        }))
    }
}

fn number_range(element: &Element) -> Result<Variant, String> {
    leaf(element)?;
    let tokens: Vec<&str> = element.text.split_ascii_whitespace().collect();
    if tokens.len() != 2 {
        return Err(format!(
            "NumberRange needs exactly two numbers, found {}",
            tokens.len()
        ));
    }
    let range = NumberRange::try_new(parse_f32(tokens[0])?, parse_f32(tokens[1])?)
        .map_err(|error| error.to_string())?;
    Ok(Variant::NumberRange(range))
}

fn number_sequence(element: &Element) -> Result<Variant, String> {
    leaf(element)?;
    let tokens: Vec<&str> = element.text.split_ascii_whitespace().collect();
    if !tokens.len().is_multiple_of(3) {
        return Err(format!(
            "NumberSequence token count {} is not a multiple of three",
            tokens.len()
        ));
    }
    if tokens.len() < 6 {
        return Err("NumberSequence needs at least two keypoints".to_owned());
    }
    let mut keypoints = Vec::with_capacity(tokens.len() / 3);
    for group in tokens.as_chunks::<3>().0 {
        keypoints.push(
            NumberSequenceKeypoint::new_with_envelope(
                parse_f32(group[0])?,
                parse_f32(group[1])?,
                parse_f32(group[2])?,
            )
            .map_err(|error| error.to_string())?,
        );
    }
    let sequence = NumberSequence::from_keypoints(keypoints).map_err(|error| error.to_string())?;
    Ok(Variant::NumberSequence(sequence))
}

fn color_sequence(element: &Element) -> Result<Variant, String> {
    leaf(element)?;
    let tokens: Vec<&str> = element.text.split_ascii_whitespace().collect();
    if !tokens.len().is_multiple_of(5) {
        return Err(format!(
            "ColorSequence token count {} is not a multiple of five",
            tokens.len()
        ));
    }
    if tokens.len() < 10 {
        return Err("ColorSequence needs at least two keypoints".to_owned());
    }
    let mut keypoints = Vec::with_capacity(tokens.len() / 5);
    for group in tokens.as_chunks::<5>().0 {
        let time = parse_f32(group[0])?;
        let color = Color3::new(
            parse_f32(group[1])?,
            parse_f32(group[2])?,
            parse_f32(group[3])?,
        );
        // The envelope column is ignored on read, as the format requires.
        let _ = parse_f32(group[4])?;
        keypoints.push(ColorSequenceKeypoint::new(time, color).map_err(|error| error.to_string())?);
    }
    let sequence = ColorSequence::from_keypoints(keypoints).map_err(|error| error.to_string())?;
    Ok(Variant::ColorSequence(sequence))
}

fn unique_id(element: &Element) -> Result<Variant, String> {
    leaf(element)?;
    let text = trim_xml_whitespace(&element.text);
    if text.len() != 32 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("UniqueId must be exactly 32 hexadecimal digits".to_owned());
    }
    let mut bytes = [0_u8; 16];
    for (index, byte) in bytes.iter_mut().enumerate() {
        let pair = &text[index * 2..index * 2 + 2];
        *byte =
            u8::from_str_radix(pair, 16).map_err(|_| format!("invalid UniqueId byte {pair:?}"))?;
    }
    let random = i64::from_be_bytes(bytes[0..8].try_into().map_err(|_| "bad UniqueId")?);
    let time = u32::from_be_bytes(bytes[8..12].try_into().map_err(|_| "bad UniqueId")?);
    let index = u32::from_be_bytes(bytes[12..16].try_into().map_err(|_| "bad UniqueId")?);
    Ok(Variant::UniqueId(UniqueId {
        index,
        time,
        random,
    }))
}

fn font_content(element: &Element) -> Result<Option<String>, String> {
    require_whitespace_text(element)?;
    if element.children.len() != 1 {
        return Err(format!(
            "expected exactly one content child, found {}",
            element.children.len()
        ));
    }
    let child = &element.children[0];
    match child.name.as_str() {
        "url" | "uri" => {
            leaf(child)?;
            Ok(Some(trim_xml_whitespace(&child.text).to_owned()))
        }
        "null" => {
            leaf(child)?;
            Ok(None)
        }
        other => Err(format!("unsupported font content child <{other}>")),
    }
}

fn set_float(slot: &mut Option<f32>, element: &Element) -> Result<(), String> {
    leaf(element)?;
    let value = parse_f32(&element.text)?;
    if slot.replace(value).is_some() {
        Err(format!("duplicate <{}> child", element.name))
    } else {
        Ok(())
    }
}

fn parse_bool(text: &str) -> Result<bool, String> {
    let text = trim_xml_whitespace(text);
    if text.eq_ignore_ascii_case("true") {
        Ok(true)
    } else if text.eq_ignore_ascii_case("false") {
        Ok(false)
    } else {
        Err(format!("expected a boolean, found {text:?}"))
    }
}

fn is_decimal_integer(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = match bytes.first() {
        Some(b'-') => &bytes[1..],
        Some(_) => bytes,
        None => return false,
    };
    !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
}

fn parse_i128(text: &str) -> Result<i128, String> {
    let text = trim_xml_whitespace(text);
    if !is_decimal_integer(text) {
        return Err(format!("expected a decimal integer, found {text:?}"));
    }
    text.parse::<i128>()
        .map_err(|_| format!("integer {text:?} is outside the 128-bit range"))
}

fn parse_i64(text: &str) -> Result<i64, String> {
    let value = parse_i128(text)?;
    i64::try_from(value).map_err(|_| format!("integer {value} is outside the 64-bit range"))
}

fn parse_i32(text: &str) -> Result<i32, String> {
    let value = parse_i128(text)?;
    i32::try_from(value).map_err(|_| format!("integer {value} is outside the 32-bit range"))
}

fn parse_i16(text: &str) -> Result<i16, String> {
    let value = parse_i128(text)?;
    i16::try_from(value).map_err(|_| format!("integer {value} is outside the 16-bit range"))
}

fn parse_u64(text: &str) -> Result<u64, String> {
    let text = trim_xml_whitespace(text);
    if text.starts_with('-') {
        return Err(format!("expected an unsigned integer, found {text:?}"));
    }
    let value = parse_i128(text)?;
    u64::try_from(value).map_err(|_| format!("integer {value} is outside the 64-bit range"))
}

fn parse_u32(text: &str) -> Result<u32, String> {
    let text = trim_xml_whitespace(text);
    if text.starts_with('-') {
        return Err(format!("expected an unsigned integer, found {text:?}"));
    }
    let value = parse_i128(text)?;
    u32::try_from(value).map_err(|_| format!("integer {value} is outside the 32-bit range"))
}

fn is_decimal_float(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0_usize;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        index = 1;
    }
    let mut digits = 0_usize;
    while matches!(bytes.get(index), Some(b'0'..=b'9')) {
        index += 1;
        digits += 1;
    }
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        while matches!(bytes.get(index), Some(b'0'..=b'9')) {
            index += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return false;
    }
    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        index += 1;
        if matches!(bytes.get(index), Some(b'+' | b'-')) {
            index += 1;
        }
        let mut exponent_digits = 0_usize;
        while matches!(bytes.get(index), Some(b'0'..=b'9')) {
            index += 1;
            exponent_digits += 1;
        }
        if exponent_digits == 0 {
            return false;
        }
    }
    index == bytes.len()
}

fn parse_f32(text: &str) -> Result<f32, String> {
    let text = trim_xml_whitespace(text);
    if text.eq_ignore_ascii_case("inf") || text.eq_ignore_ascii_case("+inf") {
        return Ok(f32::INFINITY);
    }
    if text.eq_ignore_ascii_case("-inf") {
        return Ok(f32::NEG_INFINITY);
    }
    if text.eq_ignore_ascii_case("nan") {
        return Ok(f32::NAN);
    }
    if !is_decimal_float(text) {
        return Err(format!("expected a number, found {text:?}"));
    }
    text.parse::<f32>()
        .map_err(|_| format!("invalid 32-bit float {text:?}"))
}

fn parse_f64(text: &str) -> Result<f64, String> {
    let text = trim_xml_whitespace(text);
    if text.eq_ignore_ascii_case("inf") || text.eq_ignore_ascii_case("+inf") {
        return Ok(f64::INFINITY);
    }
    if text.eq_ignore_ascii_case("-inf") {
        return Ok(f64::NEG_INFINITY);
    }
    if text.eq_ignore_ascii_case("nan") {
        return Ok(f64::NAN);
    }
    if !is_decimal_float(text) {
        return Err(format!("expected a number, found {text:?}"));
    }
    text.parse::<f64>()
        .map_err(|_| format!("invalid 64-bit float {text:?}"))
}
