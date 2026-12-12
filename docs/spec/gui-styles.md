# 2D GUI style sheets

Behavioural specification for Roblox's UI styling system: `StyleSheet`,
`StyleRule`, `StyleLink`, `StyleDerive` and `StyleQuery`, the selector grammar,
the cascade, tokens and pseudo-instances, and how styled values interact with
the instance properties a place sets itself.

This spec describes observable behaviour only. The clean-room policy in
`/AGENTS.md` applies: no Roblox code, asset data or decompiled material is
reproduced here.

## 1. Scope

Covered:

- the five style classes, their reflected members and their parent/child
  relationships;
- `StyleRule.Selector` grammar: class, tag, name, state, query and
  pseudo-instance filters, the `>` and `>>` combinators, selector lists and
  nested-rule merging;
- cascade order: `StyleRule.Priority`, selector specificity, source order and
  `StyleDerive` priority;
- tokens: `$Name` values resolved from sheet and rule attributes through a
  derive chain;
- `StyleLink` propagation and the one-sheet-per-tree rule;
- live recomputation after tag, name, parent, attribute and rule changes;
- how a styled value and a value the instance set itself interact;
- the pseudo-instances the renderer must materialise (`UICorner`, `UIStroke`,
  `UIPadding`, the layout family, constraints, `UIGradient`).

Out of scope:

- the Studio Style Editor UI and the BaseStyleSheet defaults it creates;
- property transitions (`SetPropertyTransition` and friends) and tweening
  between style states;
- serialization of styled instances to place files;
- plugin style sheets and `PluginDebugService`.

## 2. Sources

| Key | Source | Used for |
|:---:|:-------|:---------|
| S1 | Creator Hub, *UI styling*: <https://create.roblox.com/docs/ui/styling> | Concepts, rule propagation, modified-property precedence |
| S2 | Creator Hub, *CSS Comparisons*: <https://create.roblox.com/docs/ui/styling/css-comparisons> | Selector, combinator, pseudo-class, pseudo-instance, token and nesting examples |
| S3 | Creator Hub, `StyleRule.Selector`: <https://create.roblox.com/docs/reference/engine/classes/StyleRule/Selector> | Selector table, combinators, `::` semantics, query names |
| S4 | Creator Hub, `StyleRule.Priority`: <https://create.roblox.com/docs/reference/engine/classes/StyleRule/Priority> | Higher priority wins |
| S5 | Creator Hub, `StyleSheet`, `StyleLink`, `StyleDerive`, `StyleQuery`, `StyleBase` class references | Members and propagation wording |
| S6 | Developer Forum, *StyleRule Priority is overwritten when parented*: <https://devforum.roblox.com/t/stylerule-priority-property-is-overwritten-when-parented-to-a-stylesheet-or-another-stylerule/3253743> | Priority auto-assignment history and the post-release clarification |
| S7 | Reflection database generated from the pinned `Full-API-Dump.json` (client `0.750.0.7502041`, tracker commit `4b5c98b994505976bace94f57b458306d223e7f2`) | Member names, kinds, tags and value types |
| S8 | Black-box observation of the pinned client's Foundation-generated style sheets at runtime (instance classes, selectors, attributes and resulting pixels) | Live sheet shape, priority values and which pseudo-instances appear |
| S9 | Creator Hub, `Instance:GetStyled`, `Instance:GetStyledPropertyChangedSignal` and `Instance.StyledPropertiesChanged`: <https://create.roblox.com/docs/reference/engine/classes/Instance> | Script query result, selector argument, signal identity and firing |

The puppet behaviour of `Foundation`'s generated rules (token names, tag names
and priority numbers) is observed, not copied: this repository ships no Roblox
Lua or generated rule tables.

## 3. Classes

The database declares the following functional facts.

### 3.1 Class graph

| Class | Superclass | Creatable | Notes |
|:--|:--|:--:|:--|
| `StyleBase` | `Instance` | no | Abstract base for rules and sheets; holds rules and token attributes |
| `StyleSheet` | `StyleBase` | yes | Aggregates rules; links into a tree |
| `StyleRule` | `StyleBase` | yes | Holds a selector and a property map |
| `StyleLink` | `Instance` | yes | Attaches a sheet to its parent's subtree |
| `StyleDerive` | `Instance` | yes | Child of a sheet; references a sheet to inherit from |
| `StyleQuery` | `Instance` | yes | Child of a node; activates a named `@` selector |

### 3.2 Members

| Class | Member | Kind |
|:--|:--|:--|
| `StyleBase` | `StyleRulesChanged` | event |
| `StyleBase` | `GetStyleRules()` | method |
| `StyleBase` | `InsertStyleRule(rule, priority?)` | method |
| `StyleBase` | `SetStyleRules(rules)` | method |
| `StyleSheet` | `GetDerives()`, `SetDerives(sheets)` | methods |
| `StyleRule` | `Selector` (string), `Priority` (int) | properties |
| `StyleRule` | `SelectorError` (string, read-only, not replicated) | property |
| `StyleRule` | `PropertiesSerialize`, `PropertyTransitionsSerialize` (binary, hidden) | properties |
| `StyleRule` | `GetProperties()`, `GetProperty(name)` | methods |
| `StyleRule` | `GetPropertiesResolved()`, `GetPropertyResolved(name)` | methods |
| `StyleRule` | `SetProperties(dict)`, `SetProperty(name, value)` | methods |
| `StyleRule` | `StyleRulePropertyChanged` | event |
| `StyleLink` | `StyleSheet` (ref) | property |
| `StyleDerive` | `StyleSheet` (ref), `Priority` (int) | properties |
| `StyleQuery` | `IsActive` (bool, read-only, not replicated) | property |
| `StyleQuery` | `MinSize`, `MaxSize`, `AspectRatioRange`, `PreferredInput`, `PreferredTextSize`, `ReducedMotionEnabled`, `ViewportDisplaySize` (not scriptable) | properties |
| `StyleQuery` | `GetCondition(name)`, `GetConditions()`, `SetCondition(name, value)`, `SetConditions(dict)` | methods |

`SetProperties` is a public, unrestricted method: a place `LocalScript` can
author a sheet, not just a core script. Values may be any script data type a
style property accepts: numbers, booleans, strings, `Color3`, `UDim`, `UDim2`,
`Vector2`, `Rect`, `NumberRange`, `Font`, `EnumItem`, and `$Token` strings.

## 4. Selectors

A `Selector` is a comma-separated list of complex selectors. Whitespace around
filters and combinators is insignificant. A filter that fails to parse makes
the whole rule inert; `SelectorError` then carries a non-empty diagnostic and
no styled property from that rule applies.

### 4.1 Simple filters

| Form | Meaning |
|:--|:--|
| `Frame` | Class filter. Matches an instance whose class is `Frame` or inherits from `Frame`. |
| `.Tag` | Tag filter. Matches instances carrying the `CollectionService` tag `Tag`. Several tag filters on one compound must all match. |
| `#Name` | `Instance.Name` filter. Names are not required to be unique. |
| `:Idle`, `:Hover`, `:Press`, `:NonInteractable` | `Enum.GuiState` filter. Case-insensitive. |
| `@Name` | Query filter. Matches while the named query is active for the instance or one of its ancestors. |

Case: class, tag and name filters are case-sensitive; state names are matched
case-insensitively.

A compound may combine filters: `Frame.Container#Panel:Hover` requires the
class, tag, name and state all to match.

### 4.2 Combinators

| Form | Meaning |
|:--|:--|
| `A > B` | `B` is a direct child of an `A` match. |
| `A >> B` | `B` is any descendant of an `A` match. |
| `A B` | Same as `>>`. The documented spelling for descendants is `>>`; the parser also accepts whitespace between two compounds. |
| `A, B` | Two independent alternatives with the same property block. |

### 4.3 Pseudo-instances

`::Class` names a phantom `UIComponent` under the matched node:
`Frame::UICorner` and `Frame ::UICorner` both target the frame's
`UICorner`. A following `#Name` names the phantom instance:
`::UIStroke #Outer` targets a `UIStroke` named `Outer`, so several named
pseudo-instances of one class remain distinct.

When the matched node already has a real child of the named class (and name,
when given), the declaration applies to that real child instead of creating a
second one. Selectors that explicitly target the real child, for example
`.Tag > UICorner`, apply to it as an ordinary instance. Both spellings are
therefore idempotent when they carry the same properties.

Pseudo-instances are only materialised for classes the renderer can consume.
The supported set is `UICorner`, `UIStroke`, `UIPadding`, `UIListLayout`,
`UIGridLayout`, `UITableLayout`, `UIPageLayout`, `UIScale`,
`UISizeConstraint`, `UIAspectRatioConstraint`, `UITextSizeConstraint`,
`UIFlexItem` and `UIGradient`. `UIShadow` and other classes are parsed but not
drawn yet.

A pseudo-instance in the middle of a selector, such as
`::UIStroke > UIGradient`, requires a real child of the phantom class and is
not created from scratch; nested phantom creation is a known gap.

### 4.4 Nested rules

A `StyleRule` may be parented to another `StyleRule`. The child's selector is
merged onto the parent's:

- a selector starting with a state or pseudo filter (`:Hover`, `::UICorner`)
  attaches to the parent's last compound: `#Menu > TextButton` + `:Hover`
  becomes `#Menu > TextButton:Hover`;
- any other selector is a descendant of the parent's last compound:
  `#Menu` + `> TextButton` becomes `#Menu > TextButton`.

## 5. Cascade

Each styled property is resolved independently. The winning declaration is the
one with the greatest sort key:

1. `StyleRule.Priority`. Higher wins; the reflected default is `0`. Foundation
   uses negative priorities for defaults and `0`–`3` for corner edge cases.
2. Selector specificity: more name, tag/state/query and class filters rank
   higher, in that order. This is a tie-breaker only; it never beats a higher
   priority.
3. Source rank: rules from the linked sheet beat rules from a derived sheet at
   the same priority and specificity; higher-priority derives beat
   lower-priority derives.
4. Document order. Rules added later within the same sheet win a remaining
   tie.

`StyleDerive.Priority` orders the derives. A sheet's own rules always outrank
its derives. Derives may themselves derive; the precedence chain is walked
depth first in descending derive priority, with cycle protection.

A rule's `Priority` is a stored property in the pinned build. Foundation sets
it before parenting; the implementation therefore honours the stored value
instead of the historical "lowest free integer" auto-assignment described in
source S6.

## 6. Tokens

A property value that is a string starting with `$` names a token. Tokens are
instance attributes on the rule or sheet:

- lookup starts at the rule's own attributes;
- then the rule's owning sheet's attributes;
- then that sheet's derives in descending `StyleDerive.Priority` order, depth
  first.

A token value may itself be a `$Token` string; resolution repeats until a
concrete value appears, with a cycle bound. An unresolved token drops the
declaration for that property rather than assigning the literal `$Name`.

Tokens are plain attributes: `SetAttribute`, `GetAttribute`, `GetAttributes`
and `AttributeChanged` work on them as on any other instance. Changing a token
attribute changes every rule that references it on the next recomputation.

## 7. Links and propagation

A `StyleLink` applies its `StyleSheet` to the link's parent and every
descendant of that parent. Only one sheet applies to a given tree. When more
than one link covers an instance, the nearest link on the ancestor chain wins;
several links under the same parent resolve to the last one in child order.

A sheet that is not reachable from the `DataModel` cannot be linked: a link
whose `StyleSheet` reference points at an instance outside the tree applies
nothing.

The link itself and the sheet/token containers may live in `ReplicatedStorage`;
only the linked subtree is styled.

## 8. Styled values versus instance values

For every property, the value a script or property browser reads and the
renderer draws is chosen in this order:

1. a value the instance set itself (a script assignment or a value loaded from
   a file that differs from the class default);
2. the winning styled value;
3. the class default.

Setting a property on an instance therefore overrides the style for that
instance. Resetting the property to the class default removes the override in
the engine's model; because the stored value is then indistinguishable from an
untouched default, a value explicitly set to exactly the class default is
treated as not overridden.

Properties the host writes back while laying out or running input (`GuiState`,
`AbsolutePosition`, `AbsoluteSize`, `AbsoluteRotation`, `TextBounds`,
`AbsoluteCanvasSize`, focus and clipped rectangles) never count as overrides.

`AutoButtonColor`'s press tint writes `BackgroundColor3`; until the press tint
is mediated through the style cascade, that write is seen as an instance
override.

### 8.1 Script queries and change signals

`Instance:GetStyled(name, selector?)` returns the same resolution the renderer
uses, following the order above: the instance's own value, then the winning
styled value, then the class default. It differs from a plain property read
only in the middle step. An unknown property with no style value and no class
default returns `nil`.

The optional `selector` targets a pseudo-instance under the instance, for
example `frame:GetStyled("CornerRadius", "::UICorner")` or the named spelling
`"::UIStroke #Outer"`. A bare class name (`"UICorner"`) is accepted as the same
selector. When a real child of that class and name exists it is the pseudo
instance; its own value wins over the phantom properties, then the real
child's class default. A selector that resolves to no pseudo-instance returns
`nil`.

`Instance:GetStyledPropertyChangedSignal(property)` returns the
`RBXScriptSignal` for one style property. Repeated calls with the same property
return the same signal object. It fires with no arguments when the resolved
style value of that property changes; the handler reads the new value through
`GetStyled`. `StyledPropertiesChanged` is the aggregate event: it fires once
per style rebuild when any style-supplied value on the instance changed,
including a declaration that was removed.

Only values supplied by the cascade are compared. An explicit write to an
instance property is a normal `Changed`/`GetPropertyChangedSignal` event, not a
styled-property change. The first resolution after a tree becomes styled does
not replay the whole style map as changes for instances whose style inputs did
not change.

The engine reports changes in `ResolvedStyle` terms:
`ResolvedStyle::styled_value`, `pseudo_value`, `object_ids` and
`all_pseudo_instances`. A host that resolves styles for its scripts implements
`rbx-script`'s `StyledValueProvider`; the trait answers the cascade value (or
the final pseudo value when a selector is given), and the script layer applies
explicit-property precedence and class defaults.

## 9. Live recomputation

Style resolution is a pure function of the tree. A tag added or removed, an
instance renamed or reparented, an attribute changed, a rule's `Selector`,
`Priority` or property map changed, a derive added, removed or retargeted, or a
`StyleLink` repointed all change the result on the next scene build. No script
call is needed to "apply" a style.

`StyleQuery.IsActive` is likewise recomputed from its conditions:

- `MinSize`: parent `AbsoluteSize` ≥ `MinSize` on both axes;
- `MaxSize`: parent `AbsoluteSize` ≤ `MaxSize` on both axes;
- `AspectRatioRange`: `Min` ≤ width/height < `Max`.

The remaining condition kinds (`PreferredInput`, `PreferredTextSize`,
`ReducedMotionEnabled`, `ViewportDisplaySize`) are stored and readable through
`GetCondition`/`GetConditions`, but the host does not publish the corresponding
global input/display/accessibility state yet, so they do not activate a query.

A `StyleQuery` activates its parent's name for `@Name` filters; the activation
applies to the parent's subtree.

## 10. Test vectors

The `rbx-gui` style module tests cover the following synthetic cases; they are
the acceptance vectors for the engine half.

| Vector | Input | Expected |
|:--|:--|:--|
| Class + tag + child | `.Root > Frame.Button` with root tagged `Root`, child tagged `Button` | child styled, root not |
| Descendant | `.Menu >> .Label` with the label two levels below the menu | label styled |
| Priority | same property at priority `1`, `5`, `5` in document order | last priority-5 rule wins |
| Explicit override | styled `Size` plus instance-set `Size` | instance value kept |
| Token chain | `$ButtonColor` → `$Gold` → `#ffcc00` through two derives | colour `#ffcc00` |
| Derive priority | same token and same rule through derives of priority `0` and `5` | priority-5 derive wins |
| Pseudo accumulation | `.Tag ::UICorner` and `.Tag::UIStroke` | both phantoms |
| Named pseudo | `::UIShadow #near` and `::UIShadow #far` | two distinct phantoms |
| State and query | `.Button:Hover`, `.Button:Press`, `@Wide .Button` | values follow live state/query changes |
| Nested rules | `#Menu` + `> TextButton` + `:Hover` | merged `#Menu > TextButton:Hover` |
| Nearest link | links at the root and at an intermediate node | nearest sheet wins |
| Unresolved token | `$Missing` | declaration dropped |
| Malformed selector | `.Tag:` | rule inert, one reported error |
| Styled query | styled `Rotation` and no instance value | `GetStyled("Rotation")` is the styled value |
| Explicit query | styled `Rotation` plus instance-set `Rotation` | `GetStyled("Rotation")` is the instance value |
| Pseudo query | `.Tag ::UICorner` with `CornerRadius` | `GetStyled("CornerRadius", "::UICorner")` is the phantom value |
| Change signal | style rebuild changes `Visible` | `GetStyledPropertyChangedSignal("Visible")` fires with no arguments |

End-to-end acceptance: with Roblox's own CoreScripts booted, the Foundation
`StyleSheet`/`StyleLink` pair materialises text at the typography token's font
and size, light text colours, transparent label backgrounds and the tagged
surface colours, corners, strokes and padding for Foundation components. The
pinned Windows build's top bar is the legacy, untagged bar, so it carries no
styled nodes; the SettingsHub action bar is the visible Foundation surface and
changes from opaque dark rectangles to token-coloured, rounded, padded
buttons.

## 11. Gaps

- `UIShadow` draws as concentric rounded rects that approximate the blur; the
  falloff is a stepped approximation, not a true Gaussian.
- Nested phantom creation (`::UIStroke > UIGradient` with no real child) is not
  materialised.
- Property transitions (`StyleRule:SetPropertyTransitions`, default
  transitions, `TweenInfo` interpolation) are not applied.
- Built-in environment queries (`@ViewportDisplaySizeSmall`,
  `@PreferredInputTouch`, `@ReducedMotionEnabledTrue`, `@PreferredTextSize…`)
  need the host to publish its input/viewport/accessibility state; only the
  `StyleQuery` instance conditions listed in §9 are evaluated.
- `Font` (the legacy enum) set by a style rule does not yet become the
  rendered font face; Foundation uses the `FontFace` data type.
- `SelectorError` is surfaced by the style engine but the script-visible
  `StyleRule.SelectorError` property returns the stored (normally empty)
  value.
