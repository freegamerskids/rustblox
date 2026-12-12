//! Roblox UI style sheets.
//!
//! Roblox styles are declared by `StyleSheet`, `StyleRule`, `StyleLink`,
//! `StyleDerive` and `StyleQuery` instances and applied to the `GuiObject`
//! tree they are linked to. This module is the pure engine half: it parses
//! selectors, orders declarations by priority and specificity, resolves
//! `$Token` values through a sheet's derive chain, and reports the effective
//! properties for every instance and phantom `UIComponent`.
//!
//! It deliberately knows nothing about `rbx-dom` or the script host. A caller
//! assembles a [`StyleCatalog`] from its own tree and overlays the
//! [`ResolvedStyle`] maps when it reads instance properties. The behavioural
//! contract is `docs/spec/gui-styles.md`.
//!
//! ```
//! use rbx_gui::style::{StyleCatalog, StyleLink, StyleNode, StyleRule, StyleSheet};
//! use rbx_variant::Variant;
//!
//! let mut catalog = StyleCatalog::new();
//! catalog.insert_node(StyleNode {
//!     id: 1,
//!     class: "ScreenGui".to_owned(),
//!     class_chain: vec!["ScreenGui".to_owned()],
//!     ..StyleNode::default()
//! });
//! catalog.insert_node(StyleNode {
//!     id: 2,
//!     parent: Some(1),
//!     class: "Frame".to_owned(),
//!     class_chain: vec!["Frame".to_owned()],
//!     tags: ["Panel".to_owned()].into(),
//!     ..StyleNode::default()
//! });
//! catalog.insert_sheet(StyleSheet {
//!     id: 10,
//!     rules: vec![StyleRule {
//!         selector: ".Panel".to_owned(),
//!         properties: [("Size".to_owned(), Variant::String("$PanelSize".to_owned()))]
//!             .into(),
//!         ..StyleRule::default()
//!     }],
//!     attributes: [("PanelSize".to_owned(), Variant::Float64(240.0))].into(),
//!     derives: Vec::new(),
//! });
//! catalog.add_link(StyleLink { root: 1, sheet: 10 });
//! let resolved = catalog.resolve();
//! assert_eq!(
//!     resolved.object(2).and_then(|values| values.get("Size")),
//!     Some(&Variant::Float64(240.0))
//! );
//! ```

mod catalog;
mod selector;

pub use catalog::{
    PseudoInstance, ResolvedStyle, StyleCatalog, StyleDerive, StyleId, StyleLink, StyleNode,
    StyleRule, StyleSheet, StyleState,
};
pub use selector::{
    Combinator, ComplexSelector, Compound, Part, Pseudo, SelectorError, SelectorList, Specificity,
    parse_pseudo_selector,
};

/// Parses a `StyleRule.Selector` string.
///
/// An error means the rule is inert; the script-visible diagnostic is
/// `StyleRule.SelectorError`.
pub fn parse_selector(selector: &str) -> Result<SelectorList, SelectorError> {
    selector::parse(selector)
}
