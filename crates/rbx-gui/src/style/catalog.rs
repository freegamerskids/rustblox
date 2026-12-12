//! Style sheet aggregation, token resolution and cascade.
//!
//! The types mirror the script-visible classes: a [`StyleSheet`] holds
//! [`StyleRule`]s and derives, a [`StyleLink`] attaches a sheet to a subtree,
//! and each styled instance is a [`StyleNode`]. [`StyleCatalog::resolve`]
//! produces the effective per-instance property maps that a renderer overlays
//! on the stored instance properties.
//!
//! `docs/spec/gui-styles.md` is the behavioural reference. The model is
//! deliberately independent of `rbx-dom`: the caller supplies class chains,
//! tags, state and attributes, then maps the result back onto its instances.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use rbx_variant::Variant;

use super::selector::{self, ComplexSelector, MatchTree, SelectorError, Specificity};

/// The stable identity of a styled instance, style sheet or link root.
pub type StyleId = u64;

/// The interactive state of a `GuiObject`, matching `Enum.GuiState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StyleState {
    /// The default state.
    #[default]
    Idle,
    /// The pointer is over the object.
    Hover,
    /// The object is pressed.
    Press,
    /// The object cannot be interacted with.
    NonInteractable,
}

impl StyleState {
    /// Maps an `Enum.GuiState` numeric value.
    pub fn from_u32(value: u32) -> Self {
        match value {
            1 => Self::Hover,
            2 => Self::Press,
            3 => Self::NonInteractable,
            _ => Self::Idle,
        }
    }
}

/// One instance a selector can match.
#[derive(Clone, Debug, Default)]
pub struct StyleNode {
    /// Stable identity, normally the instance referent.
    pub id: StyleId,
    /// The parent identity, or `None` at the tree root.
    pub parent: Option<StyleId>,
    /// The class name, for example `Frame`.
    pub class: String,
    /// The class and its ancestors, own class first. A class selector matches
    /// any entry.
    pub class_chain: Vec<String>,
    /// `Instance.Name`.
    pub name: String,
    /// `CollectionService` tags, used by `.Tag` filters.
    pub tags: BTreeSet<String>,
    /// The current `Enum.GuiState`.
    pub state: StyleState,
    /// The names of active queries on this instance. A `StyleQuery` instance
    /// activates its parent's name; children inherit the activation through
    /// ancestor matching.
    pub queries: BTreeSet<String>,
    /// Token definitions stored on the instance, for a rule that defines its
    /// own attributes.
    pub attributes: BTreeMap<String, Variant>,
    /// Property names the instance overrides itself. A styled value never
    /// replaces an explicit value.
    pub explicit: BTreeSet<String>,
}

/// One `StyleRule`, including its nested child rules.
#[derive(Clone, Debug, Default)]
pub struct StyleRule {
    /// The raw `Selector` string.
    pub selector: String,
    /// The `Priority` property; higher wins.
    pub priority: i32,
    /// A stable document-order key, assigned by the caller.
    pub order: u64,
    /// Token definitions stored on the rule.
    pub attributes: BTreeMap<String, Variant>,
    /// The styled properties.
    pub properties: BTreeMap<String, Variant>,
    /// Nested child rules. A child selector without a leading state or pseudo
    /// filter is merged as a descendant; `:State` and `::Pseudo` attach to the
    /// parent.
    pub children: Vec<StyleRule>,
}

/// One `StyleDerive`.
#[derive(Clone, Debug)]
pub struct StyleDerive {
    /// The derived sheet.
    pub sheet: StyleId,
    /// `StyleDerive.Priority`; higher wins when several derives define the
    /// same rule or token.
    pub priority: i32,
}

/// One `StyleSheet`.
#[derive(Clone, Debug, Default)]
pub struct StyleSheet {
    /// Stable identity, normally the instance referent.
    pub id: StyleId,
    /// Token definitions, stored as instance attributes.
    pub attributes: BTreeMap<String, Variant>,
    /// Top-level rules in document order.
    pub rules: Vec<StyleRule>,
    /// Derived sheets.
    pub derives: Vec<StyleDerive>,
}

/// One `StyleLink`: the sheet applies to the link parent's subtree.
#[derive(Clone, Copy, Debug)]
pub struct StyleLink {
    /// The instance the link is parented to.
    pub root: StyleId,
    /// The linked sheet.
    pub sheet: StyleId,
}

/// The instances and sheets of one tree.
#[derive(Clone, Debug, Default)]
pub struct StyleCatalog {
    /// Sheets keyed by identity.
    pub sheets: BTreeMap<StyleId, StyleSheet>,
    /// Links in document order.
    pub links: Vec<StyleLink>,
    /// Matchable instances keyed by identity.
    pub nodes: BTreeMap<StyleId, StyleNode>,
}

/// A pseudo-instance created by a style rule.
#[derive(Clone, Debug)]
pub struct PseudoInstance<'a> {
    /// The `UIComponent` class, for example `UICorner`.
    pub class: &'a str,
    /// The optional instance name.
    pub name: Option<&'a str>,
    /// The effective properties.
    pub properties: &'a BTreeMap<String, Variant>,
}

/// The effective style values for one tree.
#[derive(Clone, Debug, Default)]
pub struct ResolvedStyle {
    objects: BTreeMap<StyleId, BTreeMap<String, Variant>>,
    pseudo: BTreeMap<(StyleId, String, Option<String>), BTreeMap<String, Variant>>,
    /// Rules whose selector failed to parse, with the diagnostic a script
    /// would see through `StyleRule.SelectorError`.
    errors: Vec<(StyleId, SelectorError)>,
}

impl ResolvedStyle {
    /// The effective properties of one instance.
    pub fn object(&self, id: StyleId) -> Option<&BTreeMap<String, Variant>> {
        self.objects.get(&id)
    }

    /// The effective properties of one named or unnamed pseudo-instance.
    pub fn pseudo(
        &self,
        owner: StyleId,
        class: &str,
        name: Option<&str>,
    ) -> Option<&BTreeMap<String, Variant>> {
        self.pseudo
            .get(&(owner, class.to_owned(), name.map(str::to_owned)))
    }

    /// Every pseudo-instance declared under one instance.
    pub fn pseudo_instances(&self, owner: StyleId) -> Vec<PseudoInstance<'_>> {
        let start = (owner, String::new(), None);
        self.pseudo
            .range(start..)
            .take_while(|((candidate, _, _), _)| *candidate == owner)
            .map(|((_, class, name), properties)| PseudoInstance {
                class,
                name: name.as_deref(),
                properties,
            })
            .collect()
    }

    /// The winning style value of one instance property, without the
    /// instance's own value. `None` when no rule sets it.
    pub fn styled_value(&self, owner: StyleId, property: &str) -> Option<&Variant> {
        self.objects
            .get(&owner)
            .and_then(|values| values.get(property))
    }

    /// The winning style value of one pseudo-instance property.
    pub fn pseudo_value(
        &self,
        owner: StyleId,
        class: &str,
        name: Option<&str>,
        property: &str,
    ) -> Option<&Variant> {
        self.pseudo(owner, class, name)
            .and_then(|values| values.get(property))
    }

    /// Every instance identity with an effective style map.
    pub fn object_ids(&self) -> impl Iterator<Item = StyleId> + '_ {
        self.objects.keys().copied()
    }

    /// Every pseudo-instance with its owner and effective style map.
    pub fn all_pseudo_instances(&self) -> impl Iterator<Item = (StyleId, PseudoInstance<'_>)> {
        self.pseudo
            .iter()
            .map(|((owner, class, name), properties)| {
                (
                    *owner,
                    PseudoInstance {
                        class,
                        name: name.as_deref(),
                        properties,
                    },
                )
            })
    }

    /// Whether any style value applies to the instance.
    pub fn is_styled(&self, id: StyleId) -> bool {
        self.objects.contains_key(&id)
    }

    /// Whether the resolution produced no effective value at all.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.pseudo.is_empty()
    }

    /// The selector errors seen while resolving, keyed by the rule identity.
    pub fn errors(&self) -> &[(StyleId, SelectorError)] {
        &self.errors
    }
}

/// One pseudo-instance target: owner, class, optional name and property.
type PseudoTarget = (StyleId, String, Option<String>, String);

/// The winning declaration per key.
type Declarations<K> = BTreeMap<K, (DeclarationKey, Variant)>;

/// The cascade key of one declaration. Larger wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct DeclarationKey {
    priority: i32,
    specificity: Specificity,
    source_rank: i64,
    order: u64,
}

impl StyleCatalog {
    /// Creates an empty catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces a sheet.
    pub fn insert_sheet(&mut self, sheet: StyleSheet) {
        self.sheets.insert(sheet.id, sheet);
    }

    /// Adds a link.
    pub fn add_link(&mut self, link: StyleLink) {
        self.links.push(link);
    }

    /// Inserts or replaces a matchable instance.
    pub fn insert_node(&mut self, node: StyleNode) {
        self.nodes.insert(node.id, node);
    }

    /// Whether the catalog has any sheet linked into a tree.
    pub fn is_empty(&self) -> bool {
        self.links.is_empty() || self.sheets.is_empty()
    }

    /// Computes the effective properties of every styled instance.
    pub fn resolve(&self) -> ResolvedStyle {
        let mut resolved = ResolvedStyle::default();
        if self.is_empty() {
            return resolved;
        }
        let mut links_by_root: BTreeMap<StyleId, Vec<StyleId>> = BTreeMap::new();
        for link in &self.links {
            if self.sheets.contains_key(&link.sheet) {
                links_by_root.entry(link.root).or_default().push(link.sheet);
            }
        }
        if links_by_root.is_empty() {
            return resolved;
        }
        let mut compiled: BTreeMap<StyleId, CompiledChain<'_>> = BTreeMap::new();
        let tree = NodeTree { catalog: self };
        let mut declarations: Declarations<(StyleId, String)> = BTreeMap::new();
        let mut errors: Vec<(StyleId, SelectorError)> = Vec::new();
        let mut pseudo_declarations: Declarations<PseudoTarget> = BTreeMap::new();
        for node in self.nodes.values() {
            let Some(chain_sheet) = nearest_link(&links_by_root, self, node.id) else {
                continue;
            };
            let chain = match compiled.entry(chain_sheet) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let chain = self.compile_chain(chain_sheet);
                    entry.insert(chain)
                }
            };
            for rule in &chain.rules {
                for selector in &rule.selectors {
                    let Some(matched) = selector::matches(selector, &tree, node.id) else {
                        continue;
                    };
                    let declaration_key = DeclarationKey {
                        priority: rule.priority,
                        specificity: matched.specificity,
                        source_rank: rule.source_rank,
                        order: rule.order,
                    };
                    let scopes = rule.scopes.as_slice();
                    match &matched.pseudo {
                        Some(pseudo) => {
                            for (name, value) in &rule.properties {
                                let Some(value) = resolve_value(value, scopes) else {
                                    continue;
                                };
                                let target = (
                                    node.id,
                                    pseudo.class.clone(),
                                    pseudo.name.clone(),
                                    name.clone(),
                                );
                                update_declaration(
                                    &mut pseudo_declarations,
                                    target,
                                    declaration_key,
                                    value,
                                );
                            }
                        }
                        None => {
                            for (name, value) in &rule.properties {
                                if node.explicit.contains(name) {
                                    continue;
                                }
                                let Some(value) = resolve_value(value, scopes) else {
                                    continue;
                                };
                                update_declaration(
                                    &mut declarations,
                                    (node.id, name.clone()),
                                    declaration_key,
                                    value,
                                );
                            }
                        }
                    }
                }
            }
        }
        for ((id, name), (_, value)) in declarations {
            resolved.objects.entry(id).or_default().insert(name, value);
        }
        for chain in compiled.values() {
            errors.extend(chain.errors.iter().cloned());
        }
        resolved.errors = errors;
        for ((owner, class, name, property), (_, value)) in pseudo_declarations {
            resolved
                .pseudo
                .entry((owner, class, name))
                .or_default()
                .insert(property, value);
        }
        resolved
    }

    /// Compiles the rule list of one link chain.
    ///
    /// The chain is the linked sheet followed by its derives in descending
    /// `StyleDerive.Priority` order, depth first. Rules from a nearer sheet
    /// outrank rules from a derived sheet at the same priority and
    /// specificity.
    fn compile_chain(&self, base: StyleId) -> CompiledChain<'_> {
        let mut precedence = Vec::new();
        let mut seen = BTreeSet::new();
        self.collect_precedence(base, &mut precedence, &mut seen);
        let rank = |sheet: StyleId| -> i64 {
            precedence
                .iter()
                .position(|candidate| *candidate == sheet)
                .map(|position| (precedence.len() - position) as i64)
                .unwrap_or(i64::MIN)
        };
        let mut rules: Vec<CompiledRule<'_>> = Vec::new();
        let mut errors: Vec<(StyleId, SelectorError)> = Vec::new();
        for sheet_id in &precedence {
            let Some(sheet) = self.sheets.get(sheet_id) else {
                continue;
            };
            let scopes = self.token_scopes(*sheet_id);
            let mut order = 0u64;
            for rule in &sheet.rules {
                self.flatten_rule(
                    rule,
                    None,
                    &mut order,
                    rank(*sheet_id),
                    &scopes,
                    &mut rules,
                    &mut errors,
                );
            }
        }
        CompiledChain { rules, errors }
    }

    fn collect_precedence(
        &self,
        sheet: StyleId,
        out: &mut Vec<StyleId>,
        seen: &mut BTreeSet<StyleId>,
    ) {
        if !seen.insert(sheet) {
            return;
        }
        let Some(sheet_data) = self.sheets.get(&sheet) else {
            return;
        };
        out.push(sheet);
        let mut derives: Vec<&StyleDerive> = sheet_data.derives.iter().collect();
        derives.sort_by_key(|derive| std::cmp::Reverse(derive.priority));
        for derive in derives {
            self.collect_precedence(derive.sheet, out, seen);
        }
    }

    /// The token lookup order for one sheet: its own attributes, then its
    /// derives in descending priority order.
    fn token_scopes(&self, sheet: StyleId) -> Vec<StyleId> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        self.collect_token_scopes(sheet, &mut out, &mut seen);
        out
    }

    fn collect_token_scopes(
        &self,
        sheet: StyleId,
        out: &mut Vec<StyleId>,
        seen: &mut BTreeSet<StyleId>,
    ) {
        if !seen.insert(sheet) || out.len() > 64 {
            return;
        }
        let Some(sheet_data) = self.sheets.get(&sheet) else {
            return;
        };
        out.push(sheet);
        let mut derives: Vec<&StyleDerive> = sheet_data.derives.iter().collect();
        derives.sort_by_key(|derive| std::cmp::Reverse(derive.priority));
        for derive in derives {
            self.collect_token_scopes(derive.sheet, out, seen);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn flatten_rule<'a>(
        &'a self,
        rule: &'a StyleRule,
        parent_selector: Option<&str>,
        order: &mut u64,
        source_rank: i64,
        scopes: &[StyleId],
        out: &mut Vec<CompiledRule<'a>>,
        errors: &mut Vec<(StyleId, SelectorError)>,
    ) {
        *order += 1;
        let merged = merge_selector(parent_selector, &rule.selector);
        let mut token_scopes: Vec<&BTreeMap<String, Variant>> = Vec::new();
        token_scopes.push(&rule.attributes);
        for sheet in scopes {
            if let Some(sheet) = self.sheets.get(sheet) {
                token_scopes.push(&sheet.attributes);
            }
        }
        match selector::parse(&merged) {
            Ok(list) => {
                if list.selectors.is_empty() {
                    errors.push((
                        rule.order,
                        SelectorError {
                            message: "empty selector".to_owned(),
                            offset: 0,
                        },
                    ));
                } else {
                    out.push(CompiledRule {
                        selectors: list.selectors,
                        priority: rule.priority,
                        source_rank,
                        order: rule.order.max(*order),
                        properties: rule.properties.clone(),
                        scopes: token_scopes,
                    });
                }
            }
            Err(error) => errors.push((rule.order, error)),
        }
        for child in &rule.children {
            self.flatten_rule(
                child,
                Some(&merged),
                order,
                source_rank,
                scopes,
                out,
                errors,
            );
        }
    }
}

struct CompiledChain<'a> {
    rules: Vec<CompiledRule<'a>>,
    errors: Vec<(StyleId, SelectorError)>,
}

struct CompiledRule<'a> {
    selectors: Vec<ComplexSelector>,
    priority: i32,
    source_rank: i64,
    order: u64,
    properties: BTreeMap<String, Variant>,
    scopes: Vec<&'a BTreeMap<String, Variant>>,
}

struct NodeTree<'a> {
    catalog: &'a StyleCatalog,
}

impl MatchTree for NodeTree<'_> {
    fn parent(&self, node: StyleId) -> Option<StyleId> {
        self.catalog.nodes.get(&node).and_then(|node| node.parent)
    }

    fn class_chain(&self, node: StyleId) -> Option<&[String]> {
        self.catalog
            .nodes
            .get(&node)
            .map(|node| node.class_chain.as_slice())
    }

    fn name(&self, node: StyleId) -> Option<&str> {
        self.catalog.nodes.get(&node).map(|node| node.name.as_str())
    }

    fn tags(&self, node: StyleId) -> Option<&BTreeSet<String>> {
        self.catalog.nodes.get(&node).map(|node| &node.tags)
    }

    fn state(&self, node: StyleId) -> Option<StyleState> {
        self.catalog.nodes.get(&node).map(|node| node.state)
    }

    fn queries(&self, node: StyleId) -> Option<&BTreeSet<String>> {
        self.catalog.nodes.get(&node).map(|node| &node.queries)
    }
}

/// The nearest ancestor (including the node itself) that carries a link.
fn nearest_link(
    links_by_root: &BTreeMap<StyleId, Vec<StyleId>>,
    catalog: &StyleCatalog,
    node: StyleId,
) -> Option<StyleId> {
    let mut current = Some(node);
    while let Some(candidate) = current {
        if let Some(sheets) = links_by_root.get(&candidate) {
            // Only one sheet applies to a tree. When a tree carries several
            // links, the last one in document order wins.
            return sheets.last().copied();
        }
        current = catalog.nodes.get(&candidate).and_then(|node| node.parent);
    }
    None
}

fn update_declaration<K: Ord>(
    declarations: &mut BTreeMap<K, (DeclarationKey, Variant)>,
    key: K,
    declaration: DeclarationKey,
    value: Variant,
) {
    match declarations.get(&key) {
        Some((existing, _)) if *existing >= declaration => {}
        _ => {
            declarations.insert(key, (declaration, value));
        }
    }
}

/// Merges a nested rule selector onto its parent's selector.
pub(crate) fn merge_selector(parent: Option<&str>, child: &str) -> String {
    let Some(parent) = parent else {
        return child.trim().to_owned();
    };
    let child = child.trim();
    if child.is_empty() {
        return parent.to_owned();
    }
    if child.starts_with(':') {
        format!("{parent}{child}")
    } else {
        format!("{parent} {child}")
    }
}

/// Resolves a property value through the `$Token` chain.
///
/// The first scope that defines a token wins. A token value may itself be a
/// `$Token` string. An unresolved token drops the declaration.
fn resolve_value(value: &Variant, scopes: &[&BTreeMap<String, Variant>]) -> Option<Variant> {
    let mut current = value.clone();
    for _ in 0..16 {
        let Variant::String(text) = &current else {
            return Some(current);
        };
        let Some(name) = text.strip_prefix('$') else {
            return Some(current);
        };
        let mut found = None;
        for scope in scopes {
            if let Some(value) = scope.get(name) {
                found = Some(value.clone());
                break;
            }
        }
        current = found?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: StyleId, parent: Option<StyleId>, class: &str) -> StyleNode {
        StyleNode {
            id,
            parent,
            class: class.to_owned(),
            class_chain: vec![class.to_owned(), "Instance".to_owned()],
            name: class.to_owned(),
            ..StyleNode::default()
        }
    }

    fn rule(selector: &str, priority: i32, properties: &[(&str, Variant)]) -> StyleRule {
        StyleRule {
            selector: selector.to_owned(),
            priority,
            properties: properties
                .iter()
                .map(|(name, value)| ((*name).to_owned(), value.clone()))
                .collect(),
            ..StyleRule::default()
        }
    }

    fn sheet(id: StyleId, rules: Vec<StyleRule>) -> StyleSheet {
        StyleSheet {
            id,
            rules,
            ..StyleSheet::default()
        }
    }

    #[test]
    fn matches_class_tag_and_child() {
        let mut catalog = StyleCatalog::new();
        let mut root = node(1, None, "ScreenGui");
        root.tags.insert("Root".to_owned());
        let mut child = node(2, Some(1), "Frame");
        child.tags.insert("ButtonPrimary".to_owned());
        catalog.insert_node(root);
        catalog.insert_node(child);
        catalog.insert_sheet(sheet(
            10,
            vec![rule(
                ".Root > Frame.ButtonPrimary",
                0,
                &[("Size", Variant::Float64(10.0))],
            )],
        ));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert_eq!(
            resolved.object(2).and_then(|values| values.get("Size")),
            Some(&Variant::Float64(10.0))
        );
        assert!(resolved.object(1).is_none());
    }

    #[test]
    fn descendant_combinator_walks_ancestors() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        catalog.insert_node(node(2, Some(1), "Frame"));
        let mut leaf = node(3, Some(2), "TextLabel");
        leaf.tags.insert("Label".to_owned());
        catalog.insert_node(leaf);
        let mut root = node(4, Some(1), "Frame");
        root.tags.insert("Menu".to_owned());
        catalog.insert_node(root);
        catalog.insert_sheet(sheet(
            10,
            vec![rule(
                ".Menu >> .Label",
                0,
                &[("TextSize", Variant::Float64(12.0))],
            )],
        ));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert!(resolved.object(2).is_none());
        let mut leaf2 = node(5, Some(4), "TextLabel");
        leaf2.tags.insert("Label".to_owned());
        catalog.insert_node(leaf2);
        let resolved = catalog.resolve();
        assert_eq!(
            resolved.object(5).and_then(|values| values.get("TextSize")),
            Some(&Variant::Float64(12.0))
        );
    }

    #[test]
    fn priority_then_order_decides_a_conflict() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        let mut frame = node(2, Some(1), "Frame");
        frame.tags.insert("Tag".to_owned());
        catalog.insert_node(frame);
        let mut rules = vec![
            rule(".Tag", 1, &[("Size", Variant::Float64(1.0))]),
            rule(".Tag", 5, &[("Size", Variant::Float64(2.0))]),
            rule(".Tag", 5, &[("Size", Variant::Float64(3.0))]),
        ];
        rules[0].order = 1;
        rules[1].order = 2;
        rules[2].order = 3;
        catalog.insert_sheet(sheet(10, rules));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert_eq!(
            resolved.object(2).and_then(|values| values.get("Size")),
            Some(&Variant::Float64(3.0))
        );
    }

    #[test]
    fn explicit_property_wins_over_a_style() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        let mut frame = node(2, Some(1), "Frame");
        frame.tags.insert("Tag".to_owned());
        frame.explicit.insert("Size".to_owned());
        catalog.insert_node(frame);
        catalog.insert_sheet(sheet(
            10,
            vec![rule(".Tag", 1, &[("Size", Variant::Float64(42.0))])],
        ));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert!(resolved.object(2).is_none());
    }

    #[test]
    fn tokens_resolve_through_derives() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        let mut frame = node(2, Some(1), "Frame");
        frame.tags.insert("Tag".to_owned());
        catalog.insert_node(frame);
        let mut tokens = StyleSheet {
            id: 11,
            ..StyleSheet::default()
        };
        tokens
            .attributes
            .insert("Gold".to_owned(), Variant::String("#ffcc00".to_owned()));
        let mut theme = StyleSheet {
            id: 12,
            ..StyleSheet::default()
        };
        theme.attributes.insert(
            "ButtonColor".to_owned(),
            Variant::String("$Gold".to_owned()),
        );
        theme.derives.push(StyleDerive {
            sheet: 11,
            priority: 0,
        });
        let mut design = sheet(
            10,
            vec![rule(
                ".Tag",
                0,
                &[(
                    "BackgroundColor3",
                    Variant::String("$ButtonColor".to_owned()),
                )],
            )],
        );
        design.derives.push(StyleDerive {
            sheet: 12,
            priority: 0,
        });
        catalog.insert_sheet(tokens);
        catalog.insert_sheet(theme);
        catalog.insert_sheet(design);
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert_eq!(
            resolved
                .object(2)
                .and_then(|values| values.get("BackgroundColor3")),
            Some(&Variant::String("#ffcc00".to_owned()))
        );
    }

    #[test]
    fn derive_priority_orders_tokens_and_rules() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        let mut frame = node(2, Some(1), "Frame");
        frame.tags.insert("Tag".to_owned());
        catalog.insert_node(frame);
        let mut low = StyleSheet {
            id: 11,
            ..StyleSheet::default()
        };
        low.attributes
            .insert("Color".to_owned(), Variant::String("low".to_owned()));
        low.rules
            .push(rule(".Tag", 0, &[("Size", Variant::Float64(1.0))]));
        let mut high = StyleSheet {
            id: 12,
            ..StyleSheet::default()
        };
        high.attributes
            .insert("Color".to_owned(), Variant::String("high".to_owned()));
        high.rules
            .push(rule(".Tag", 0, &[("Size", Variant::Float64(2.0))]));
        let mut design = sheet(
            10,
            vec![rule(
                ".Tag",
                0,
                &[("BackgroundColor3", Variant::String("$Color".to_owned()))],
            )],
        );
        design.derives.push(StyleDerive {
            sheet: 11,
            priority: 0,
        });
        design.derives.push(StyleDerive {
            sheet: 12,
            priority: 5,
        });
        catalog.insert_sheet(low);
        catalog.insert_sheet(high);
        catalog.insert_sheet(design);
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert_eq!(
            resolved
                .object(2)
                .and_then(|values| values.get("BackgroundColor3")),
            Some(&Variant::String("high".to_owned()))
        );
        assert_eq!(
            resolved.object(2).and_then(|values| values.get("Size")),
            Some(&Variant::Float64(2.0)),
            "the higher-priority derive's rule wins the tie"
        );
    }

    #[test]
    fn pseudo_instances_accumulate() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        let mut frame = node(2, Some(1), "Frame");
        frame.tags.insert("Tag".to_owned());
        catalog.insert_node(frame);
        catalog.insert_sheet(sheet(
            10,
            vec![
                rule(
                    ".Tag ::UICorner",
                    0,
                    &[("CornerRadius", Variant::String("$Radius".to_owned()))],
                ),
                rule(".Tag::UIStroke", 0, &[("Thickness", Variant::Float64(2.0))]),
            ],
        ));
        // The token scope needs a definition.
        if let Some(sheet) = catalog.sheets.get_mut(&10) {
            sheet
                .attributes
                .insert("Radius".to_owned(), Variant::Float64(12.0));
        }
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert_eq!(
            resolved
                .pseudo(2, "UICorner", None)
                .and_then(|values| values.get("CornerRadius")),
            Some(&Variant::Float64(12.0))
        );
        assert_eq!(
            resolved
                .pseudo(2, "UIStroke", None)
                .and_then(|values| values.get("Thickness")),
            Some(&Variant::Float64(2.0))
        );
        assert_eq!(resolved.pseudo_instances(2).len(), 2);
    }

    #[test]
    fn custom_pseudo_names_are_distinct() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        let mut frame = node(2, Some(1), "Frame");
        frame.tags.insert("Tag".to_owned());
        catalog.insert_node(frame);
        catalog.insert_sheet(sheet(
            10,
            vec![
                rule(
                    ".Tag ::UIShadow #near",
                    0,
                    &[("Transparency", Variant::Float64(0.2))],
                ),
                rule(
                    ".Tag ::UIShadow #far",
                    0,
                    &[("Transparency", Variant::Float64(0.8))],
                ),
            ],
        ));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert_eq!(
            resolved
                .pseudo(2, "UIShadow", Some("near"))
                .and_then(|values| values.get("Transparency")),
            Some(&Variant::Float64(0.2))
        );
        assert_eq!(
            resolved
                .pseudo(2, "UIShadow", Some("far"))
                .and_then(|values| values.get("Transparency")),
            Some(&Variant::Float64(0.8))
        );
    }

    #[test]
    fn state_and_query_filters_use_live_node_state() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        let mut button = node(2, Some(1), "TextButton");
        button.tags.insert("Button".to_owned());
        catalog.insert_node(button);
        catalog.insert_sheet(sheet(
            10,
            vec![
                rule(
                    ".Button:Hover",
                    0,
                    &[("BackgroundTransparency", Variant::Float64(0.5))],
                ),
                rule(
                    ".Button:Press",
                    0,
                    &[("BackgroundTransparency", Variant::Float64(0.25))],
                ),
                rule(
                    "@Wide .Button",
                    0,
                    &[("Size", Variant::String("wide".to_owned()))],
                ),
            ],
        ));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        assert!(catalog.resolve().object(2).is_none());
        if let Some(button) = catalog.nodes.get_mut(&2) {
            button.state = StyleState::Hover;
            button.queries.insert("Wide".to_owned());
        }
        let resolved = catalog.resolve();
        let values = resolved.object(2).expect("hovered and wide");
        assert_eq!(
            values.get("BackgroundTransparency"),
            Some(&Variant::Float64(0.5))
        );
        assert_eq!(
            values.get("Size"),
            Some(&Variant::String("wide".to_owned()))
        );
        if let Some(button) = catalog.nodes.get_mut(&2) {
            button.state = StyleState::Press;
        }
        let resolved = catalog.resolve();
        assert_eq!(
            resolved
                .object(2)
                .and_then(|values| values.get("BackgroundTransparency")),
            Some(&Variant::Float64(0.25)),
            "live state changes recompute"
        );
    }

    #[test]
    fn nested_rules_merge_selectors() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        catalog.insert_node(node(2, Some(1), "Frame"));
        let mut menu = node(3, Some(2), "Frame");
        menu.name = "MenuFrame".to_owned();
        catalog.insert_node(menu);
        let mut button = node(4, Some(3), "TextButton");
        button.tags.insert("Button".to_owned());
        catalog.insert_node(button);
        let mut root = rule("#MenuFrame", 0, &[("Size", Variant::Float64(100.0))]);
        let mut child = rule(
            "> TextButton.Button",
            0,
            &[("Size", Variant::Float64(80.0))],
        );
        child.children.push(rule(
            ":Hover",
            0,
            &[("BackgroundTransparency", Variant::Float64(0.5))],
        ));
        root.children.push(child);
        catalog.insert_sheet(sheet(10, vec![root]));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert_eq!(
            resolved.object(3).and_then(|values| values.get("Size")),
            Some(&Variant::Float64(100.0))
        );
        assert_eq!(
            resolved.object(4).and_then(|values| values.get("Size")),
            Some(&Variant::Float64(80.0))
        );
        if let Some(button) = catalog.nodes.get_mut(&4) {
            button.state = StyleState::Hover;
        }
        let resolved = catalog.resolve();
        assert_eq!(
            resolved
                .object(4)
                .and_then(|values| values.get("BackgroundTransparency")),
            Some(&Variant::Float64(0.5)),
            "a nested :State attaches to the merged last compound"
        );
    }

    #[test]
    fn links_choose_the_nearest_root() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        catalog.insert_node(node(2, Some(1), "Frame"));
        let mut frame = node(3, Some(2), "Frame");
        frame.tags.insert("Tag".to_owned());
        catalog.insert_node(frame);
        catalog.insert_sheet(sheet(
            10,
            vec![rule(".Tag", 0, &[("Size", Variant::Float64(1.0))])],
        ));
        catalog.insert_sheet(sheet(
            11,
            vec![rule(".Tag", 0, &[("Size", Variant::Float64(2.0))])],
        ));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        catalog.add_link(StyleLink { root: 2, sheet: 11 });
        let resolved = catalog.resolve();
        assert_eq!(
            resolved.object(3).and_then(|values| values.get("Size")),
            Some(&Variant::Float64(2.0))
        );
    }

    #[test]
    fn unresolved_tokens_drop_the_declaration() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        let mut frame = node(2, Some(1), "Frame");
        frame.tags.insert("Tag".to_owned());
        catalog.insert_node(frame);
        catalog.insert_sheet(sheet(
            10,
            vec![rule(
                ".Tag",
                0,
                &[("Size", Variant::String("$Missing".to_owned()))],
            )],
        ));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        assert!(catalog.resolve().object(2).is_none());
    }

    #[test]
    fn malformed_selectors_are_reported_and_inert() {
        let mut catalog = StyleCatalog::new();
        catalog.insert_node(node(1, None, "ScreenGui"));
        let mut frame = node(2, Some(1), "Frame");
        frame.tags.insert("Tag".to_owned());
        catalog.insert_node(frame);
        let mut bad = rule(".Tag:", 0, &[("Size", Variant::Float64(9.0))]);
        bad.order = 7;
        catalog.insert_sheet(sheet(10, vec![bad]));
        catalog.add_link(StyleLink { root: 1, sheet: 10 });
        let resolved = catalog.resolve();
        assert!(resolved.object(2).is_none());
        assert_eq!(resolved.errors().len(), 1);
        assert_eq!(resolved.errors()[0].0, 7);
    }
}
