//! Mapping from the instance tree onto `rbx-gui`, plus hit testing.
//!
//! [`GuiScene`] walks the `ScreenGui` layers under a root list (normally
//! `PlayerGui`, or `StarterGui` in the headless case) and maps every
//! `GuiObject` and UI modifier onto [`rbx_gui::Gui`]. [`GuiScene::layout`]
//! runs the layout and paint pass, [`GuiScene::sync_absolute_properties`]
//! writes the computed read-only properties back to the tree, and
//! [`PlayerGuiHitTest`] implements [`rbx_input::GuiHitTest`] over the
//! resulting ordered hit list.
//!
//! Node identities are the instance `rbx_variant::Ref` value, exactly as in
//! the render scene mapper, so a node name also identifies the DOM instance
//! that produced it.
//!
//! # Root list
//!
//! A root may be a `ScreenGui` itself or a container whose direct children
//! are `ScreenGui` layers. [`player_gui_roots`] finds the conventional
//! containers: `PlayerGui` when the tree has one, otherwise `StarterGui`.
//! A headless host can pass any explicit root list to [`GuiScene::from_roots`].

use std::collections::HashMap;
use std::fmt;

use rbx_dom::{Dom, DomError, Instance};
use rbx_gui::{
    ApplyStrokeMode, AspectRatioConstraint, AspectType, AutomaticSize, Background, Border,
    BorderStrokePosition, ClipCommand, Content, Corner, CornerRadii, DominantAxis, DrawCommand,
    FillDirection, FlexItem, FontFace, FontMetrics, Gradient, GradientType, GridLayout, Gui,
    GuiKind, HorizontalAlignment, ImageProps, ItemLineAlignment, Layer, LineJoinMode, ListLayout,
    Node, NodeId, ObjectNode, Padding, PageLayout, ResampleMode, ResolvedObject, RotatedRect,
    Scale, ScaleType, ScreenGui, ScreenInsets, ScrollBarInset, ScrollingDirection, ScrollingProps,
    SizeConstraint, SortOrder, StartCorner, Stroke, StrokeDraw, StrokeSizingMode, TableLayout,
    TableMajorAxis, TextBoxProps, TextDirection, TextProps, TextSizeConstraint, TextStroke,
    TextTruncate, TextXAlignment, TextYAlignment, TileMode, UIFlexAlignment, UIFlexMode,
    VerticalAlignment, Viewport, ZIndexBehavior,
};
use rbx_input::{
    GuiDelivery, GuiHitTest, GuiNavigationTarget, GuiPointer, GuiTarget, GuiTargetId, InputSink,
    SelectionBehavior,
};
use rbx_math::{Color3, Rect, Vector2};
use rbx_script::ScriptMetadata;
use rbx_variant::{EnumValue, FontStyle, Variant};

use super::scene::{
    bool_property, color_sequence_property, color3_property, enum_property, f32_property,
    font_property, i32_property, number_sequence_property, rect_property, ref_property,
    string_property, udim_property, udim2_property, vector2_property,
};

/// The GUI layer roots that exist in a tree.
///
/// The search prefers a `PlayerGui` anywhere below the root and falls back to
/// the `StarterGui` service. Both are containers: their direct `ScreenGui`
/// children become layers. The client-only `CoreGui` service is appended last;
/// its layers receive a reserved display-order band so the core UI paints above
/// place layers. A tree with none of the three returns an empty list.
pub fn player_gui_roots(dom: &Dom) -> Vec<Instance> {
    let root = dom.root();
    let mut roots = Vec::new();
    if let Some(player_gui) = root.find_first_child_which_is_a("PlayerGui", true) {
        roots.push(player_gui);
    } else if let Some(starter_gui) = root.find_first_child_which_is_a("StarterGui", true) {
        roots.push(starter_gui);
    }
    if let Some(core_gui) = rbx_coregui::core_gui_root(dom) {
        roots.push(core_gui);
    }
    roots
}

/// Expands a root list into its `ScreenGui` layers.
///
/// A `ScreenGui` root is used directly; any other root contributes its direct
/// `ScreenGui` children in child order.
pub fn collect_screen_guis(roots: &[Instance]) -> Vec<Instance> {
    let mut layers = Vec::new();
    for root in roots {
        if root.class_name() == "ScreenGui" {
            layers.push(root.clone());
        } else {
            collect_layers(root, &mut layers);
        }
    }
    layers
}

/// Collects `ScreenGui` children of `container`, descending through plain
/// folders such as the `TopBarApp` Roact mount node. A layer's own descendants
/// belong to it, so the walk stops at one.
fn collect_layers(container: &Instance, layers: &mut Vec<Instance>) {
    for child in container.children() {
        let class = child.class_name();
        if class == "ScreenGui" {
            layers.push(child);
        } else if class == "Folder" {
            collect_layers(&child, layers);
        }
    }
}

/// Ensures `player` owns a `PlayerGui` and copies the direct children of the
/// `StarterGui` service into it.
///
/// A missing `PlayerGui` is created first, so a player created before the
/// client joins still has the container the client replica expects. Each
/// `StarterGui` child is cloned with its descendants; a non-`Archivable`
/// child is skipped. Returns the number of direct children copied, or zero
/// when the tree has no `StarterGui` service.
pub(crate) fn copy_starter_gui(dom: &Dom, player: &Instance) -> Result<usize, DomError> {
    if player.class_name() != "Player" {
        return Ok(0);
    }
    let player_gui = match player.find_first_child_of_class("PlayerGui") {
        Some(existing) => existing,
        None => {
            let created = dom.create_for_load("PlayerGui")?;
            created.set_parent(Some(player))?;
            created
        }
    };
    let Some(starter_gui) = dom.root().find_service("StarterGui")? else {
        return Ok(0);
    };
    let mut copied = 0;
    for child in starter_gui.children() {
        if let Some(copy) = child.clone_instance()? {
            copy.set_parent(Some(&player_gui))?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// The GUI tree mapped from the DOM, plus its instance and input-target maps.
pub struct GuiScene {
    gui: Gui,
    instances: HashMap<NodeId, Instance>,
    targets: HashMap<NodeId, GuiTarget>,
    layers: Vec<Instance>,
}

impl fmt::Debug for GuiScene {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GuiScene")
            .field("layers", &self.gui.layers.len())
            .field("objects", &self.instances.len())
            .field("targets", &self.targets.len())
            .finish_non_exhaustive()
    }
}

impl GuiScene {
    /// Maps the `ScreenGui` layers found under `roots`.
    pub fn from_roots(roots: &[Instance]) -> Self {
        let mut scene = Self {
            gui: Gui::new(),
            instances: HashMap::new(),
            targets: HashMap::new(),
            layers: Vec::new(),
        };
        for layer in collect_screen_guis(roots) {
            let id = node_id(&layer);
            scene.layers.push(layer.clone());
            let children = map_children(
                &layer,
                id.0,
                &SelectionContext::default(),
                &mut scene.instances,
                &mut scene.targets,
            );
            let declared_order = i32_property(&layer, "DisplayOrder").unwrap_or(0);
            let display_order = if rbx_coregui::is_core_gui_layer(&layer) {
                rbx_coregui::CORE_GUI_DISPLAY_ORDER_BASE.saturating_add(declared_order)
            } else {
                declared_order
            };
            let screen = ScreenGui {
                id,
                enabled: bool_property(&layer, "Enabled").unwrap_or(true),
                ignore_gui_inset: bool_property(&layer, "IgnoreGuiInset").unwrap_or(false),
                display_order,
                z_index_behavior: enum_property(&layer, "ZIndexBehavior")
                    .map(z_index_behavior)
                    .unwrap_or_default(),
                screen_insets: enum_property(&layer, "ScreenInsets")
                    .map(screen_insets)
                    .unwrap_or_default(),
                children,
            };
            scene.gui.layers.push(Layer::Screen(screen));
        }
        scene
    }

    /// Maps the layers found through [`player_gui_roots`].
    pub fn from_dom(dom: &Dom) -> Self {
        Self::from_roots(&player_gui_roots(dom))
    }

    /// The plain GUI description.
    pub fn gui(&self) -> &Gui {
        &self.gui
    }

    /// The DOM instance behind one node identity.
    pub fn instance(&self, id: NodeId) -> Option<&Instance> {
        self.instances.get(&id)
    }

    /// The input targets keyed by node identity.
    pub fn targets(&self) -> &HashMap<NodeId, GuiTarget> {
        &self.targets
    }

    /// Runs a layout pass against a viewport and font-metrics provider.
    pub fn layout(&self, viewport: &Viewport, font: &dyn FontMetrics) -> rbx_gui::GuiLayout {
        self.gui.layout(viewport, font)
    }

    /// Runs a layout pass and returns the flat, paint-ordered draw list.
    pub fn draw_list(&self, viewport: &Viewport, font: &dyn FontMetrics) -> rbx_gui::DrawList {
        self.layout(viewport, font).draw_list()
    }

    /// Runs a layout pass with the gamepad selection outline appended.
    ///
    /// `selected` names the node identity the input layer holds in
    /// `GuiService.SelectedObject`. The overlay draws the extra
    /// [`DrawCommand::Stroke`] after the object's normal paint commands.
    pub fn draw_list_with_selection(
        &self,
        viewport: &Viewport,
        font: &dyn FontMetrics,
        selected: Option<NodeId>,
    ) -> rbx_gui::DrawList {
        let mut layout = self.layout(viewport, font);
        if let Some(selected) = selected {
            append_selection_outline(&mut layout, selected);
        }
        layout.draw_list()
    }

    /// Writes the computed read-only values of every resolved object back to
    /// the tree.
    ///
    /// The written properties are `AbsolutePosition`, `AbsoluteSize`,
    /// `AbsoluteRotation`, `TextBounds` (text objects) and
    /// `AbsoluteCanvasSize` (`ScrollingFrame`). They are declared read-only,
    /// so the write uses [`Instance::load_property`], the loader path that
    /// skips the access-tag refusal. A value that already matches is not
    /// written again, so a steady frame records no change events.
    ///
    /// Returns the number of property writes performed.
    pub fn sync_absolute_properties(&self, layout: &rbx_gui::GuiLayout) -> Result<usize, DomError> {
        let mut written = 0;
        for resolved in &layout.nodes {
            let Some(instance) = self.instances.get(&resolved.id) else {
                continue;
            };
            write_if_changed(
                instance,
                "AbsolutePosition",
                Variant::Vector2(resolved.absolute_position),
                &mut written,
            )?;
            write_if_changed(
                instance,
                "AbsoluteSize",
                Variant::Vector2(resolved.absolute_size),
                &mut written,
            )?;
            write_if_changed(
                instance,
                "AbsoluteRotation",
                Variant::Float32(resolved.absolute_rotation),
                &mut written,
            )?;
            if let Some(text) = &resolved.text {
                write_if_changed(
                    instance,
                    "TextBounds",
                    Variant::Vector2(text.text_bounds),
                    &mut written,
                )?;
            }
            if let Some(canvas) = resolved.canvas_size {
                write_if_changed(
                    instance,
                    "AbsoluteCanvasSize",
                    Variant::Vector2(canvas),
                    &mut written,
                )?;
            }
        }
        Ok(written)
    }

    /// Writes the `ScreenGui` layers' computed viewport values back to the
    /// tree.
    ///
    /// A layer's `AbsolutePosition` is the display origin and its
    /// `AbsoluteSize` is the full viewport; core scripts read both to lay out
    /// the top bar and the escape menu.
    pub fn sync_layer_properties(
        &self,
        viewport: &rbx_gui::Viewport,
        written: &mut usize,
    ) -> Result<(), DomError> {
        for layer in &self.layers {
            write_if_changed(
                layer,
                "AbsolutePosition",
                Variant::Vector2(rbx_math::Vector2::ZERO),
                written,
            )?;
            write_if_changed(
                layer,
                "AbsoluteSize",
                Variant::Vector2(viewport.size),
                written,
            )?;
        }
        Ok(())
    }

    /// Appends the gamepad selection outline for one node to a layout.
    ///
    /// Returns whether the node exists in the layout. The appended commands
    /// do not affect layout, hit testing or the stored properties.
    pub fn append_selection_outline(
        &self,
        layout: &mut rbx_gui::GuiLayout,
        selected: NodeId,
    ) -> bool {
        append_selection_outline(layout, selected)
    }

    /// Builds a hit tester over a completed layout pass.
    pub fn hit_tester(&self, layout: rbx_gui::GuiLayout) -> PlayerGuiHitTest {
        PlayerGuiHitTest::new(layout, self.targets.clone())
    }

    /// Builds a hit tester with reflection class defaults applied.
    ///
    /// The scene mapper reads stored enum values only, so a `GuiButton` that
    /// never assigned `InputSink` maps as `None` while the class default is
    /// `Activate`. The windowed host uses this constructor so a plain button
    /// still sinks its primary press under the real-font layout.
    pub fn hit_tester_with_defaults(
        &self,
        layout: rbx_gui::GuiLayout,
        metadata: &dyn ScriptMetadata,
    ) -> PlayerGuiHitTest {
        self.hit_tester_with_defaults_at(layout, metadata, Vector2::ZERO)
    }

    /// Builds a hit tester with defaults applied and a GUI-space inset.
    ///
    /// `inset` translates the GUI-space pointer the input layer supplies into
    /// the layer coordinates of a layout built with that same inset.
    pub fn hit_tester_with_defaults_at(
        &self,
        layout: rbx_gui::GuiLayout,
        metadata: &dyn ScriptMetadata,
        inset: Vector2,
    ) -> PlayerGuiHitTest {
        let mut targets = self.targets.clone();
        for (id, target) in &mut targets {
            let Some(instance) = self.instances.get(id) else {
                continue;
            };
            if target.input_sink != InputSink::None || instance.get_property("InputSink").is_some()
            {
                continue;
            }
            if let Some(Variant::Enum(EnumValue(value))) =
                metadata.default_property(&instance.class_name(), "InputSink")
            {
                target.input_sink = input_sink_from_value(value);
            }
        }
        PlayerGuiHitTest::with_inset(layout, targets, inset)
    }
}

impl super::Engine {
    /// Installs a host-built GUI hit tester for subsequent input batches.
    ///
    /// The first installation disables the input runtime's built-in monospace
    /// rebuild, so a window that lays the GUI out with real font metrics keeps
    /// its tester across every input batch.
    pub fn set_gui_hit_test(&mut self, mut test: PlayerGuiHitTest) {
        if let Some(input) = &self.input {
            test.set_deliveries(input.gui_deliveries());
            input.set_gui_targets(test.targets().clone());
            input.set_gui_test(Box::new(test));
        }
    }
}

/// Maps an `InputSink` enum value to its host representation.
fn input_sink_from_value(value: u32) -> InputSink {
    match value {
        1 => InputSink::Activate,
        100 => InputSink::All,
        _ => InputSink::None,
    }
}

/// A deterministic monospace advance provider for hosts without font tables.
///
/// The advance of a run is its character count times the run size times
/// [`Self::advance_ratio`]. The default ratio is `0.5`, the canonical value
/// the specification's acceptance vectors use. Heights, line counts,
/// clipping and alignment do not depend on this provider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonospaceFontMetrics {
    /// Advance width per character, as a fraction of the font size.
    pub advance_ratio: f32,
}

impl Default for MonospaceFontMetrics {
    fn default() -> Self {
        Self { advance_ratio: 0.5 }
    }
}

impl FontMetrics for MonospaceFontMetrics {
    fn advance(&self, cluster: &str, style: &rbx_gui::TextStyle) -> f32 {
        let size = style.size.unwrap_or(0.0).max(0.0);
        cluster.chars().count() as f32 * size * self.advance_ratio
    }
}

/// One delivered GUI-layer action, recorded by [`PlayerGuiHitTest`].
#[derive(Debug, Clone, PartialEq)]
pub struct DeliveredGuiAction {
    /// The object that received the action.
    pub target: GuiTargetId,
    /// The action class.
    pub kind: GuiActionKind,
    /// Text payload for a text-input action.
    pub text: Option<String>,
    /// The live input for input, button-activation and focus-release actions.
    pub input: Option<rbx_input::InputObject>,
    /// The mouse button of a button-specific action.
    pub button: Option<rbx_input::UserInputType>,
    /// The GUI-space pointer position of a pointer action or hit test.
    pub position: Option<Vector2>,
    /// The rapid-click count of an activation.
    pub click_count: Option<u32>,
    /// Whether a focus release was caused by Enter.
    pub enter_pressed: Option<bool>,
    /// The front-most-first target identities of a recorded hit test.
    pub hits: Vec<GuiTargetId>,
    /// The pointer kind of a recorded hit test.
    pub pointer: Option<rbx_input::GuiPointerKind>,
    /// The object that lost a navigation selection.
    pub previous_target: Option<GuiTarget>,
    /// The object that gained a navigation selection.
    pub next_target: Option<GuiTarget>,
    /// The numeric `GuiNavigationDirection` of a selection change.
    pub direction: Option<u32>,
}

/// The action classes [`PlayerGuiHitTest`] records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GuiActionKind {
    /// `GuiObject.InputBegan`.
    InputBegan,
    /// `GuiObject.InputChanged`.
    InputChanged,
    /// `GuiObject.InputEnded`.
    InputEnded,
    /// A button-specific mouse-down event.
    ButtonDown,
    /// A button-specific mouse-up event.
    ButtonUp,
    /// A button-specific click event.
    ButtonClicked,
    /// `GuiButton.Activated`.
    ButtonActivated,
    /// `GuiButton.SecondaryActivated`.
    SecondaryActivated,
    /// Composed or IME text for a focused `TextBox`.
    TextInput,
    /// `TextBox.Focused`.
    TextBoxFocused,
    /// `TextBox.FocusLost`.
    TextBoxFocusReleased,
    /// A gamepad-navigation selection change.
    SelectionChanged,
    /// A pointer hit test, including an empty hit list.
    HitTest,
}

/// The GUI hit-test layer over an [`rbx_gui::GuiLayout`] hit list.
///
/// The input subsystem receives the front-most-first targets for a pointer
/// position and hands back the deliveries it decided on. The deliveries are
/// recorded in order so a host or test can drain them; sink decisions stay
/// inside `rbx-input`.
#[derive(Debug, Clone)]
pub struct PlayerGuiHitTest {
    layout: rbx_gui::GuiLayout,
    targets: HashMap<NodeId, GuiTarget>,
    deliveries: std::rc::Rc<std::cell::RefCell<Vec<DeliveredGuiAction>>>,
    /// Added to a GUI-space pointer before the layout hit test.
    inset: Vector2,
}

impl PlayerGuiHitTest {
    /// Builds a hit tester from a completed layout and its target map.
    pub fn new(layout: rbx_gui::GuiLayout, targets: HashMap<NodeId, GuiTarget>) -> Self {
        Self::with_inset(layout, targets, Vector2::ZERO)
    }

    /// Builds a hit tester whose layout includes a top-left GUI inset.
    pub fn with_inset(
        layout: rbx_gui::GuiLayout,
        targets: HashMap<NodeId, GuiTarget>,
        inset: Vector2,
    ) -> Self {
        Self::with_shared_deliveries(
            layout,
            targets,
            std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            inset,
        )
    }

    /// Builds a hit tester that records into a shared delivery buffer.
    pub fn with_shared_deliveries(
        layout: rbx_gui::GuiLayout,
        targets: HashMap<NodeId, GuiTarget>,
        deliveries: std::rc::Rc<std::cell::RefCell<Vec<DeliveredGuiAction>>>,
        inset: Vector2,
    ) -> Self {
        Self {
            layout,
            targets,
            deliveries,
            inset,
        }
    }

    /// The shared delivery buffer this tester records into.
    pub fn deliveries(&self) -> std::rc::Rc<std::cell::RefCell<Vec<DeliveredGuiAction>>> {
        std::rc::Rc::clone(&self.deliveries)
    }

    /// Makes this tester record into an existing delivery buffer.
    pub fn set_deliveries(
        &mut self,
        deliveries: std::rc::Rc<std::cell::RefCell<Vec<DeliveredGuiAction>>>,
    ) {
        self.deliveries = deliveries;
    }

    /// The input targets this tester resolves hit identities with.
    pub fn targets(&self) -> &HashMap<NodeId, GuiTarget> {
        &self.targets
    }

    /// The layout this tester queries.
    pub fn layout(&self) -> &rbx_gui::GuiLayout {
        &self.layout
    }

    /// Drains the deliveries recorded so far.
    pub fn take_deliveries(&mut self) -> Vec<DeliveredGuiAction> {
        std::mem::take(&mut *self.deliveries.borrow_mut())
    }

    /// Whether a visible button with `Modal = true` is in an enabled layer.
    pub fn has_modal_button(&self) -> bool {
        self.layout.nodes.iter().any(|node| {
            self.targets
                .get(&node.id)
                .is_some_and(|target| target.modal)
        })
    }
}

/// Converts one input-side delivery into the recorded action the script
/// translator consumes.
pub(crate) fn delivered_action(delivery: &GuiDelivery<'_>) -> DeliveredGuiAction {
    let mut action = DeliveredGuiAction {
        target: GuiTargetId::default(),
        kind: GuiActionKind::InputBegan,
        text: None,
        input: None,
        button: None,
        position: None,
        click_count: None,
        enter_pressed: None,
        hits: Vec::new(),
        pointer: None,
        previous_target: None,
        next_target: None,
        direction: None,
    };
    match delivery {
        GuiDelivery::InputBegan { target, input } => {
            action.target = target.id;
            action.kind = GuiActionKind::InputBegan;
            action.input = Some((*input).clone());
        }
        GuiDelivery::InputChanged { target, input } => {
            action.target = target.id;
            action.kind = GuiActionKind::InputChanged;
            action.input = Some((*input).clone());
        }
        GuiDelivery::InputEnded { target, input } => {
            action.target = target.id;
            action.kind = GuiActionKind::InputEnded;
            action.input = Some((*input).clone());
        }
        GuiDelivery::ButtonDown {
            target,
            button,
            position,
        } => {
            action.target = target.id;
            action.kind = GuiActionKind::ButtonDown;
            action.button = Some(*button);
            action.position = Some(*position);
        }
        GuiDelivery::ButtonUp {
            target,
            button,
            position,
        } => {
            action.target = target.id;
            action.kind = GuiActionKind::ButtonUp;
            action.button = Some(*button);
            action.position = Some(*position);
        }
        GuiDelivery::ButtonClicked { target, button } => {
            action.target = target.id;
            action.kind = GuiActionKind::ButtonClicked;
            action.button = Some(*button);
        }
        GuiDelivery::ButtonActivated {
            target,
            input,
            click_count,
        } => {
            action.target = target.id;
            action.kind = GuiActionKind::ButtonActivated;
            action.input = Some((*input).clone());
            action.click_count = Some(*click_count);
        }
        GuiDelivery::SecondaryActivated { target, input } => {
            action.target = target.id;
            action.kind = GuiActionKind::SecondaryActivated;
            action.input = Some((*input).clone());
        }
        GuiDelivery::TextInput { target, text } => {
            action.target = target.id;
            action.kind = GuiActionKind::TextInput;
            action.text = Some((*text).to_owned());
        }
        GuiDelivery::TextBoxFocused { target } => {
            action.target = target.id;
            action.kind = GuiActionKind::TextBoxFocused;
        }
        GuiDelivery::TextBoxFocusReleased {
            text_box,
            enter_pressed,
            input,
        } => {
            action.target = *text_box;
            action.kind = GuiActionKind::TextBoxFocusReleased;
            action.enter_pressed = Some(*enter_pressed);
            action.input = input.cloned();
        }
        GuiDelivery::SelectionChanged {
            previous,
            next,
            direction,
        } => {
            action.kind = GuiActionKind::SelectionChanged;
            action.target = next
                .as_ref()
                .or(previous.as_ref())
                .map_or(GuiTargetId::default(), |target| target.id);
            action.previous_target = previous.cloned();
            action.next_target = next.cloned();
            action.direction = Some(direction.value());
        }
    }
    action
}

impl GuiHitTest for PlayerGuiHitTest {
    fn hit_test(&mut self, pointer: GuiPointer) -> Vec<GuiTarget> {
        let hits: Vec<GuiTarget> = self
            .layout
            .hit_ids(pointer.position + self.inset)
            .into_iter()
            .filter_map(|id| self.targets.get(&id).cloned())
            .collect();
        self.deliveries.borrow_mut().push(DeliveredGuiAction {
            target: GuiTargetId::default(),
            kind: GuiActionKind::HitTest,
            text: None,
            input: None,
            button: None,
            position: Some(pointer.position),
            click_count: None,
            enter_pressed: None,
            hits: hits.iter().map(|hit| hit.id).collect(),
            pointer: Some(pointer.kind),
            previous_target: None,
            next_target: None,
            direction: None,
        });
        hits
    }

    fn deliver(&mut self, delivery: GuiDelivery<'_>) {
        let action = delivered_action(&delivery);
        self.deliveries.borrow_mut().push(action);
    }

    fn navigation_targets(&mut self) -> Vec<GuiNavigationTarget> {
        let mut targets = Vec::new();
        for node in &self.layout.nodes {
            if !node.visible {
                continue;
            }
            let Some(target) = self.targets.get(&node.id) else {
                continue;
            };
            if !target.selectable {
                continue;
            }
            targets.push(GuiNavigationTarget {
                target: target.clone(),
                rect: Rect::new(
                    node.absolute_position,
                    node.absolute_position + node.absolute_size,
                ),
            });
        }
        targets
    }
    fn has_modal_button(&self) -> bool {
        self.has_modal_button()
    }
}

/// The simple gamepad selection outline for one resolved object.
///
/// Canonical rustblox draws a two-pixel white band just outside the object's
/// rendered quad, following its rotation. The default engine selection image
/// is not an asset in this implementation; the overlay receives this one
/// stroke command instead. The command never affects layout or hit testing.
pub fn selection_outline(node: &ResolvedObject) -> DrawCommand {
    const THICKNESS: f32 = 2.0;
    let center = node.render_center;
    let half = node.absolute_size * 0.5;
    let rotation = node.absolute_rotation;
    DrawCommand::Stroke(StrokeDraw {
        outer: RotatedRect {
            center,
            half_size: Vector2::new(half.x + THICKNESS, half.y + THICKNESS),
            rotation,
        },
        inner: RotatedRect {
            center,
            half_size: half,
            rotation,
        },
        color: Color3::new(1.0, 1.0, 1.0),
        transparency: 0.0,
        join: LineJoinMode::Round,
        position: BorderStrokePosition::Outer,
        corner: CornerRadii::default(),
        gradient: None,
        z_index: node.z_index,
    })
}

/// Appends the selection outline for `selected` to a completed layout.
///
/// Returns whether the node exists in the layout. The appended commands clip
/// to the object's own clip region, so the band follows the layer and any
/// clipping ancestors.
pub fn append_selection_outline(layout: &mut rbx_gui::GuiLayout, selected: NodeId) -> bool {
    let Some((clip, command)) = layout
        .nodes
        .iter()
        .find(|node| node.id == selected)
        .map(|node| (node.clip, selection_outline(node)))
    else {
        return false;
    };
    layout.draws.push(DrawCommand::Clip(ClipCommand(clip)));
    layout.draws.push(command);
    true
}

/// The node identity of an instance.
fn node_id(instance: &Instance) -> NodeId {
    NodeId(instance.referent().get())
}

/// Writes one read-only property when the stored value differs.
fn write_if_changed(
    instance: &Instance,
    name: &str,
    value: Variant,
    written: &mut usize,
) -> Result<(), DomError> {
    if instance.get_property(name).as_ref() == Some(&value) {
        return Ok(());
    }
    instance.load_property(name, value)?;
    *written += 1;
    Ok(())
}

/// The `SelectionGroup` roots enclosing one object and the behavior of the
/// innermost one.
struct SelectionContext<'a> {
    /// Enclosing group identities, innermost first.
    groups: &'a [GuiTargetId],
    /// The innermost group's up/down/left/right behavior.
    behavior: [SelectionBehavior; 4],
}

impl Default for SelectionContext<'_> {
    fn default() -> Self {
        Self {
            groups: &[],
            behavior: [SelectionBehavior::Escape; 4],
        }
    }
}

/// Maps every object and modifier child of one instance.
fn map_children(
    instance: &Instance,
    screen_gui: u64,
    selection: &SelectionContext<'_>,
    instances: &mut HashMap<NodeId, Instance>,
    targets: &mut HashMap<NodeId, GuiTarget>,
) -> Vec<Node> {
    let mut children = Vec::new();
    for child in instance.children() {
        let class = child.class_name();
        if let Some(kind) = gui_kind(&class) {
            children.push(Node::Object(map_object(
                &child, kind, screen_gui, selection, instances, targets,
            )));
        } else if let Some(node) = map_modifier(&child, &class) {
            children.push(node);
        }
    }
    children
}

/// Maps one `GuiObject` and its subtree.
fn map_object(
    instance: &Instance,
    kind: GuiKind,
    screen_gui: u64,
    selection: &SelectionContext<'_>,
    instances: &mut HashMap<NodeId, Instance>,
    targets: &mut HashMap<NodeId, GuiTarget>,
) -> ObjectNode {
    let id = node_id(instance);
    let selection_group = bool_property(instance, "SelectionGroup").unwrap_or(false);
    let mut groups = Vec::with_capacity(selection.groups.len() + usize::from(selection_group));
    if selection_group {
        groups.push(GuiTargetId::new(id.0));
    }
    groups.extend_from_slice(selection.groups);
    let behavior = if selection_group {
        [
            enum_property(instance, "SelectionBehaviorUp")
                .map(selection_behavior)
                .unwrap_or_default(),
            enum_property(instance, "SelectionBehaviorDown")
                .map(selection_behavior)
                .unwrap_or_default(),
            enum_property(instance, "SelectionBehaviorLeft")
                .map(selection_behavior)
                .unwrap_or_default(),
            enum_property(instance, "SelectionBehaviorRight")
                .map(selection_behavior)
                .unwrap_or_default(),
        ]
    } else {
        selection.behavior
    };
    let child_selection = SelectionContext {
        groups: &groups,
        behavior,
    };
    let size = udim2_property(instance, "Size")
        .unwrap_or_else(|| rbx_math::UDim2::from_offset(100.0, 100.0));
    let background_transparency = f32_property(instance, "BackgroundTransparency").unwrap_or(0.0);
    let background = if kind == GuiKind::Frame || background_transparency < 1.0 {
        Some(Background {
            color: color3_property(instance, "BackgroundColor3")
                .unwrap_or(Color3::new(1.0, 1.0, 1.0)),
            transparency: background_transparency,
        })
    } else {
        None
    };
    let border_size = i32_property(instance, "BorderSizePixel")
        .unwrap_or(0)
        .max(0) as f32;
    let border = (border_size > 0.0).then(|| Border {
        color: color3_property(instance, "BorderColor3").unwrap_or(Color3::new(0.0, 0.0, 0.0)),
        transparency: 0.0,
        size: border_size,
    });
    let content = match kind {
        GuiKind::Frame => Content::None,
        GuiKind::TextLabel | GuiKind::TextButton | GuiKind::TextBox => {
            Content::Text(text_props(instance, kind))
        }
        GuiKind::ImageLabel | GuiKind::ImageButton => Content::Image(image_props(instance)),
        GuiKind::ScrollingFrame => Content::Scrolling(scrolling_props(instance)),
    };
    let children = map_children(instance, screen_gui, &child_selection, instances, targets);

    instances.insert(id, instance.clone());
    targets.insert(id, gui_target(instance, kind, screen_gui, groups, behavior));

    ObjectNode {
        id,
        name: instance.name(),
        kind,
        visible: bool_property(instance, "Visible").unwrap_or(true),
        position: udim2_property(instance, "Position").unwrap_or_default(),
        size,
        anchor_point: vector2_property(instance, "AnchorPoint").unwrap_or(Vector2::ZERO),
        rotation: f32_property(instance, "Rotation").unwrap_or(0.0),
        z_index: i32_property(instance, "ZIndex").unwrap_or(1),
        layout_order: i32_property(instance, "LayoutOrder").unwrap_or(0),
        automatic_size: enum_property(instance, "AutomaticSize")
            .map(automatic_size)
            .unwrap_or_default(),
        clips_descendants: bool_property(instance, "ClipsDescendants").unwrap_or(false)
            || instance.class_name() == "CanvasGroup",
        background,
        border,
        content,
        children,
    }
}

/// Builds the input-side description of one object.
fn gui_target(
    instance: &Instance,
    kind: GuiKind,
    screen_gui: u64,
    selection_groups: Vec<GuiTargetId>,
    behavior: [SelectionBehavior; 4],
) -> GuiTarget {
    let scrolling = kind == GuiKind::ScrollingFrame;
    let direction = enum_property(instance, "ScrollingDirection")
        .map(scrolling_direction)
        .unwrap_or(ScrollingDirection::XY);
    GuiTarget {
        id: GuiTargetId::new(instance.referent().get()),
        screen_gui,
        input_sink: enum_property(instance, "InputSink")
            .map(input_sink)
            .unwrap_or_default(),
        active: bool_property(instance, "Active").unwrap_or(false),
        interactable: bool_property(instance, "Interactable").unwrap_or(true),
        is_button: kind.is_button(),
        is_text_box: kind.is_text_box(),
        multiline: kind.is_text_box() && bool_property(instance, "MultiLine").unwrap_or(false),
        wheel_scrollable: scrolling
            && bool_property(instance, "ScrollingEnabled").unwrap_or(true)
            && direction.has_y(),
        modal: kind.is_button() && bool_property(instance, "Modal").unwrap_or(false),
        // The script host does not expose the touch gesture signals yet, so no
        // object can have a connected gesture handler.
        gesture_handler: false,
        selectable: bool_property(instance, "Selectable").unwrap_or(false),
        selection_order: i32_property(instance, "SelectionOrder").unwrap_or(0),
        selection_group: bool_property(instance, "SelectionGroup").unwrap_or(false),
        selection_groups,
        next_selection_up: ref_property(instance, "NextSelectionUp")
            .map(|referent| GuiTargetId::new(referent.get())),
        next_selection_down: ref_property(instance, "NextSelectionDown")
            .map(|referent| GuiTargetId::new(referent.get())),
        next_selection_left: ref_property(instance, "NextSelectionLeft")
            .map(|referent| GuiTargetId::new(referent.get())),
        next_selection_right: ref_property(instance, "NextSelectionRight")
            .map(|referent| GuiTargetId::new(referent.get())),
        selection_behavior_up: behavior[0],
        selection_behavior_down: behavior[1],
        selection_behavior_left: behavior[2],
        selection_behavior_right: behavior[3],
    }
}

/// Maps a `SelectionBehavior` enum value.
fn selection_behavior(value: u32) -> SelectionBehavior {
    match value {
        1 => SelectionBehavior::Stop,
        _ => SelectionBehavior::Escape,
    }
}

/// Builds the text properties of a label, button or box.
fn text_props(instance: &Instance, kind: GuiKind) -> TextProps {
    let mut props = TextProps::default();
    props.text = string_property(instance, "Text").unwrap_or_default();
    props.rich_text = bool_property(instance, "RichText").unwrap_or(false);
    props.font = font_face(instance);
    props.text_size = f32_property(instance, "TextSize").unwrap_or(props.text_size);
    props.line_height = f32_property(instance, "LineHeight").unwrap_or(props.line_height);
    props.text_scaled = bool_property(instance, "TextScaled").unwrap_or(false);
    props.wrapped = bool_property(instance, "TextWrapped").unwrap_or(false);
    props.truncate = enum_property(instance, "TextTruncate")
        .map(text_truncate)
        .unwrap_or_default();
    props.x_alignment = enum_property(instance, "TextXAlignment")
        .map(text_x_alignment)
        .unwrap_or_default();
    props.y_alignment = enum_property(instance, "TextYAlignment")
        .map(text_y_alignment)
        .unwrap_or_default();
    props.color = color3_property(instance, "TextColor3").unwrap_or(Color3::new(0.0, 0.0, 0.0));
    props.transparency = f32_property(instance, "TextTransparency").unwrap_or(0.0);
    let stroke_transparency = f32_property(instance, "TextStrokeTransparency").unwrap_or(1.0);
    props.stroke = (stroke_transparency < 1.0).then(|| TextStroke {
        color: color3_property(instance, "TextStrokeColor3").unwrap_or(Color3::new(0.0, 0.0, 0.0)),
        transparency: stroke_transparency,
        thickness: 1.0,
    });
    props.max_visible_graphemes = i32_property(instance, "MaxVisibleGraphemes").unwrap_or(-1);
    props.direction = enum_property(instance, "TextDirection")
        .map(text_direction)
        .unwrap_or_default();
    props.text_box = (kind == GuiKind::TextBox).then(|| TextBoxProps {
        placeholder_text: string_property(instance, "PlaceholderText").unwrap_or_default(),
        clear_text_on_focus: bool_property(instance, "ClearTextOnFocus").unwrap_or(true),
        multiline: bool_property(instance, "MultiLine").unwrap_or(false),
        editable: bool_property(instance, "TextEditable").unwrap_or(true),
        cursor_position: i32_property(instance, "CursorPosition").unwrap_or(-1),
        selection_start: i32_property(instance, "SelectionStart").unwrap_or(-1),
        // `HasFocus` is a `RobloxSecurity`, `NotScriptable` mirror the engine
        // owns; the script-facing read filter would hide it here.
        focused: matches!(
            instance.get_property_for_load("HasFocus"),
            Some(Variant::Bool(true))
        ),
    });
    props
}

/// Resolves the font face, preferring `FontFace` over the legacy enum.
fn font_face(instance: &Instance) -> FontFace {
    let Some(font) = font_property(instance, "FontFace") else {
        return FontFace::default();
    };
    FontFace {
        family: if font.family.is_empty() {
            rbx_gui::FontFamily::Default
        } else {
            rbx_gui::FontFamily::Named(font.family)
        },
        weight: rbx_gui::FontWeight::from_number(font.weight).unwrap_or_default(),
        italic: font.style == FontStyle::Italic,
    }
}

/// Builds the image content of an image label or button.
fn image_props(instance: &Instance) -> ImageProps {
    let rect_size = vector2_property(instance, "ImageRectSize").unwrap_or(Vector2::ZERO);
    let image_size = vector2_property(instance, "ContentImageSize")
        .filter(|size| size.x > 0.0 && size.y > 0.0)
        .unwrap_or(rect_size);
    ImageProps {
        image_size,
        rect_offset: vector2_property(instance, "ImageRectOffset").unwrap_or(Vector2::ZERO),
        rect_size,
        scale_type: enum_property(instance, "ScaleType")
            .map(scale_type)
            .unwrap_or_default(),
        slice_center: rect_property(instance, "SliceCenter").unwrap_or_default(),
        slice_scale: f32_property(instance, "SliceScale").unwrap_or(1.0),
        tile_size: udim2_property(instance, "TileSize")
            .unwrap_or_else(|| rbx_math::UDim2::from_scale(1.0, 1.0)),
        color: color3_property(instance, "ImageColor3").unwrap_or(Color3::new(1.0, 1.0, 1.0)),
        transparency: f32_property(instance, "ImageTransparency").unwrap_or(0.0),
        resample: enum_property(instance, "ResampleMode")
            .map(resample_mode)
            .unwrap_or_default(),
    }
}

/// Builds the canvas properties of a scrolling frame.
fn scrolling_props(instance: &Instance) -> ScrollingProps {
    ScrollingProps {
        canvas_size: udim2_property(instance, "CanvasSize")
            .unwrap_or_else(|| rbx_math::UDim2::new(0.0, 0.0, 2.0, 0.0)),
        canvas_position: vector2_property(instance, "CanvasPosition").unwrap_or(Vector2::ZERO),
        automatic_canvas_size: enum_property(instance, "AutomaticCanvasSize")
            .map(automatic_size)
            .unwrap_or_default(),
        scrolling_direction: enum_property(instance, "ScrollingDirection")
            .map(scrolling_direction)
            .unwrap_or_default(),
        vertical_scroll_bar_inset: enum_property(instance, "VerticalScrollBarInset")
            .map(scroll_bar_inset)
            .unwrap_or_default(),
        horizontal_scroll_bar_inset: enum_property(instance, "HorizontalScrollBarInset")
            .map(scroll_bar_inset)
            .unwrap_or_default(),
        scroll_bar_thickness: i32_property(instance, "ScrollBarThickness").unwrap_or(12) as f32,
        scrolling_enabled: bool_property(instance, "ScrollingEnabled").unwrap_or(true),
    }
}

/// Maps one modifier class to its GUI node.
fn map_modifier(instance: &Instance, class: &str) -> Option<Node> {
    let id = node_id(instance);
    Some(match class {
        "UIListLayout" => {
            let fill_direction = enum_property(instance, "FillDirection")
                .map(fill_direction)
                .unwrap_or_default();
            let padding = udim_property(instance, "Padding").unwrap_or_else(|| {
                let name = if fill_direction == FillDirection::Horizontal {
                    "HorizontalPadding"
                } else {
                    "VerticalPadding"
                };
                udim_property(instance, name).unwrap_or_default()
            });
            Node::ListLayout(ListLayout {
                id,
                fill_direction,
                padding,
                horizontal_alignment: enum_property(instance, "HorizontalAlignment")
                    .map(horizontal_alignment)
                    .unwrap_or_default(),
                vertical_alignment: enum_property(instance, "VerticalAlignment")
                    .map(vertical_alignment)
                    .unwrap_or_default(),
                sort_order: enum_property(instance, "SortOrder")
                    .map(sort_order)
                    .unwrap_or_default(),
                wraps: bool_property(instance, "Wraps").unwrap_or(false),
                horizontal_flex: enum_property(instance, "HorizontalFlex")
                    .map(ui_flex_alignment)
                    .unwrap_or_default(),
                vertical_flex: enum_property(instance, "VerticalFlex")
                    .map(ui_flex_alignment)
                    .unwrap_or_default(),
                item_line_alignment: enum_property(instance, "ItemLineAlignment")
                    .map(item_line_alignment)
                    .unwrap_or_default(),
            })
        }
        "UIGridLayout" => Node::GridLayout(GridLayout {
            id,
            cell_size: udim2_property(instance, "CellSize")
                .unwrap_or_else(|| rbx_math::UDim2::from_offset(100.0, 100.0)),
            cell_padding: udim2_property(instance, "CellPadding")
                .unwrap_or_else(|| rbx_math::UDim2::from_offset(5.0, 5.0)),
            fill_direction: enum_property(instance, "FillDirection")
                .map(fill_direction)
                .unwrap_or(FillDirection::Horizontal),
            max_cells: i32_property(instance, "FillDirectionMaxCells")
                .unwrap_or(0)
                .max(0) as u32,
            start_corner: enum_property(instance, "StartCorner")
                .map(start_corner)
                .unwrap_or_default(),
            horizontal_alignment: enum_property(instance, "HorizontalAlignment")
                .map(horizontal_alignment)
                .unwrap_or_default(),
            vertical_alignment: enum_property(instance, "VerticalAlignment")
                .map(vertical_alignment)
                .unwrap_or_default(),
            sort_order: enum_property(instance, "SortOrder")
                .map(sort_order)
                .unwrap_or_default(),
        }),
        "UITableLayout" => Node::TableLayout(TableLayout {
            id,
            major_axis: enum_property(instance, "MajorAxis")
                .map(table_major_axis)
                .unwrap_or_default(),
            fill_direction: enum_property(instance, "FillDirection")
                .map(fill_direction)
                .unwrap_or_default(),
            padding: udim2_property(instance, "Padding").unwrap_or_default(),
            fill_empty_space_columns: bool_property(instance, "FillEmptySpaceColumns")
                .unwrap_or(false),
            fill_empty_space_rows: bool_property(instance, "FillEmptySpaceRows").unwrap_or(false),
            horizontal_alignment: enum_property(instance, "HorizontalAlignment")
                .map(horizontal_alignment)
                .unwrap_or_default(),
            vertical_alignment: enum_property(instance, "VerticalAlignment")
                .map(vertical_alignment)
                .unwrap_or_default(),
            sort_order: enum_property(instance, "SortOrder")
                .map(sort_order)
                .unwrap_or_default(),
        }),
        "UIPageLayout" => Node::PageLayout(PageLayout {
            id,
            fill_direction: enum_property(instance, "FillDirection")
                .map(fill_direction)
                .unwrap_or(FillDirection::Horizontal),
            padding: udim_property(instance, "Padding").unwrap_or_default(),
            current_page: ref_property(instance, "CurrentPage").map(|r| NodeId(r.get())),
            circular: bool_property(instance, "Circular").unwrap_or(false),
            animated: bool_property(instance, "Animated").unwrap_or(true),
            tween_time: f32_property(instance, "TweenTime").unwrap_or(1.0),
            sort_order: enum_property(instance, "SortOrder")
                .map(sort_order)
                .unwrap_or_default(),
        }),
        "UIPadding" => Node::Padding(Padding {
            id,
            left: udim_property(instance, "PaddingLeft").unwrap_or_default(),
            right: udim_property(instance, "PaddingRight").unwrap_or_default(),
            top: udim_property(instance, "PaddingTop").unwrap_or_default(),
            bottom: udim_property(instance, "PaddingBottom").unwrap_or_default(),
        }),
        "UIScale" => Node::Scale(Scale {
            id,
            scale: f32_property(instance, "Scale").unwrap_or(1.0),
        }),
        "UICorner" => Node::Corner(Corner::uniform(
            id,
            udim_property(instance, "CornerRadius")
                .unwrap_or_else(|| rbx_math::UDim::new(0.0, 8.0)),
        )),
        "UIStroke" => Node::Stroke(Stroke {
            id,
            thickness: f32_property(instance, "Thickness").unwrap_or(1.0),
            color: color3_property(instance, "Color").unwrap_or(Color3::new(0.0, 0.0, 0.0)),
            transparency: f32_property(instance, "Transparency").unwrap_or(0.0),
            apply_mode: enum_property(instance, "ApplyStrokeMode")
                .map(apply_stroke_mode)
                .unwrap_or_default(),
            line_join: enum_property(instance, "LineJoinMode")
                .map(line_join_mode)
                .unwrap_or_default(),
            enabled: bool_property(instance, "Enabled").unwrap_or(true),
            border_position: enum_property(instance, "BorderStrokePosition")
                .map(border_stroke_position)
                .unwrap_or_default(),
            border_offset: udim_property(instance, "BorderOffset").unwrap_or_default(),
            sizing_mode: enum_property(instance, "StrokeSizingMode")
                .map(stroke_sizing_mode)
                .unwrap_or_default(),
            z_index: i32_property(instance, "ZIndex").unwrap_or(1),
            gradient: instance
                .find_first_child_of_class("UIGradient")
                .as_ref()
                .map(map_gradient),
        }),
        "UIGradient" => Node::Gradient(map_gradient(instance)),
        "UIFlexItem" => Node::FlexItem(FlexItem {
            id,
            flex_mode: enum_property(instance, "FlexMode")
                .map(ui_flex_mode)
                .unwrap_or_default(),
            grow_ratio: f32_property(instance, "GrowRatio").unwrap_or(0.0),
            shrink_ratio: f32_property(instance, "ShrinkRatio").unwrap_or(0.0),
            item_line_alignment: enum_property(instance, "ItemLineAlignment")
                .map(item_line_alignment)
                .unwrap_or_default(),
        }),
        "UISizeConstraint" => Node::SizeConstraint(SizeConstraint {
            id,
            min_size: vector2_property(instance, "MinSize").unwrap_or(Vector2::ZERO),
            max_size: vector2_property(instance, "MaxSize")
                .unwrap_or(Vector2::new(f32::INFINITY, f32::INFINITY)),
        }),
        "UIAspectRatioConstraint" => Node::AspectRatioConstraint(AspectRatioConstraint {
            id,
            ratio: f32_property(instance, "AspectRatio").unwrap_or(1.0),
            aspect_type: enum_property(instance, "AspectType")
                .map(aspect_type)
                .unwrap_or_default(),
            dominant_axis: enum_property(instance, "DominantAxis")
                .map(dominant_axis)
                .unwrap_or_default(),
        }),
        "UITextSizeConstraint" => Node::TextSizeConstraint(TextSizeConstraint {
            id,
            min_text_size: f32_property(instance, "MinTextSize").unwrap_or(1.0),
            max_text_size: f32_property(instance, "MaxTextSize").unwrap_or(100.0),
        }),
        _ => return None,
    })
}

/// Maps a `UIGradient` instance.
fn map_gradient(instance: &Instance) -> Gradient {
    let id = node_id(instance);
    let default = Gradient::new(id);
    Gradient {
        id,
        color: color_sequence_property(instance, "Color").unwrap_or(default.color),
        transparency: number_sequence_property(instance, "Transparency")
            .unwrap_or(default.transparency),
        kind: enum_property(instance, "Type")
            .map(gradient_type)
            .unwrap_or_default(),
        rotation: f32_property(instance, "Rotation").unwrap_or(0.0),
        offset: vector2_property(instance, "Offset").unwrap_or(Vector2::ZERO),
        scale: f32_property(instance, "Scale").unwrap_or(1.0),
        tile_mode: enum_property(instance, "TileMode")
            .map(tile_mode)
            .unwrap_or_default(),
        enabled: bool_property(instance, "Enabled").unwrap_or(true),
    }
}

/// Maps the class name of a `GuiObject` derivative.
fn gui_kind(class: &str) -> Option<GuiKind> {
    Some(match class {
        "Frame" | "CanvasGroup" => GuiKind::Frame,
        "TextLabel" => GuiKind::TextLabel,
        "TextButton" => GuiKind::TextButton,
        "TextBox" => GuiKind::TextBox,
        "ImageLabel" => GuiKind::ImageLabel,
        "ImageButton" => GuiKind::ImageButton,
        "ScrollingFrame" => GuiKind::ScrollingFrame,
        _ => return None,
    })
}

fn automatic_size(value: u32) -> AutomaticSize {
    match value {
        1 => AutomaticSize::X,
        2 => AutomaticSize::Y,
        3 => AutomaticSize::XY,
        _ => AutomaticSize::None,
    }
}

fn z_index_behavior(value: u32) -> ZIndexBehavior {
    match value {
        0 => ZIndexBehavior::Global,
        _ => ZIndexBehavior::Sibling,
    }
}

fn screen_insets(value: u32) -> ScreenInsets {
    match value {
        0 => ScreenInsets::None,
        1 => ScreenInsets::DeviceSafeInsets,
        // `CoreUISafeInsets` (2) and the newer `TopbarSafeInsets` (3), which
        // the GUI crate does not model separately, both use the core area.
        _ => ScreenInsets::CoreUISafeInsets,
    }
}

fn fill_direction(value: u32) -> FillDirection {
    match value {
        0 => FillDirection::Horizontal,
        _ => FillDirection::Vertical,
    }
}

fn horizontal_alignment(value: u32) -> HorizontalAlignment {
    match value {
        0 => HorizontalAlignment::Center,
        2 => HorizontalAlignment::Right,
        _ => HorizontalAlignment::Left,
    }
}

fn vertical_alignment(value: u32) -> VerticalAlignment {
    match value {
        0 => VerticalAlignment::Center,
        2 => VerticalAlignment::Bottom,
        _ => VerticalAlignment::Top,
    }
}

fn sort_order(value: u32) -> SortOrder {
    match value {
        0 => SortOrder::Name,
        1 => SortOrder::Custom,
        _ => SortOrder::LayoutOrder,
    }
}

fn start_corner(value: u32) -> StartCorner {
    match value {
        1 => StartCorner::TopRight,
        2 => StartCorner::BottomLeft,
        3 => StartCorner::BottomRight,
        _ => StartCorner::TopLeft,
    }
}

fn table_major_axis(value: u32) -> TableMajorAxis {
    match value {
        1 => TableMajorAxis::ColumnMajor,
        _ => TableMajorAxis::RowMajor,
    }
}

fn ui_flex_mode(value: u32) -> UIFlexMode {
    match value {
        1 => UIFlexMode::Grow,
        2 => UIFlexMode::Shrink,
        3 => UIFlexMode::Fill,
        4 => UIFlexMode::Custom,
        _ => UIFlexMode::None,
    }
}

fn ui_flex_alignment(value: u32) -> UIFlexAlignment {
    match value {
        1 => UIFlexAlignment::Fill,
        2 => UIFlexAlignment::SpaceAround,
        3 => UIFlexAlignment::SpaceBetween,
        4 => UIFlexAlignment::SpaceEvenly,
        _ => UIFlexAlignment::None,
    }
}

fn item_line_alignment(value: u32) -> ItemLineAlignment {
    match value {
        1 => ItemLineAlignment::Start,
        2 => ItemLineAlignment::Center,
        3 => ItemLineAlignment::End,
        4 => ItemLineAlignment::Stretch,
        _ => ItemLineAlignment::Automatic,
    }
}

fn aspect_type(value: u32) -> AspectType {
    match value {
        1 => AspectType::ScaleWithParentSize,
        _ => AspectType::FitWithinMaxSize,
    }
}

fn dominant_axis(value: u32) -> DominantAxis {
    match value {
        1 => DominantAxis::Height,
        _ => DominantAxis::Width,
    }
}

fn border_stroke_position(value: u32) -> BorderStrokePosition {
    match value {
        1 => BorderStrokePosition::Center,
        2 => BorderStrokePosition::Inner,
        _ => BorderStrokePosition::Outer,
    }
}

fn stroke_sizing_mode(value: u32) -> StrokeSizingMode {
    match value {
        1 => StrokeSizingMode::ScaledSize,
        _ => StrokeSizingMode::FixedSize,
    }
}

fn apply_stroke_mode(value: u32) -> ApplyStrokeMode {
    match value {
        1 => ApplyStrokeMode::Border,
        _ => ApplyStrokeMode::Contextual,
    }
}

fn line_join_mode(value: u32) -> LineJoinMode {
    match value {
        1 => LineJoinMode::Bevel,
        2 => LineJoinMode::Miter,
        _ => LineJoinMode::Round,
    }
}

fn resample_mode(value: u32) -> ResampleMode {
    match value {
        1 => ResampleMode::Pixelated,
        _ => ResampleMode::Default,
    }
}

fn scale_type(value: u32) -> ScaleType {
    match value {
        1 => ScaleType::Slice,
        2 => ScaleType::Tile,
        3 => ScaleType::Fit,
        4 => ScaleType::Crop,
        _ => ScaleType::Stretch,
    }
}

fn text_truncate(value: u32) -> TextTruncate {
    match value {
        1 => TextTruncate::AtEnd,
        2 => TextTruncate::SplitWord,
        _ => TextTruncate::None,
    }
}

fn text_x_alignment(value: u32) -> TextXAlignment {
    match value {
        1 => TextXAlignment::Right,
        2 => TextXAlignment::Center,
        _ => TextXAlignment::Left,
    }
}

fn text_y_alignment(value: u32) -> TextYAlignment {
    match value {
        1 => TextYAlignment::Center,
        2 => TextYAlignment::Bottom,
        _ => TextYAlignment::Top,
    }
}

fn text_direction(value: u32) -> TextDirection {
    match value {
        1 => TextDirection::LeftToRight,
        2 => TextDirection::RightToLeft,
        _ => TextDirection::Auto,
    }
}

fn scroll_bar_inset(value: u32) -> ScrollBarInset {
    match value {
        1 => ScrollBarInset::ScrollBar,
        2 => ScrollBarInset::Always,
        _ => ScrollBarInset::None,
    }
}

fn scrolling_direction(value: u32) -> ScrollingDirection {
    match value {
        1 => ScrollingDirection::X,
        2 => ScrollingDirection::Y,
        4 => ScrollingDirection::XY,
        _ => ScrollingDirection::default(),
    }
}

fn gradient_type(value: u32) -> GradientType {
    match value {
        1 => GradientType::Radial,
        2 => GradientType::Conical,
        3 => GradientType::Elliptical,
        _ => GradientType::Linear,
    }
}

fn tile_mode(value: u32) -> TileMode {
    match value {
        1 => TileMode::Repeat,
        2 => TileMode::Mirror,
        _ => TileMode::Clamp,
    }
}

fn input_sink(value: u32) -> rbx_input::InputSink {
    match value {
        1 => rbx_input::InputSink::Activate,
        100 => rbx_input::InputSink::All,
        _ => rbx_input::InputSink::None,
    }
}
