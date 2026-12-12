//! Selector grammar for `StyleRule.Selector`.
//!
//! The grammar is the documented Roblox one: a comma-separated list of complex
//! selectors. A complex selector is a sequence of compound filters joined by
//! the child (`>`) or descendant (`>>`) combinator, where adjacent compounds
//! without a combinator use the descendant relationship. A compound filter may
//! carry a class name, any number of tag (`.Tag`), name (`#Name`), state
//! (`:Hover`), query (`@Name`) filters and a pseudo-instance (`::UICorner`,
//! optionally named with `#Name`).
//!
//! `docs/spec/gui-styles.md` is the behavioural reference.

use std::collections::BTreeSet;
use std::fmt;

use super::StyleState;

/// How a compound filter relates to the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    /// No preceding compound (the first one).
    None,
    /// `>`: a direct child.
    Child,
    /// `>>` or whitespace: a descendant.
    Descendant,
}

/// A pseudo-instance created by a `::Class` filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pseudo {
    /// The `UIComponent` class, for example `UICorner`.
    pub class: String,
    /// The optional instance name from a following `#Name`.
    pub name: Option<String>,
}

/// One compound filter in a complex selector.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compound {
    /// A class name filter such as `Frame`.
    pub class: Option<String>,
    /// Tag filters such as `.ButtonPrimary`.
    pub tags: Vec<String>,
    /// An instance-name filter such as `#ModalFrame`.
    pub name: Option<String>,
    /// State filters such as `:Hover`.
    pub states: Vec<StyleState>,
    /// Query filters such as `@WideContainer`.
    pub queries: Vec<String>,
    /// The pseudo-instance the compound creates.
    pub pseudo: Option<Pseudo>,
}

/// One compound filter and the combinator that joins it to the previous one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// The relationship to the previous part.
    pub combinator: Combinator,
    /// The filters.
    pub compound: Compound,
}

/// One complex selector: a sequence of parts, each related to the previous.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComplexSelector {
    /// The parts, first (outermost) to last (target).
    pub parts: Vec<Part>,
}

/// A parsed selector list: the alternatives of one `Selector` string.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectorList {
    /// The complex selectors.
    pub selectors: Vec<ComplexSelector>,
}

/// A syntax error in a selector string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorError {
    /// A short description naming the problem.
    pub message: String,
    /// The byte offset where the problem was detected.
    pub offset: usize,
}

impl fmt::Display for SelectorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} at offset {}", self.message, self.offset)
    }
}

impl std::error::Error for SelectorError {}

/// Parses a selector that targets a pseudo-instance.
///
/// `Instance:GetStyled` accepts an optional selector for the phantom instance
/// it should read. The documented spelling is a pseudo filter (`"::UICorner"`,
/// `"::UIStroke #Outer"`); a bare class name is also accepted. Returns the last
/// pseudo target in the selector, or `None` when no compound names one.
#[must_use]
pub fn parse_pseudo_selector(selector: &str) -> Option<Pseudo> {
    let selector = selector.trim();
    if selector.is_empty() {
        return None;
    }
    let owned;
    let text = if selector.starts_with("::") || selector.contains("::") {
        selector
    } else {
        owned = format!("::{selector}");
        &owned
    };
    let list = parse(text).ok()?;
    list.selectors
        .iter()
        .flat_map(|complex| complex.parts.iter())
        .filter_map(|part| part.compound.pseudo.clone())
        .next_back()
}

/// Parses a selector string.
///
/// A malformed selector is reported as an error; the caller keeps the rule
/// inert, matching the engine's `SelectorError` behaviour.
pub fn parse(selector: &str) -> Result<SelectorList, SelectorError> {
    let mut list = SelectorList::default();
    for piece in selector.split(',') {
        let piece = piece.trim();
        if piece.is_empty() {
            continue;
        }
        list.selectors.push(parse_complex(piece)?);
    }
    if list.selectors.is_empty() {
        return Err(SelectorError {
            message: "empty selector".to_owned(),
            offset: 0,
        });
    }
    Ok(list)
}

fn parse_complex(source: &str) -> Result<ComplexSelector, SelectorError> {
    let bytes = source.as_bytes();
    let mut parts: Vec<Part> = Vec::new();
    let mut index = 0;
    let mut pending: Option<Combinator> = None;
    let mut pending_queries: Vec<String> = Vec::new();
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() {
            index += 1;
            if pending.is_none() && !parts.is_empty() {
                pending = Some(Combinator::Descendant);
            }
            continue;
        }
        if byte == b'>' {
            index += 1;
            if index < bytes.len() && bytes[index] == b'>' {
                index += 1;
                pending = Some(Combinator::Descendant);
            } else {
                pending = Some(Combinator::Child);
            }
            continue;
        }
        // A pseudo filter with no filters of its own attaches to the previous
        // compound: `.Tag ::UICorner` and `.Tag::UICorner` mean the same.
        if byte == b':' && index + 1 < bytes.len() && bytes[index + 1] == b':' {
            let pseudo = parse_pseudo(source, &mut index)?;
            let attach = match parts.last_mut() {
                Some(part) if pending.is_none() || pending == Some(Combinator::Descendant) => {
                    Some(part)
                }
                _ => None,
            };
            if let Some(part) = attach {
                if part.compound.pseudo.is_some() {
                    return Err(SelectorError {
                        message: "a compound may name only one pseudo-instance".to_owned(),
                        offset: index,
                    });
                }
                part.compound.pseudo = Some(pseudo);
            } else {
                let combinator = pending.take().unwrap_or(Combinator::None);
                parts.push(Part {
                    combinator,
                    compound: Compound {
                        pseudo: Some(pseudo),
                        ..Compound::default()
                    },
                });
            }
            pending = None;
            continue;
        }
        let combinator = pending.take().unwrap_or(Combinator::None);
        let mut compound = Compound::default();
        parse_compound_filters(source, &mut index, &mut compound)?;
        if compound.class.is_none()
            && compound.tags.is_empty()
            && compound.name.is_none()
            && compound.states.is_empty()
            && compound.pseudo.is_none()
        {
            // A query-only filter applies to the next element filter, so
            // `@Wide Frame` reads as a `Frame` gated on the query.
            if !compound.queries.is_empty() {
                pending_queries.append(&mut compound.queries);
                continue;
            }
            return Err(SelectorError {
                message: "empty filter".to_owned(),
                offset: index,
            });
        }
        compound.queries.splice(0..0, pending_queries.drain(..));
        parts.push(Part {
            combinator: if parts.is_empty() {
                Combinator::None
            } else {
                combinator
            },
            compound,
        });
    }
    if pending.is_some() {
        return Err(SelectorError {
            message: "selector ends with a combinator".to_owned(),
            offset: source.len(),
        });
    }
    if !pending_queries.is_empty() {
        if let Some(last) = parts.last_mut() {
            last.compound.queries.append(&mut pending_queries);
        } else {
            return Err(SelectorError {
                message: "query filter without a target".to_owned(),
                offset: source.len(),
            });
        }
    }
    if parts.is_empty() {
        return Err(SelectorError {
            message: "empty selector".to_owned(),
            offset: 0,
        });
    }
    Ok(ComplexSelector { parts })
}

fn parse_compound_filters(
    source: &str,
    index: &mut usize,
    compound: &mut Compound,
) -> Result<(), SelectorError> {
    let bytes = source.as_bytes();
    let mut first = true;
    while *index < bytes.len() {
        let byte = bytes[*index];
        if byte.is_ascii_whitespace() || byte == b'>' || byte == b',' {
            break;
        }
        match byte {
            b'.' => {
                *index += 1;
                let tag = read_identifier(source, index)?;
                compound.tags.push(tag);
            }
            b'#' => {
                *index += 1;
                let name = read_identifier(source, index)?;
                compound.name = Some(name);
            }
            b':' => {
                if *index + 1 < bytes.len() && bytes[*index + 1] == b':' {
                    break;
                }
                *index += 1;
                let state = read_identifier(source, index)?;
                compound
                    .states
                    .push(parse_state(&state).ok_or_else(|| SelectorError {
                        message: format!("unknown state `{state}`"),
                        offset: *index,
                    })?);
            }
            b'@' => {
                *index += 1;
                let query = read_identifier(source, index)?;
                compound.queries.push(query);
            }
            _ => {
                if !first {
                    return Err(SelectorError {
                        message: "unexpected character after a filter".to_owned(),
                        offset: *index,
                    });
                }
                let class = read_identifier(source, index)?;
                compound.class = Some(class);
            }
        }
        first = false;
    }
    Ok(())
}

fn parse_pseudo(source: &str, index: &mut usize) -> Result<Pseudo, SelectorError> {
    // `index` is at the first of the two colons.
    *index += 2;
    let class = read_identifier(source, index)?;
    let bytes = source.as_bytes();
    let mut name = None;
    let saved = *index;
    while *index < bytes.len() && bytes[*index].is_ascii_whitespace() {
        *index += 1;
    }
    if *index < bytes.len() && bytes[*index] == b'#' {
        *index += 1;
        name = Some(read_identifier(source, index)?);
    } else {
        *index = saved;
    }
    Ok(Pseudo { class, name })
}

fn read_identifier(source: &str, index: &mut usize) -> Result<String, SelectorError> {
    let bytes = source.as_bytes();
    let start = *index;
    while *index < bytes.len() {
        let byte = bytes[*index];
        if byte.is_ascii_whitespace() || matches!(byte, b'>' | b',' | b'.' | b'#' | b':' | b'@') {
            break;
        }
        *index += 1;
    }
    if *index == start {
        return Err(SelectorError {
            message: "expected a name".to_owned(),
            offset: start,
        });
    }
    Ok(source[start..*index].to_owned())
}

fn parse_state(name: &str) -> Option<StyleState> {
    Some(match name.to_ascii_lowercase().as_str() {
        "idle" => StyleState::Idle,
        "hover" => StyleState::Hover,
        "press" => StyleState::Press,
        "noninteractable" => StyleState::NonInteractable,
        _ => return None,
    })
}

/// The specificity of one match: the number of name, tag/state and class
/// filters that contributed, used only to break equal-priority ties.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Specificity {
    /// Instance-name filters (`#Name`).
    pub names: u32,
    /// Tag, state and query filters.
    pub classes: u32,
    /// Class-name filters.
    pub types: u32,
}

impl Specificity {
    fn add(&mut self, compound: &Compound) {
        if compound.name.is_some() {
            self.names += 1;
        }
        self.classes += compound.tags.len() as u32
            + compound.states.len() as u32
            + compound.queries.len() as u32
            + u32::from(compound.pseudo.is_some());
        if compound.class.is_some() {
            self.types += 1;
        }
    }
}

/// The result of a successful selector match.
#[derive(Clone, Debug)]
pub(crate) struct Match {
    /// How specific the matched alternative was.
    pub specificity: Specificity,
    /// When the selector's last compound carries a pseudo-instance, the
    /// declaration applies to that phantom instance under the matched node.
    pub pseudo: Option<Pseudo>,
}

/// The tree facts a selector needs while matching.
pub(crate) trait MatchTree {
    /// The parent of a node, or `None` at the root.
    fn parent(&self, node: u64) -> Option<u64>;
    /// The class chain of a node, its own class first.
    fn class_chain(&self, node: u64) -> Option<&[String]>;
    /// The instance name.
    fn name(&self, node: u64) -> Option<&str>;
    /// The CollectionService tags.
    fn tags(&self, node: u64) -> Option<&BTreeSet<String>>;
    /// The current GUI state.
    fn state(&self, node: u64) -> Option<StyleState>;
    /// The active query names of the node itself.
    fn queries(&self, node: u64) -> Option<&BTreeSet<String>>;
}

/// Matches one complex selector against `node`.
pub(crate) fn matches<T: MatchTree>(
    selector: &ComplexSelector,
    tree: &T,
    node: u64,
) -> Option<Match> {
    let last = selector.parts.last()?;
    if !compound_matches(&last.compound, tree, node) {
        return None;
    }
    let mut specificity = Specificity::default();
    let pseudo = last.compound.pseudo.clone();
    specificity.add(&last.compound);
    let mut current = node;
    for index in (0..selector.parts.len().saturating_sub(1)).rev() {
        let next = &selector.parts[index + 1];
        let previous = &selector.parts[index];
        // A pseudo-instance in the middle of a selector means the next part
        // is matched inside a phantom instance. Phantom children are not part
        // of the real tree, so the selector stays inert.
        if previous.compound.pseudo.is_some() {
            return None;
        }
        match next.combinator {
            Combinator::Child => {
                let parent = tree.parent(current)?;
                if !compound_matches(&previous.compound, tree, parent) {
                    return None;
                }
                current = parent;
            }
            Combinator::Descendant | Combinator::None => {
                let mut ancestor = tree.parent(current);
                let mut found = None;
                while let Some(candidate) = ancestor {
                    if compound_matches(&previous.compound, tree, candidate) {
                        found = Some(candidate);
                        break;
                    }
                    ancestor = tree.parent(candidate);
                }
                current = found?;
            }
        }
        specificity.add(&previous.compound);
    }
    Some(Match {
        specificity,
        pseudo,
    })
}

fn compound_matches<T: MatchTree>(compound: &Compound, tree: &T, node: u64) -> bool {
    if let Some(class) = &compound.class {
        let Some(chain) = tree.class_chain(node) else {
            return false;
        };
        if !chain.iter().any(|candidate| candidate == class) {
            return false;
        }
    }
    if let Some(name) = &compound.name
        && tree.name(node) != Some(name.as_str())
    {
        return false;
    }
    if !compound.tags.is_empty() {
        let Some(tags) = tree.tags(node) else {
            return false;
        };
        if !compound.tags.iter().all(|tag| tags.contains(tag.as_str())) {
            return false;
        }
    }
    if !compound.states.is_empty() {
        let Some(state) = tree.state(node) else {
            return false;
        };
        if !compound.states.contains(&state) {
            return false;
        }
    }
    for query in &compound.queries {
        if !query_active(tree, node, query) {
            return false;
        }
    }
    true
}

/// A query filter matches when the node or any ancestor carries an active
/// query with that name. A `StyleQuery` instance activates its parent, and
/// the conditional rules apply to that subtree.
fn query_active<T: MatchTree>(tree: &T, node: u64, query: &str) -> bool {
    let mut current = Some(node);
    while let Some(candidate) = current {
        if let Some(queries) = tree.queries(candidate)
            && queries.contains(query)
        {
            return true;
        }
        current = tree.parent(candidate);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tag_and_class() {
        let list = parse("Frame.Container").unwrap();
        assert_eq!(list.selectors.len(), 1);
        let compound = &list.selectors[0].parts[0].compound;
        assert_eq!(compound.class.as_deref(), Some("Frame"));
        assert_eq!(compound.tags, vec!["Container"]);
    }

    #[test]
    fn parses_comma_separated_alternatives() {
        let list = parse("ImageLabel, TextLabel").unwrap();
        assert_eq!(list.selectors.len(), 2);
        assert_eq!(
            list.selectors[1].parts[0].compound.class.as_deref(),
            Some("TextLabel")
        );
    }

    #[test]
    fn parses_child_and_descendant_combinators() {
        let list = parse(".Menu > TextButton >> .Label").unwrap();
        let parts = &list.selectors[0].parts;
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[1].combinator, Combinator::Child);
        assert_eq!(parts[2].combinator, Combinator::Descendant);
    }

    #[test]
    fn parses_state_query_and_pseudo() {
        let list = parse("Frame.Container:Hover@Wide::UICorner #layer").unwrap();
        let compound = &list.selectors[0].parts[0].compound;
        assert_eq!(compound.states, vec![StyleState::Hover]);
        assert_eq!(compound.queries, vec!["Wide"]);
        let pseudo = compound.pseudo.as_ref().unwrap();
        assert_eq!(pseudo.class, "UICorner");
        assert_eq!(pseudo.name.as_deref(), Some("layer"));
    }

    #[test]
    fn space_before_pseudo_attaches_to_previous_compound() {
        let list = parse(".text-size-defaults ::UIPadding").unwrap();
        let parts = &list.selectors[0].parts;
        assert_eq!(parts.len(), 1);
        assert_eq!(
            parts[0].compound.pseudo.as_ref().map(|p| p.class.as_str()),
            Some("UIPadding")
        );
    }

    #[test]
    fn selector_lists_and_pseudo_fallback() {
        let list =
            parse(".text-size-defaults ::UIPadding, .text-size-defaults > UIPadding").unwrap();
        assert_eq!(list.selectors.len(), 2);
        assert!(list.selectors[0].parts[0].compound.pseudo.is_some());
        assert_eq!(list.selectors[1].parts.len(), 2);
        assert_eq!(list.selectors[1].parts[1].combinator, Combinator::Child);
        assert_eq!(
            list.selectors[1].parts[1].compound.class.as_deref(),
            Some("UIPadding")
        );
    }

    #[test]
    fn rejects_empty_and_malformed_selectors() {
        assert!(parse("").is_err());
        assert!(parse("Frame >").is_err());
        assert!(parse("Frame:Bogus").is_err());
        assert!(parse("::").is_err());
    }
}
