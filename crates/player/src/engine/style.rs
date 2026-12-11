//! Maps the DOM's style instances onto `rbx-gui`'s style catalog.
//!
//! A `StyleSheet` is authored by scripts as ordinary instances: the rules are
//! child `StyleRule` instances and the tokens are instance attributes.
//! `rbx-gui::style` owns selector matching, the cascade and token resolution;
//! this module discovers the style instances in a tree, feeds the engine a
//! description of every matchable instance, then applies the result at the
//! point where the renderer reads an instance property.
//!
//! A `StyleRule`'s property map is stored by `rbx-script` as reserved
//! attributes on the rule; [`rbx_script::rule_properties`] decodes it again.
//! The renderer overlays a style value only when the instance has not set the
//! property itself. Because the DOM materialises class defaults, "set
//! itself" means the stored value differs from the reflected default.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rbx_dom::Instance;
use rbx_gui::style::{
    ResolvedStyle, StyleCatalog, StyleDerive, StyleLink, StyleNode, StyleRule, StyleSheet,
    StyleState,
};
use rbx_variant::{Variant, VariantType};

/// The properties the host writes back while laying the GUI out or while
/// running pointer interaction. They are engine-owned, so comparing them with
/// their class default must not mark them as user overrides.
const ENGINE_OWNED: [&str; 10] = [
    "AbsolutePosition",
    "AbsoluteSize",
    "AbsoluteRotation",
    "TextBounds",
    "AbsoluteCanvasSize",
    "GuiState",
    "HasFocus",
    "SelectionRect2D",
    "ClippedRect",
    "RawRect2D",
];

/// A pseudo-instance the renderer creates because a style rule selected it.
#[derive(Clone, Debug)]
pub(crate) struct SyntheticPseudo {
    /// The `UIComponent` class name.
    pub class: String,
    /// The optional instance name from a `::Class #Name` filter.
    pub name: Option<String>,
    /// The effective properties.
    pub properties: BTreeMap<String, Variant>,
}

/// The style state of one GUI tree.
#[derive(Debug, Default)]
pub(crate) struct StyleResolver {
    resolved: ResolvedStyle,
    overlays: HashMap<u64, BTreeMap<String, Variant>>,
    synthetic: HashMap<u64, Vec<SyntheticPseudo>>,
    explicit: HashMap<u64, BTreeSet<String>>,
    active: bool,
}

impl StyleResolver {
    /// An empty resolver that applies no style.
    pub(crate) fn empty() -> Self {
        Self::default()
    }

    /// Builds a resolver by discovering the style instances above `roots`.
    pub(crate) fn from_roots(roots: &[Instance]) -> Self {
        let Some(root) = roots.first() else {
            return Self::empty();
        };
        let mut top = root.clone();
        while let Some(parent) = top.parent() {
            top = parent;
        }
        Self::from_tree(&top)
    }

    /// Builds a resolver from one tree root.
    pub(crate) fn from_tree(root: &Instance) -> Self {
        let database = rbx_reflection::database();
        let mut build = Build::default();
        walk(root, &mut build);
        if build.links.is_empty() || build.sheets.is_empty() {
            return Self::empty();
        }
        let mut catalog = StyleCatalog::new();
        for sheet in build.sheets {
            catalog.insert_sheet(sheet);
        }
        for link in &build.links {
            catalog.add_link(*link);
        }
        let mut explicit: HashMap<u64, BTreeSet<String>> = HashMap::new();
        for (id, instance) in &build.instances {
            let class = instance.class_name();
            let mut names = BTreeSet::new();
            for (name, value) in instance.properties() {
                if ENGINE_OWNED.contains(&name.as_str()) {
                    continue;
                }
                let is_default = database
                    .default_value(&class, &name)
                    .is_some_and(|default| default == value);
                if !is_default {
                    names.insert(name);
                }
            }
            explicit.insert(*id, names.clone());
            if let Some(node) = build.nodes.get_mut(id) {
                node.explicit = names;
            }
        }
        for node in build.nodes.into_values() {
            catalog.insert_node(node);
        }
        for (parent, names) in build.query_names {
            if let Some(node) = catalog.nodes.get_mut(&parent) {
                node.queries.extend(names);
            }
        }
        if catalog.is_empty() {
            return Self::empty();
        }
        let resolved = catalog.resolve();
        let mut overlays: HashMap<u64, BTreeMap<String, Variant>> = HashMap::new();
        let mut synthetic: HashMap<u64, Vec<SyntheticPseudo>> = HashMap::new();
        for (id, instance) in &build.instances {
            for pseudo in resolved.pseudo_instances(*id) {
                let real = instance.children().into_iter().find(|child| {
                    let class = child.class_name();
                    if !database.is_a(&class, pseudo.class) {
                        return false;
                    }
                    match pseudo.name {
                        Some(name) => child.name() == name,
                        None => true,
                    }
                });
                if let Some(real) = real {
                    overlays.entry(real.referent().get()).or_default().extend(
                        pseudo
                            .properties
                            .iter()
                            .map(|(name, value)| (name.clone(), value.clone())),
                    );
                } else if renderable_pseudo(pseudo.class) {
                    synthetic.entry(*id).or_default().push(SyntheticPseudo {
                        class: pseudo.class.to_owned(),
                        name: pseudo.name.map(str::to_owned),
                        properties: pseudo
                            .properties
                            .iter()
                            .map(|(name, value)| (name.clone(), value.clone()))
                            .collect(),
                    });
                }
            }
        }
        let active = !resolved.is_empty() || !overlays.is_empty() || !synthetic.is_empty();
        Self {
            resolved,
            overlays,
            synthetic,
            explicit,
            active,
        }
    }

    /// The style value of one property, unless the instance set it itself.
    pub(crate) fn effective(&self, instance: &Instance, name: &str) -> Option<Variant> {
        if !self.active {
            return None;
        }
        let id = instance.referent().get();
        if let Some(value) = self.overlays.get(&id).and_then(|values| values.get(name))
            && !self.is_explicit(id, name)
        {
            return Some(coerce_property(&instance.class_name(), name, value.clone()));
        }
        self.resolved
            .object(id)
            .and_then(|values| values.get(name))
            .map(|value| coerce_property(&instance.class_name(), name, value.clone()))
    }

    /// The effective value of a property: the style overlay first, then the
    /// stored value.
    pub(crate) fn property(&self, instance: &Instance, name: &str) -> Option<Variant> {
        self.effective(instance, name)
            .or_else(|| instance.get_property(name))
    }

    fn is_explicit(&self, id: u64, name: &str) -> bool {
        self.explicit
            .get(&id)
            .is_some_and(|names| names.contains(name))
    }

    /// The phantom instances a style rule created under `instance`.
    pub(crate) fn synthetic(&self, instance: &Instance) -> &[SyntheticPseudo] {
        self.synthetic
            .get(&instance.referent().get())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

fn renderable_pseudo(class: &str) -> bool {
    matches!(
        class,
        "UICorner"
            | "UIStroke"
            | "UIPadding"
            | "UIListLayout"
            | "UIGridLayout"
            | "UITableLayout"
            | "UIPageLayout"
            | "UIScale"
            | "UISizeConstraint"
            | "UIAspectRatioConstraint"
            | "UITextSizeConstraint"
            | "UIFlexItem"
            | "UIGradient"
    )
}

/// A deterministic node identity for a phantom instance.
pub(crate) fn synthetic_node_id(owner: u64, class: &str, name: Option<&str>) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in owner.to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for byte in class.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if let Some(name) = name {
        for byte in name.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash | (1 << 63)
}

/// Coerces a style value to the declared type of `class`.`name`.
///
/// Style script values are generic Luau numbers, which arrive as `Float64`;
/// a reflected `Int32` or `Float32` property must receive the declared tag.
fn coerce_property(class: &str, name: &str, value: Variant) -> Variant {
    let Some(property) = rbx_reflection::database().property(class, name) else {
        return value;
    };
    let rbx_reflection::PropertyValueType::Variant(expected) = &property.value_type else {
        return value;
    };
    let expected = *expected;
    match (expected, value) {
        (VariantType::Int32, Variant::Float64(number)) => Variant::Int32(number as i32),
        (VariantType::Int32, Variant::Float32(number)) => Variant::Int32(number as i32),
        (VariantType::Int32, Variant::Int64(number)) => Variant::Int32(number as i32),
        (VariantType::Int64, Variant::Float64(number)) => Variant::Int64(number as i64),
        (VariantType::Int64, Variant::Float32(number)) => Variant::Int64(number as i64),
        (VariantType::Int64, Variant::Int32(number)) => Variant::Int64(i64::from(number)),
        (VariantType::Float32, Variant::Float64(number)) => Variant::Float32(number as f32),
        (VariantType::Float32, Variant::Int32(number)) => Variant::Float32(number as f32),
        (VariantType::Float32, Variant::Int64(number)) => Variant::Float32(number as f32),
        (VariantType::Float64, Variant::Float32(number)) => Variant::Float64(f64::from(number)),
        (VariantType::Float64, Variant::Int32(number)) => Variant::Float64(f64::from(number)),
        (VariantType::Float64, Variant::Int64(number)) => Variant::Float64(number as f64),
        (VariantType::Bool, Variant::Int32(number)) => Variant::Bool(number != 0),
        (VariantType::String, Variant::ContentId(value)) => Variant::String(value.0),
        (_, value) => value,
    }
}

/// A typed view over an instance's effective property values.
///
/// The view layers the style overlay, the stored value and the class default
/// exactly as the renderer reads them, and works for a synthetic modifier
/// that has no DOM instance at all.
#[derive(Clone, Copy)]
pub(crate) struct EffectiveProperties<'a> {
    resolver: Option<&'a StyleResolver>,
    instance: Option<&'a Instance>,
    synthetic: Option<(&'a str, &'a BTreeMap<String, Variant>)>,
}

impl<'a> EffectiveProperties<'a> {
    /// The properties of a DOM instance with the style overlay.
    pub(crate) fn new(instance: &'a Instance, resolver: &'a StyleResolver) -> Self {
        Self {
            resolver: Some(resolver),
            instance: Some(instance),
            synthetic: None,
        }
    }

    /// The properties of a phantom modifier created by a style rule.
    pub(crate) fn synthetic(class: &'a str, properties: &'a BTreeMap<String, Variant>) -> Self {
        Self {
            resolver: None,
            instance: None,
            synthetic: Some((class, properties)),
        }
    }

    /// The raw effective value.
    pub(crate) fn get(&self, name: &str) -> Option<Variant> {
        if let Some((class, properties)) = self.synthetic {
            return properties
                .get(name)
                .map(|value| coerce_property(class, name, value.clone()));
        }
        let instance = self.instance?;
        match self.resolver {
            Some(resolver) => resolver.property(instance, name),
            None => instance.get_property(name),
        }
    }

    /// A value read through the loader path, for engine-owned mirrors such as
    /// `HasFocus` that the script-facing read filter hides.
    pub(crate) fn get_for_load(&self, name: &str) -> Option<Variant> {
        if self.synthetic.is_some() {
            return self.get(name);
        }
        let instance = self.instance?;
        match self.resolver {
            Some(resolver) => resolver
                .effective(instance, name)
                .or_else(|| instance.get_property_for_load(name)),
            None => instance.get_property_for_load(name),
        }
    }

    /// A boolean property.
    pub(crate) fn bool(&self, name: &str) -> Option<bool> {
        match self.get(name)? {
            Variant::Bool(value) => Some(value),
            _ => None,
        }
    }

    /// An integer property.
    pub(crate) fn i32(&self, name: &str) -> Option<i32> {
        match self.get(name)? {
            Variant::Int32(value) => Some(value),
            Variant::Int64(value) => i32::try_from(value).ok(),
            Variant::Float32(value) => Some(value as i32),
            Variant::Float64(value) => Some(value as i32),
            _ => None,
        }
    }

    /// A float property.
    pub(crate) fn f32(&self, name: &str) -> Option<f32> {
        match self.get(name)? {
            Variant::Float32(value) => Some(value),
            Variant::Float64(value) => Some(value as f32),
            Variant::Int32(value) => Some(value as f32),
            _ => None,
        }
    }

    /// A colour property.
    pub(crate) fn color3(&self, name: &str) -> Option<rbx_math::Color3> {
        match self.get(name)? {
            Variant::Color3(value) => Some(value),
            _ => None,
        }
    }

    /// An enum property.
    pub(crate) fn enum_value(&self, name: &str) -> Option<u32> {
        match self.get(name)? {
            Variant::Enum(rbx_variant::EnumValue(value)) => Some(value),
            Variant::Int32(value) => u32::try_from(value).ok(),
            Variant::Float64(value) => Some(value as u32),
            _ => None,
        }
    }

    /// A string property.
    pub(crate) fn string(&self, name: &str) -> Option<String> {
        match self.get(name)? {
            Variant::String(value) => Some(value),
            _ => None,
        }
    }

    /// A `UDim` property.
    pub(crate) fn udim(&self, name: &str) -> Option<rbx_math::UDim> {
        match self.get(name)? {
            Variant::UDim(value) => Some(value),
            _ => None,
        }
    }

    /// A `UDim2` property.
    pub(crate) fn udim2(&self, name: &str) -> Option<rbx_math::UDim2> {
        match self.get(name)? {
            Variant::UDim2(value) => Some(value),
            _ => None,
        }
    }

    /// A `Vector2` property.
    pub(crate) fn vector2(&self, name: &str) -> Option<rbx_math::Vector2> {
        match self.get(name)? {
            Variant::Vector2(value) => Some(value),
            _ => None,
        }
    }

    /// A `Rect` property.
    pub(crate) fn rect(&self, name: &str) -> Option<rbx_math::Rect> {
        match self.get(name)? {
            Variant::Rect(value) => Some(value),
            _ => None,
        }
    }

    /// A font property.
    pub(crate) fn font(&self, name: &str) -> Option<rbx_variant::Font> {
        match self.get(name)? {
            Variant::Font(value) => Some(value),
            _ => None,
        }
    }

    /// A colour sequence.
    pub(crate) fn color_sequence(&self, name: &str) -> Option<rbx_math::ColorSequence> {
        match self.get(name)? {
            Variant::ColorSequence(value) => Some(value),
            _ => None,
        }
    }

    /// A number sequence.
    pub(crate) fn number_sequence(&self, name: &str) -> Option<rbx_math::NumberSequence> {
        match self.get(name)? {
            Variant::NumberSequence(value) => Some(value),
            _ => None,
        }
    }

    /// A `Ref` property.
    pub(crate) fn reference(&self, name: &str) -> Option<rbx_variant::Ref> {
        match self.get(name)? {
            Variant::Ref(value) => value,
            _ => None,
        }
    }
}

/// The incremental state of one discovery walk.
#[derive(Default)]
struct Build {
    sheets: Vec<StyleSheet>,
    links: Vec<StyleLink>,
    nodes: BTreeMap<u64, StyleNode>,
    instances: BTreeMap<u64, Instance>,
    query_names: HashMap<u64, BTreeSet<String>>,
}

fn walk(instance: &Instance, build: &mut Build) {
    let class = instance.class_name();
    let database = rbx_reflection::database();
    if class == "StyleSheet" {
        build.sheets.push(collect_sheet(instance));
    }
    if class == "StyleLink"
        && let (Some(root), Some(Variant::Ref(Some(sheet)))) = (
            instance.parent(),
            instance.get_property_for_load("StyleSheet"),
        )
    {
        build.links.push(StyleLink {
            root: root.referent().get(),
            sheet: sheet.get(),
        });
        ensure_path(&root, build);
    }
    if class == "StyleQuery"
        && let Some(parent) = instance.parent()
        && let Some(name) = query_name(instance)
        && query_active(instance)
    {
        ensure_path(&parent, build);
        build
            .query_names
            .entry(parent.referent().get())
            .or_default()
            .insert(name);
    }
    let is_gui = database.is_a(&class, "GuiObject");
    let is_component = database.is_a(&class, "UIComponent");
    let is_layer = database.is_a(&class, "LayerCollector");
    if is_gui || is_component || is_layer {
        build
            .instances
            .insert(instance.referent().get(), instance.clone());
        ensure_path(instance, build);
    }
    for child in instance.children() {
        walk(&child, build);
    }
}

/// Adds `instance` and its ancestors as selector nodes.
///
/// Discovery visits every instance, but only the ancestor paths of renderable
/// nodes, links and queries become part of the selector tree; Workspace
/// geometry and script containers cost no per-frame matching.
fn ensure_path(instance: &Instance, build: &mut Build) {
    let id = instance.referent().get();
    if build.nodes.contains_key(&id) {
        return;
    }
    if let Some(parent) = instance.parent() {
        ensure_path(&parent, build);
    }
    build.nodes.insert(id, make_node(instance));
}

fn make_node(instance: &Instance) -> StyleNode {
    let class = instance.class_name();
    let database = rbx_reflection::database();
    let chain: Vec<String> = database
        .inheritance_chain(&class)
        .map(|class| class.name.clone())
        .collect();
    let state = match instance.get_property_for_load("GuiState") {
        Some(Variant::Enum(rbx_variant::EnumValue(value))) => StyleState::from_u32(value),
        Some(Variant::Int32(value)) => StyleState::from_u32(value as u32),
        _ => StyleState::default(),
    };
    StyleNode {
        id: instance.referent().get(),
        parent: instance.parent().map(|parent| parent.referent().get()),
        class,
        class_chain: chain,
        name: instance.name(),
        tags: instance.tags().into_iter().collect(),
        state,
        queries: BTreeSet::new(),
        attributes: BTreeMap::new(),
        explicit: BTreeSet::new(),
    }
}

fn collect_sheet(instance: &Instance) -> StyleSheet {
    let mut sheet = StyleSheet {
        id: instance.referent().get(),
        ..StyleSheet::default()
    };
    for (name, value) in instance.attributes() {
        sheet.attributes.insert(name, value);
    }
    let mut order = 0u64;
    for child in instance.children() {
        match child.class_name().as_str() {
            "StyleRule" => sheet.rules.push(collect_rule(&child, &mut order)),
            "StyleDerive" => {
                let Some(Variant::Ref(Some(sheet_ref))) = child.get_property_for_load("StyleSheet")
                else {
                    continue;
                };
                let priority = match child.get_property_for_load("Priority") {
                    Some(Variant::Int32(value)) => value,
                    Some(Variant::Float64(value)) => value as i32,
                    _ => 0,
                };
                sheet.derives.push(StyleDerive {
                    sheet: sheet_ref.get(),
                    priority,
                });
            }
            _ => {}
        }
    }
    sheet
}

fn collect_rule(instance: &Instance, order: &mut u64) -> StyleRule {
    *order += 1;
    let mut rule = StyleRule {
        selector: match instance.get_property_for_load("Selector") {
            Some(Variant::String(value)) => value,
            _ => String::new(),
        },
        priority: match instance.get_property_for_load("Priority") {
            Some(Variant::Int32(value)) => value,
            Some(Variant::Float64(value)) => value as i32,
            _ => 0,
        },
        order: *order,
        attributes: BTreeMap::new(),
        properties: rbx_script::rule_properties(instance),
        children: Vec::new(),
    };
    for (name, value) in instance.attributes() {
        rule.attributes.insert(name, value);
    }
    for child in instance.children() {
        if child.class_name() == "StyleRule" {
            rule.children.push(collect_rule(&child, order));
        }
    }
    rule
}

fn query_name(instance: &Instance) -> Option<String> {
    let name = instance.name();
    (!name.is_empty()).then_some(name)
}

fn query_active(instance: &Instance) -> bool {
    let Some(parent) = instance.parent() else {
        return false;
    };
    let Some(Variant::Vector2(size)) = parent.get_property_for_load("AbsoluteSize") else {
        return false;
    };
    let mut active = false;
    if let Some(Variant::Vector2(min)) = instance.get_property_for_load("MinSize") {
        active = true;
        if size.x < min.x || size.y < min.y {
            return false;
        }
    }
    if let Some(Variant::Vector2(max)) = instance.get_property_for_load("MaxSize") {
        active = true;
        if size.x > max.x || size.y > max.y {
            return false;
        }
    }
    if let Some(Variant::NumberRange(range)) = instance.get_property_for_load("AspectRatioRange") {
        active = true;
        if size.y <= 0.0 {
            return false;
        }
        let ratio = size.x / size.y;
        if ratio < range.min() || ratio >= range.max() {
            return false;
        }
    }
    active
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom::Dom;

    fn rule(
        dom: &Dom,
        sheet: &Instance,
        selector: &str,
        priority: i32,
        properties: &[(&str, Variant)],
    ) {
        let rule = dom.new_instance("StyleRule").expect("rule");
        rule.load_property("Selector", Variant::String(selector.to_owned()))
            .expect("selector");
        rule.load_property("Priority", Variant::Int32(priority))
            .expect("priority");
        let mut map = BTreeMap::new();
        for (name, value) in properties {
            map.insert((*name).to_owned(), value.clone());
        }
        rule.load_property(
            "PropertiesSerialize",
            Variant::BinaryString(rbx_script::encode_rule_properties(&map).expect("encode")),
        )
        .expect("properties");
        rule.set_parent(Some(sheet)).expect("rule parent");
    }

    fn fixture() -> (Dom, Instance, Instance) {
        let dom = Dom::with_reflection();
        let screen = dom.new_instance("ScreenGui").expect("screen");
        let frame = dom.new_instance("Frame").expect("frame");
        frame.set_parent(Some(&screen)).expect("frame parent");
        let sheet = dom.new_instance("StyleSheet").expect("sheet");
        sheet.set_parent(Some(&screen)).expect("sheet parent");
        let link = dom.new_instance("StyleLink").expect("link");
        link.load_property("StyleSheet", Variant::Ref(Some(sheet.referent())))
            .expect("sheet ref");
        link.set_parent(Some(&screen)).expect("link parent");
        frame
            .load_property("BackgroundTransparency", Variant::Float32(0.0))
            .expect("transparency");
        (dom, screen, frame)
    }

    #[test]
    fn style_values_overlay_stored_defaults() {
        let (dom, screen, frame) = fixture();
        let sheet = screen
            .find_first_child_of_class("StyleSheet")
            .expect("sheet");
        rule(
            &dom,
            &sheet,
            ".Button",
            0,
            &[("BackgroundTransparency", Variant::Float64(0.5))],
        );
        frame.add_tag("Button").expect("tag");
        let resolver = StyleResolver::from_tree(&screen);
        assert_eq!(
            resolver.property(&frame, "BackgroundTransparency"),
            Some(Variant::Float32(0.5)),
            "the style overlay is coerced to the declared Float32 type"
        );
    }

    #[test]
    fn explicit_values_win_over_the_style() {
        let (dom, screen, frame) = fixture();
        let sheet = screen
            .find_first_child_of_class("StyleSheet")
            .expect("sheet");
        rule(
            &dom,
            &sheet,
            ".Button",
            0,
            &[("BackgroundTransparency", Variant::Float64(0.5))],
        );
        frame.add_tag("Button").expect("tag");
        frame
            .load_property("BackgroundTransparency", Variant::Float32(0.25))
            .expect("override");
        let resolver = StyleResolver::from_tree(&screen);
        assert_eq!(
            resolver.property(&frame, "BackgroundTransparency"),
            Some(Variant::Float32(0.25))
        );
    }

    #[test]
    fn tokens_resolve_from_sheet_attributes() {
        let (dom, screen, frame) = fixture();
        let sheet = screen
            .find_first_child_of_class("StyleSheet")
            .expect("sheet");
        sheet
            .set_attribute(
                "Color",
                Variant::Color3(rbx_math::Color3::new(0.2, 0.4, 0.8)),
            )
            .expect("token");
        rule(
            &dom,
            &sheet,
            ".Button",
            0,
            &[("BackgroundColor3", Variant::String("$Color".to_owned()))],
        );
        frame.add_tag("Button").expect("tag");
        let resolver = StyleResolver::from_tree(&screen);
        assert_eq!(
            resolver.property(&frame, "BackgroundColor3"),
            Some(Variant::Color3(rbx_math::Color3::new(0.2, 0.4, 0.8)))
        );
    }

    #[test]
    fn pseudo_instances_are_synthesised_unless_a_real_one_exists() {
        let (dom, screen, frame) = fixture();
        let sheet = screen
            .find_first_child_of_class("StyleSheet")
            .expect("sheet");
        rule(
            &dom,
            &sheet,
            ".Button::UICorner",
            0,
            &[(
                "CornerRadius",
                Variant::UDim(rbx_math::UDim::new(0.0, 12.0)),
            )],
        );
        frame.add_tag("Button").expect("tag");
        let resolver = StyleResolver::from_tree(&screen);
        let pseudo = resolver.synthetic(&frame);
        assert_eq!(pseudo.len(), 1);
        assert_eq!(pseudo[0].class, "UICorner");
        assert_eq!(
            pseudo[0].properties.get("CornerRadius"),
            Some(&Variant::UDim(rbx_math::UDim::new(0.0, 12.0)))
        );

        let real = dom.new_instance("UICorner").expect("corner");
        real.set_parent(Some(&frame)).expect("corner parent");
        let resolver = StyleResolver::from_tree(&screen);
        assert!(resolver.synthetic(&frame).is_empty());
        assert_eq!(
            resolver.property(&real, "CornerRadius"),
            Some(Variant::UDim(rbx_math::UDim::new(0.0, 12.0)))
        );
    }

    #[test]
    fn links_apply_to_the_nearest_subtree() {
        let (dom, screen, frame) = fixture();
        let sheet = screen
            .find_first_child_of_class("StyleSheet")
            .expect("sheet");
        rule(
            &dom,
            &sheet,
            ".Button",
            0,
            &[("BackgroundTransparency", Variant::Float64(0.4))],
        );
        frame.add_tag("Button").expect("tag");
        let inner_sheet = dom.new_instance("StyleSheet").expect("inner sheet");
        inner_sheet.set_parent(Some(&screen)).expect("inner parent");
        rule(
            &dom,
            &inner_sheet,
            ".Button",
            0,
            &[("BackgroundTransparency", Variant::Float64(0.2))],
        );
        let link = dom.new_instance("StyleLink").expect("inner link");
        link.load_property("StyleSheet", Variant::Ref(Some(inner_sheet.referent())))
            .expect("ref");
        link.set_parent(Some(&frame)).expect("link parent");
        let resolver = StyleResolver::from_tree(&screen);
        assert_eq!(
            resolver.property(&frame, "BackgroundTransparency"),
            Some(Variant::Float32(0.2)),
            "the inner link wins for its subtree"
        );
    }

    #[test]
    fn live_tree_changes_recompute() {
        let (dom, screen, frame) = fixture();
        let sheet = screen
            .find_first_child_of_class("StyleSheet")
            .expect("sheet");
        rule(
            &dom,
            &sheet,
            ".Button",
            0,
            &[("BackgroundTransparency", Variant::Float64(0.4))],
        );
        let resolver = StyleResolver::from_tree(&screen);
        assert_eq!(
            resolver.property(&frame, "BackgroundTransparency"),
            Some(Variant::Float32(0.0)),
            "an untagged instance keeps its stored value"
        );
        frame.add_tag("Button").expect("tag");
        let resolver = StyleResolver::from_tree(&screen);
        assert_eq!(
            resolver.property(&frame, "BackgroundTransparency"),
            Some(Variant::Float32(0.4))
        );
        let rule = sheet.find_first_child_of_class("StyleRule").expect("rule");
        let mut map = BTreeMap::new();
        map.insert("BackgroundTransparency".to_owned(), Variant::Float64(0.9));
        rule.load_property(
            "PropertiesSerialize",
            Variant::BinaryString(rbx_script::encode_rule_properties(&map).unwrap()),
        )
        .expect("updated rule");
        let resolver = StyleResolver::from_tree(&screen);
        assert_eq!(
            resolver.property(&frame, "BackgroundTransparency"),
            Some(Variant::Float32(0.9))
        );
    }

    #[test]
    fn rule_property_codec_round_trips() {
        let mut map = BTreeMap::new();
        map.insert("Bool".to_owned(), Variant::Bool(true));
        map.insert("Int".to_owned(), Variant::Int32(-3));
        map.insert("Float".to_owned(), Variant::Float64(1.5));
        map.insert("Text".to_owned(), Variant::String("$Token".to_owned()));
        map.insert(
            "Color".to_owned(),
            Variant::Color3(rbx_math::Color3::new(0.1, 0.2, 0.3)),
        );
        map.insert(
            "Radius".to_owned(),
            Variant::UDim(rbx_math::UDim::new(0.5, 2.0)),
        );
        map.insert(
            "Size".to_owned(),
            Variant::UDim2(rbx_math::UDim2::new(0.0, 10.0, 1.0, 0.0)),
        );
        map.insert("Enum".to_owned(), Variant::Enum(rbx_variant::EnumValue(3)));
        map.insert(
            "Font".to_owned(),
            Variant::Font(rbx_variant::Font {
                family: "rbxasset://fonts/families/BuilderSans.json".to_owned(),
                weight: 500,
                style: rbx_variant::FontStyle::Italic,
                cached_face_id: None,
            }),
        );
        let bytes = rbx_script::encode_rule_properties(&map).expect("encode");
        assert_eq!(rbx_script::decode_rule_properties(&bytes), map);
    }
}
