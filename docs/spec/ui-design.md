# rustblox UI design system

This document defines rustblox's own client chrome: the visual language, the
token values and the component inventory used by the embedded Luau core
modules in `crates/rbx-corescripts`. It is authoritative for
`crates/rbx-corescripts/src/luau/theme.luau` and
`crates/rbx-corescripts/src/luau/components.luau`; those files are source
fragments embedded at the top of every core module, so the module set still has
no shared Lua state.

The chrome is a deliberate product identity, not a recreation of another
client. Drop-in compatibility in rustblox means observable behaviour: the Esc
menu, Tab player list, chat keys, hotbar digits, `SetCoreGuiEnabled`,
`SendNotification` and the topbar inset contract. It does **not** mean Roblox's
trade dress.

## 1. What is deliberately not copied

- No Roblox logos, app icons, brand wordmarks, badges or favicons.
- No Roblox icon set, texture atlas, nine-slice border, glyph sheet or font
  asset. Every icon is drawn from `Frame`/`UICorner`/`UIStroke` primitives.
- No Roblox palette values, gradients, glass/transparency treatments or exact
  component measurements. The tokens below were chosen for rustblox and are
  not a sample of another client's theme.
- No Roblox layout constants: button widths, topbar composition, menu sizes
  and toast shapes here are rustblox decisions documented in this file.
- No CoreScript source, decompiled or disassembled code, and no tracker assets.
  Public API documentation is used only for affordances and naming.

What *is* shared is the familiar interaction model: a top strip that reserves
an inset, an Esc menu, a Tab roster, a digit hotbar and transient notifications.
Games and players depend on those behaviours.

## 2. Purpose and principles

1. **A quiet tool, not a toy.** Neutral dark surfaces, one warm accent, a single
   hairline border. Chrome recedes behind the world.
2. **Flat, never glassy.** Surfaces are opaque (scrims excepted). There is no
   blur imitation, no gradient on panels and no glow except a 2 px focus ring.
3. **One accent.** Rust orange marks selection, focus and action. Success,
   warning and danger are semantic only and never decorative.
4. **Generous, regular spacing.** Spacing is drawn from a 2/4/8/12/16/24/32
   scale; component heights and gaps repeat across panels.
5. **Readable by default.** The system font is used at a fixed scale. Labels
   are on-screen, inside their clip region and never silently ellipsised in
   default chrome (the 1280x720 layout test enforces this).
6. **Original marks.** The brand glyph is a geometric rustblox mark built from
   bars; the version badge pairs it with the build version.

## 3. Palette tokens

All values are display sRGB bytes. Engine `Color3` components are linear
radiance (`docs/spec/rendering.md`), so `theme.luau` converts each token once
with the standard sRGB decode and modules receive the linear `Color3`. Role
names, not colour names, are used in modules. Tokens live in `Theme.palette`;
`Theme.color(role)` falls back to text for an unknown role.

| Token | RGB | Use |
|:------|:----|:----|
| `canvas` | `13, 15, 18` | Loading canvas, deepest background |
| `surface` | `19, 22, 27` | Topbar, panels, unselected slots |
| `raised` | `25, 29, 35` | Buttons, rows, toasts, selected slots, modal |
| `hover` | `33, 38, 46` | Pointer hover on raised surfaces |
| `pressed` | `15, 18, 22` | Pressed button fill |
| `border` | `44, 50, 60` | The one-pixel component border |
| `borderStrong` | `62, 70, 83` | Hover border |
| `text` | `230, 233, 239` | Primary text |
| `textMuted` | `158, 167, 181` | Secondary text, icon tint |
| `textSubtle` | `108, 117, 131` | Tertiary text, hints, disabled |
| `accent` | `200, 109, 62` | Rust accent: focus, selection, primary action |
| `accentHover` | `220, 126, 76` | Accent hover |
| `accentPressed` | `172, 90, 48` | Accent pressed |
| `onAccent` | `22, 16, 12` | Text and icons on accent |
| `success` | `94, 170, 120` | Healthy status |
| `warning` | `214, 166, 74` | Caution status, notification count badge |
| `danger` | `212, 88, 88` | Destructive text and border (Leave) |
| `dangerHover` | `230, 104, 104` | Danger hover |
| `dangerSurface` | `52, 26, 28` | Destructive row fill |
| `scrim` | `5, 6, 8` | Modal scrim at 40% transparency |

Rules:

- Exactly one accent hue. Success, warning and danger appear only where the
  state requires them.
- Panels use `surface` or `raised` with a `border` hairline. No panel uses
  transparency for its main fill.
- The notification badge is `warning` with `onAccent` digits.
- `danger` styling appears only on destructive actions: currently Leave.

## 4. Type scale

The engine's system font is used. Modules never request a Roblox font family
and never use text-as-icon glyphs for chrome actions.

| Token | Size | Use |
|:------|-----:|:----|
| `micro` | 10 | Slot numbers, row metadata, badge digits |
| `caption` | 11 | Hints, version text, health numeric label |
| `small` | 12 | Toast bodies, secondary descriptions |
| `body` | 13 | List rows, standard labels |
| `label` | 14 | Buttons, primary labels |
| `subhead` | 16 | Panel titles, loading product name |
| `title` | 20 | Modal titles |
| `display` | 24 | Reserved for splash-scale titles |

Line height is the engine default for wrapped labels. Default chrome labels are
single-line and measured; a label that cannot fit is a design defect, not a
reason to hide text.

## 5. Spacing scale

| Token | Pixels |
|:------|-------:|
| `xxs` | 2 |
| `xs` | 4 |
| `sm` | 8 |
| `md` | 12 |
| `lg` | 16 |
| `xl` | 24 |
| `xxl` | 32 |

Repeating rules: topbar inset 8, panel padding 16 or 24, row gap 2–6, button
gap 4, toast gap 8, icon-to-label gap 8.

## 6. Radii

| Token | Pixels | Use |
|:------|-------:|:----|
| `sm` | 4 | Icon buttons, squared hotbar slots, version badge, tooltips |
| `md` | 8 | Standard buttons, toasts |
| `lg` | 12 | Panels and modals |
| `pill` | 999 | Circular glyphs, status dots, slim health bar |

No 6 px or 10 px one-offs: a component chooses from this scale.

## 7. Elevation

There are no shadows or blur passes. Elevation is expressed by surface step plus
border:

| Level | Surface | Border | Components |
|:------|:--------|:-------|:-----------|
| 0 | `canvas` | none | Loading canvas, game view |
| 1 | `surface` | `border`, 1 px | Topbar, list panels, unselected slot |
| 2 | `raised` | `border`, 1 px | Buttons, rows, toasts, selected slot |
| 3 | `surface` | `border`, 1 px | Modal panel over a 40%-transparent scrim |

A hovered control keeps its elevation and moves one token lighter; a pressed
control moves darker. Focus adds the ring described below instead of a new
surface.

## 8. Motion

| Token | Seconds | Use |
|:------|--------:|:----|
| `hover` | 0.12 | Intended hover transition budget |
| `press` | 0.16 | Intended pressed transition budget |
| `panel` | 0.18 | Intended panel reveal |
| `modal` | 0.24 | Intended modal reveal |

The embedded modules currently switch state immediately; the token table is the
budget for any future tween so chrome animation stays under a quarter second.
The loading bar cycles its progress every 1.4 s while visible. Motion is never
required to understand a state, and no component animates on a timer when
hidden.

## 9. Interaction states

Every interactive component has these states:

| State | Fill | Border | Text/icon |
|:------|:-----|:-------|:----------|
| Rest | variant fill | `border`, 1 px | variant text |
| Hover | `hover` (accent variants: `accentHover`) | `borderStrong`, 1 px + 2 px accent focus ring | unchanged |
| Pressed | `pressed` (accent: `accentPressed`) | `borderStrong` + focus ring | unchanged |
| Focus | rest fill | 1 px border + 2 px accent focus ring | unchanged |
| Disabled | rest fill at reduced contrast | `border` | `textSubtle` |

The focus ring is a second `UIStroke` named `FocusRing`, 2 px, accent, starting
at full transparency. Pointer hover and keyboard focus both reveal it, so a
hover and a tab-focus read the same. Ghost buttons have a transparent rest
border and reveal both the border and ring on interaction.

Icon-only topbar buttons carry a hover label. The label is a `TextLabel`
tooltip in the owning `ScreenGui`, placed below the button with an 8 px offset
and clamped inside the viewport. It has no image dependency and is hidden at
rest.

## 10. Icon grid

- Canvas: 16x16 default (12 for the version mark, 24 for the loading mark).
- Geometry: bars, rounded rectangles, circles and 45-degree rotations only.
- Stroke: 1.5 px outlines, rounded ends via 1 px corner radii; filled shapes
  for compact marks.
- Optical area: content stays within a 2 px inset, so icons share weight with
  text at the same size.
- Colour: `textMuted` at rest; accent when the owning control is selected or
  primary; `onAccent` on accent fills.
- No external images, font glyphs or texture atlases ever enter the tree.

Implemented kinds: `menu` (three bars), `chat` (bubble outline + dots),
`players` (head + shoulders), `bag` (handle + body), `close`, `check`,
`chevron`, `warning` (ring + exclamation), `sliders`, `exit` (door + arrow),
`brand` (geometric rustblox mark) and `dot`.

## 11. Component inventory

All components live in `components.luau` and are called as `UI.<Name>(parent,
spec)`. Specs are plain tables with named fields; every returned object is a
normal `GuiObject` in the module's own `ScreenGui`.

| Component | Return | Key spec fields | Guarantees |
|:----------|:-------|:----------------|:-----------|
| `Panel` | `Frame` | `name`, `size`, `position`, `anchor`, `variant`, `radius`, `clip` | Opaque surface, 1 px border, token radius |
| `Button` | `TextButton` | `variant`, `text`, `icon`, `label`, `detail`, `size`, `order` | Flat variants below, hover label for icon-only, focus ring |
| `ListRow` | `Frame` | `label`, `detail`, `accent`, `color`, `detailWidth`, `order` | Left label, right muted metadata, optional accent edge |
| `Icon` | `Frame` | `kind`, `size`, `color`, `position`, `anchor` | Geometric primitives only; stable child names |
| `Divider` | `Frame` | `position`, `size`, `color` | 1 px hairline |
| `Toast` | `Frame` | `title`, `body`, `tone`, `width`, `height`, `order` | Raised surface, tone strip, title + body |
| `Modal` | `Frame, Frame` | `title`, `subtitle`, `size`, `position`, `onClose` | Titled panel, header divider, `Content` frame, optional close icon |
| `FocusRing` | table | `thickness`, `color` | `show(boolean)` / `visible()` over a 2 px inner stroke |
| `VersionBadge` | `Frame` | `text`, `width`, `position` | Brand glyph + `v<version>` on a 4 px badge |

Button variants:

| Variant | Fill | Text | Use |
|:--------|:-----|:-----|:----|
| `primary` | accent | `onAccent` | One action per surface |
| `secondary` | raised | text | Default button, hotbar slot |
| `row` | raised | text, left aligned | Menu and settings rows |
| `dangerRow` | `dangerSurface` | danger | Leave only |
| `ghost` | transparent | text | Low-emphasis action |
| `icon` | raised | icon only | Topbar toggles, close |

### 11.1 Chrome composition

| Surface | Composition |
|:--------|:------------|
| Topbar | 40 px `surface` strip, bottom hairline, hamburger icon, version badge, brand hairline, Chat/Players/Bag icon buttons, notification count at the right edge |
| Hotbar | Ten 48x48 squared slots, 4 px gap, bottom-centred 12 px above the edge; slot number top-left, tool name below, accent selection edge |
| Player list | 292x360 `surface` panel at top-right below the topbar; title, Tab hint, hairline, rows; local player gets the accent and a 2 px edge |
| Escape menu | 380x360 modal over a scrim; left-aligned title, subtitle, header hairline, three 40 px rows, footer version badge and Esc hint |
| Settings page | Left-aligned heading, one 40 px row per setting, 11 px note; no invented controls |
| Notifications | 300 px right-aligned stack 16 px below the topbar; 64 px toasts with an accent tone edge |
| Health | 196x22 bottom-left block: 11 px numeric label above a 4 px status bar; success above 50%, warning 20–50%, danger below 20% |
| Loading | Full-screen `canvas` with the brand mark, product name, status caption and a 160x2 accent progress bar; shown only while the host sets `RustbloxLoading` |

The loading overlay and `RustbloxLoadingText` are rustblox extensions to the
host attribute vocabulary; they are documented here, not presented as Roblox
API. The overlay is hidden by default so a normal session starts on the world.

## 12. Accessibility and test hooks

- Interactive controls keep their instance names (`MenuButton`, `Resume`,
  `Leave`, `Slot1`, ...), so behaviour tests and assistive tooling can locate
  them.
- Hover labels state the action and its key (`Menu (Esc)`, `Chat (/)`,
  `Players (Tab)`).
- No information is carried by colour alone: selected slots add an accent
  edge, danger rows are labelled "Leave", and the health state also has a
  numeric label.
- The token, component and 1280x720 no-hidden-text snapshots are in
  `crates/player/tests/ui_design.rs`. The ignored
  `gpu_screenshots_the_ui_design` test writes `target/ui-design.png` with the
  topbar, hotbar, player list and escape menu.
