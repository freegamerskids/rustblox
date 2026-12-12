//! The selector grammar behind `Instance:QueryDescendants`.
//!
//! The public class reference
//! (`https://create.roblox.com/docs/reference/engine/classes/Instance#QueryDescendants`)
//! documents the supported selectors:
//!
//! - `ClassName` matches by `Object:IsA` relationship;
//! - `.Tag` matches a `CollectionService` tag;
//! - `#Name` matches `Instance.Name`;
//! - `[property = value]` matches a property value (`boolean`, number or
//!   string literals; letters, digits, `_` and `-` need no quotes);
//! - `[$attribute]` and `[$attribute = value]` match attributes;
//! - `:not(selector)` negates a compound selector.
//!
//! Compound selectors combine (`Model.Apple[$Variety = Fuji]`), comma
//! separates alternatives, whitespace is the descendant combinator and `>`
//! the child combinator. Descendants are returned in document order, once
//! each, whichever rule matched.

use rbx_dom::Instance;
use rbx_variant::Variant;

/// One literal value in a selector condition.
#[derive(Debug, Clone, PartialEq)]
enum Literal {
    /// `true` or `false`.
    Bool(bool),
    /// A numeric literal.
    Number(f64),
    /// A quoted or bare string literal.
    String(String),
}

impl Literal {
    /// Whether `value` equals this literal.
    fn matches(&self, value: &Variant) -> bool {
        match (self, value) {
            (Self::Bool(expected), Variant::Bool(found)) => expected == found,
            (Self::Number(expected), Variant::Int32(found)) => *expected == f64::from(*found),
            (Self::Number(expected), Variant::Int64(found)) => *expected == *found as f64,
            (Self::Number(expected), Variant::Float32(found)) => *expected == f64::from(*found),
            (Self::Number(expected), Variant::Float64(found)) => *expected == *found,
            (Self::String(expected), Variant::String(found)) => expected == found,
            _ => false,
        }
    }
}

/// One condition inside a compound selector.
#[derive(Debug, Clone, PartialEq)]
enum Condition {
    /// `[property = value]`; a missing value matches any stored value.
    Property {
        name: String,
        value: Option<Literal>,
    },
    /// `[$attribute]` or `[$attribute = value]`.
    Attribute {
        name: String,
        value: Option<Literal>,
    },
    /// `:not(compound)`.
    Not(Box<Compound>),
}

/// One compound selector.
#[derive(Debug, Clone, Default, PartialEq)]
struct Compound {
    /// The class name prefix.
    class: Option<String>,
    /// `.Tag` selectors.
    tags: Vec<String>,
    /// The `#Name` selector.
    name: Option<String>,
    /// Bracket and pseudo-class conditions.
    conditions: Vec<Condition>,
}

impl Compound {
    /// Whether `instance` satisfies every part of this compound.
    fn matches(&self, instance: &Instance) -> bool {
        if let Some(class) = &self.class
            && !instance.is_a(class)
        {
            return false;
        }
        if let Some(name) = &self.name
            && instance.name() != *name
        {
            return false;
        }
        let tags = instance.tags();
        if !self
            .tags
            .iter()
            .all(|tag| tags.iter().any(|present| present == tag))
        {
            return false;
        }
        self.conditions.iter().all(|condition| match condition {
            Condition::Property { name, value } => match instance.get_property(name) {
                Some(found) => value.as_ref().is_none_or(|wanted| wanted.matches(&found)),
                None => false,
            },
            Condition::Attribute { name, value } => match instance.get_attribute(name) {
                Some(found) => value.as_ref().is_none_or(|wanted| wanted.matches(&found)),
                None => false,
            },
            Condition::Not(compound) => !compound.matches(instance),
        })
    }
}

/// How a step is connected to the step before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combinator {
    /// Whitespace: any ancestor.
    Descendant,
    /// `>`: the direct parent.
    Child,
}

/// One parsed rule: a chain of compounds.
#[derive(Debug, Clone)]
struct Rule {
    /// The first compound and every following `(combinator, compound)`.
    steps: Vec<(Option<Combinator>, Compound)>,
}

impl Rule {
    /// Whether `instance` matches the rule.
    fn matches(&self, instance: &Instance) -> bool {
        self.matches_step(self.steps.len() - 1, instance)
    }

    fn matches_step(&self, index: usize, instance: &Instance) -> bool {
        if !self.steps[index].1.matches(instance) {
            return false;
        }
        if index == 0 {
            return true;
        }
        match self.steps[index].0.unwrap_or(Combinator::Descendant) {
            Combinator::Child => instance
                .parent()
                .is_some_and(|parent| self.matches_step(index - 1, &parent)),
            Combinator::Descendant => {
                let mut parent = instance.parent();
                while let Some(ancestor) = parent {
                    if self.matches_step(index - 1, &ancestor) {
                        return true;
                    }
                    parent = ancestor.parent();
                }
                false
            }
        }
    }
}

/// A parsed selector list.
pub(crate) struct Selector {
    rules: Vec<Rule>,
}

impl Selector {
    /// Parses `text`, returning the reason on a grammar error.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Err("selector is empty".to_owned());
        }
        let mut rules = Vec::new();
        for part in split_top_level(text, ',') {
            if part.trim().is_empty() {
                return Err("selector list has an empty entry".to_owned());
            }
            rules.push(parse_rule(part.trim())?);
        }
        Ok(Self { rules })
    }

    /// The instances among `instances` matching any rule, in input order.
    pub(crate) fn filter<'a, I>(&self, instances: I) -> Vec<Instance>
    where
        I: IntoIterator<Item = &'a Instance>,
    {
        instances
            .into_iter()
            .filter(|instance| self.rules.iter().any(|rule| rule.matches(instance)))
            .cloned()
            .collect()
    }
}

/// Splits `text` on `separator`, ignoring separators inside brackets,
/// parentheses and quotes.
fn split_top_level(text: &str, separator: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for character in text.chars() {
        if let Some(active) = quote {
            current.push(character);
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => {
                quote = Some(character);
                current.push(character);
            }
            '[' | '(' => {
                depth += 1;
                current.push(character);
            }
            ']' | ')' => {
                depth = depth.saturating_sub(1);
                current.push(character);
            }
            character if character == separator && depth == 0 => {
                parts.push(std::mem::take(&mut current));
            }
            other => current.push(other),
        }
    }
    parts.push(current);
    parts
}

/// Parses one comma-separated rule.
fn parse_rule(text: &str) -> Result<Rule, String> {
    let mut steps: Vec<(Option<Combinator>, Compound)> = Vec::new();
    let mut rest = text;
    let mut pending: Option<Combinator> = None;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some(after) = rest.strip_prefix('>') {
            if steps.is_empty() {
                return Err("the child combinator has no left selector".to_owned());
            }
            // `>>` is the descendant combinator; a single `>` is the child
            // combinator.
            if let Some(after) = after.strip_prefix('>') {
                pending = Some(Combinator::Descendant);
                rest = after;
            } else {
                pending = Some(Combinator::Child);
                rest = after;
            }
            continue;
        }
        let (compound, tail) = parse_compound(rest)?;
        if steps.is_empty() {
            steps.push((None, compound));
        } else {
            steps.push((Some(pending.unwrap_or(Combinator::Descendant)), compound));
        }
        pending = None;
        rest = tail.trim_start();
        if rest.is_empty() {
            break;
        }
    }
    if steps.is_empty() {
        return Err("selector is empty".to_owned());
    }
    if pending.is_some() {
        return Err("the child combinator has no right selector".to_owned());
    }
    Ok(Rule { steps })
}

/// Parses one compound selector from the start of `text`.
fn parse_compound(text: &str) -> Result<(Compound, &str), String> {
    let mut compound = Compound::default();
    let mut rest = text;
    let mut consumed = false;

    if let Some((identifier, tail)) = take_identifier(rest)
        && !identifier.is_empty()
    {
        compound.class = Some(identifier.to_owned());
        consumed = true;
        rest = tail;
    }

    loop {
        if let Some(tail) = rest.strip_prefix('.') {
            let (tag, tail) = take_identifier(tail)
                .ok_or_else(|| "a tag selector needs a name after '.'".to_owned())?;
            if tag.is_empty() {
                return Err("a tag selector needs a name after '.'".to_owned());
            }
            compound.tags.push(tag.to_owned());
            consumed = true;
            rest = tail;
            continue;
        }
        if let Some(tail) = rest.strip_prefix('#') {
            let (name, tail) = take_identifier(tail)
                .ok_or_else(|| "a name selector needs a name after '#'".to_owned())?;
            if name.is_empty() {
                return Err("a name selector needs a name after '#'".to_owned());
            }
            compound.name = Some(name.to_owned());
            consumed = true;
            rest = tail;
            continue;
        }
        if let Some(tail) = rest.strip_prefix('[') {
            let (body, tail) = take_balanced(tail, ']')?;
            compound.conditions.push(parse_bracket(body)?);
            consumed = true;
            rest = tail;
            continue;
        }
        if let Some(tail) = rest.strip_prefix(":not(") {
            let (body, tail) = take_balanced(tail, ')')?;
            let (inner, remainder) = parse_compound(body.trim())?;
            if !remainder.trim().is_empty() {
                return Err(":not() accepts one compound selector".to_owned());
            }
            compound.conditions.push(Condition::Not(Box::new(inner)));
            consumed = true;
            rest = tail;
            continue;
        }
        if let Some(tail) = rest.strip_prefix(':') {
            let (name, _) = take_identifier(tail)
                .ok_or_else(|| "a pseudo-class needs a name after ':'".to_owned())?;
            return Err(format!("unsupported pseudo-class ':{name}'"));
        }
        break;
    }

    if !consumed {
        return Err("expected a class, tag, name, condition or pseudo-class".to_owned());
    }
    Ok((compound, rest))
}

/// Parses the body of a `[...]` condition.
fn parse_bracket(body: &str) -> Result<Condition, String> {
    let body = body.trim();
    let (attribute, rest) = match body.strip_prefix('$') {
        Some(rest) => (true, rest),
        None => (false, body),
    };
    let parts = split_top_level(rest, '=');
    if parts.len() > 2 {
        return Err("a condition accepts at most one '='".to_owned());
    }
    let name = parts[0].trim();
    if name.is_empty() {
        return Err("a condition needs a property name".to_owned());
    }
    let value = if parts.len() == 2 {
        Some(parse_literal(parts[1].trim())?)
    } else {
        None
    };
    Ok(if attribute {
        Condition::Attribute {
            name: name.to_owned(),
            value,
        }
    } else {
        Condition::Property {
            name: name.to_owned(),
            value,
        }
    })
}

/// Parses one literal value.
fn parse_literal(text: &str) -> Result<Literal, String> {
    if text.is_empty() {
        return Err("a condition value is empty".to_owned());
    }
    if text == "true" {
        return Ok(Literal::Bool(true));
    }
    if text == "false" {
        return Ok(Literal::Bool(false));
    }
    if let Ok(number) = text.parse::<f64>() {
        return Ok(Literal::Number(number));
    }
    if (text.starts_with('"') && text.ends_with('"') && text.len() >= 2)
        || (text.starts_with('\'') && text.ends_with('\'') && text.len() >= 2)
    {
        let inner = &text[1..text.len() - 1];
        let mut unescaped = String::with_capacity(inner.len());
        let mut characters = inner.chars();
        while let Some(character) = characters.next() {
            if character == '\\' {
                if let Some(next) = characters.next() {
                    unescaped.push(next);
                }
            } else {
                unescaped.push(character);
            }
        }
        return Ok(Literal::String(unescaped));
    }
    if text
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        return Ok(Literal::String(text.to_owned()));
    }
    Err(format!("invalid condition value '{text}'"))
}

/// Takes an identifier (`[A-Za-z0-9_-]`) from the start of `text`.
fn take_identifier(text: &str) -> Option<(&str, &str)> {
    let end = text
        .char_indices()
        .find(|(_, character)| {
            !(character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
        })
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    Some((&text[..end], &text[end..]))
}

/// Takes the text up to the matching close delimiter.
fn take_balanced(text: &str, close: char) -> Result<(&str, &str), String> {
    // The opener was consumed by the caller, so the first `close` at stack
    // depth zero ends the body. Nested `[...]` and `(...)` must pair with
    // their own closer or a bracket condition inside `:not(...)` would leak.
    let mut closers: Vec<char> = Vec::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, character) in text.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => quote = Some(character),
            '[' => closers.push(']'),
            '(' => closers.push(')'),
            character if closers.last() == Some(&character) => {
                closers.pop();
            }
            character if character == close && closers.is_empty() => {
                return Ok((&text[..index], &text[index + close.len_utf8()..]));
            }
            _ => {}
        }
    }
    Err(format!("missing closing '{close}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compound_selectors() {
        let selector = Selector::parse("Model.Apple#Red[$Variety = Fuji][$Flavor = 4]").unwrap();
        assert_eq!(selector.rules.len(), 1);
        let compound = &selector.rules[0].steps[0].1;
        assert_eq!(compound.class.as_deref(), Some("Model"));
        assert_eq!(compound.tags, ["Apple"]);
        assert_eq!(compound.name.as_deref(), Some("Red"));
        assert_eq!(compound.conditions.len(), 2);
    }

    #[test]
    fn parses_combinators_and_lists() {
        let selector = Selector::parse("Frame > Button, MeshPart").unwrap();
        assert_eq!(selector.rules.len(), 2);
        assert_eq!(selector.rules[0].steps.len(), 2);
        assert_eq!(selector.rules[0].steps[1].0, Some(Combinator::Child));

        let selector = Selector::parse("Frame >> Button").unwrap();
        assert_eq!(selector.rules[0].steps[1].0, Some(Combinator::Descendant));
    }

    #[test]
    fn parses_negated_bracket_conditions() {
        let selector = Selector::parse(":not([$FuelCapacity])").unwrap();
        assert_eq!(selector.rules.len(), 1);
        assert!(Selector::parse(":not([$Fuel = 75])").is_ok());
        assert!(Selector::parse(":not(Part.Apple)").is_ok());
    }

    #[test]
    fn rejects_empty_and_malformed_selectors() {
        assert!(Selector::parse("").is_err());
        assert!(Selector::parse("A,").is_err());
        assert!(Selector::parse("> A").is_err());
        assert!(Selector::parse(":hover").is_err());
        assert!(Selector::parse("[x = ]").is_err());
        assert!(Selector::parse("A[").is_err());
    }

    #[test]
    fn matches_literals() {
        assert!(Literal::Bool(true).matches(&Variant::Bool(true)));
        assert!(Literal::Number(4.0).matches(&Variant::Int32(4)));
        assert!(Literal::Number(2.5).matches(&Variant::Float64(2.5)));
        assert!(Literal::String("Fuji".to_owned()).matches(&Variant::String("Fuji".to_owned())));
        assert!(!Literal::String("Fuji".to_owned()).matches(&Variant::Bool(false)));
    }
}
