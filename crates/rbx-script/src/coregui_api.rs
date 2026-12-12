//! Host-facing state behind the public `CoreGui` script surface.
//!
//! The native core UI host installs one [`CoreGuiService`] on a client
//! `ScriptContext`. `StarterGui:SetCoreGuiEnabled`, `StarterGui:SetCore`,
//! `GuiService.TopbarInset`, `GuiService:GetGuiInset` and
//! `GuiService:SetMenuIsOpen` read and write this registry. The plain types
//! here keep `rbx-script` independent of the core UI modules and their
//! instance tree.

use rbx_math::Rect;

/// One `CoreGuiType` item.
///
/// The numeric values are the pinned API-dump values. `PlayerList`, `Health`,
/// `Backpack` and `Chat` are implemented by rustblox; the remaining items are
/// accepted and stored for compatibility but no panel consumes them yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoreGuiType {
    /// `Enum.CoreGuiType.PlayerList` (0).
    PlayerList,
    /// `Enum.CoreGuiType.Health` (1).
    Health,
    /// `Enum.CoreGuiType.Backpack` (2).
    Backpack,
    /// `Enum.CoreGuiType.Chat` (3).
    Chat,
    /// `Enum.CoreGuiType.All` (4).
    All,
    /// `Enum.CoreGuiType.EmotesMenu` (5).
    EmotesMenu,
    /// `Enum.CoreGuiType.SelfView` (6).
    SelfView,
    /// `Enum.CoreGuiType.Captures` (7).
    Captures,
    /// `Enum.CoreGuiType.AvatarSwitcher` (8).
    AvatarSwitcher,
    /// `Enum.CoreGuiType.ExperienceShop` (9).
    ExperienceShop,
}

impl CoreGuiType {
    /// The pinned `CoreGuiType` numeric value.
    pub const fn value(self) -> u32 {
        match self {
            Self::PlayerList => 0,
            Self::Health => 1,
            Self::Backpack => 2,
            Self::Chat => 3,
            Self::All => 4,
            Self::EmotesMenu => 5,
            Self::SelfView => 6,
            Self::Captures => 7,
            Self::AvatarSwitcher => 8,
            Self::ExperienceShop => 9,
        }
    }

    /// Resolves a reflected `CoreGuiType` value.
    pub const fn from_value(value: u32) -> Option<Self> {
        Some(match value {
            0 => Self::PlayerList,
            1 => Self::Health,
            2 => Self::Backpack,
            3 => Self::Chat,
            4 => Self::All,
            5 => Self::EmotesMenu,
            6 => Self::SelfView,
            7 => Self::Captures,
            8 => Self::AvatarSwitcher,
            9 => Self::ExperienceShop,
            _ => return None,
        })
    }

    /// The item name script sees.
    pub const fn name(self) -> &'static str {
        match self {
            Self::PlayerList => "PlayerList",
            Self::Health => "Health",
            Self::Backpack => "Backpack",
            Self::Chat => "Chat",
            Self::All => "All",
            Self::EmotesMenu => "EmotesMenu",
            Self::SelfView => "SelfView",
            Self::Captures => "Captures",
            Self::AvatarSwitcher => "AvatarSwitcher",
            Self::ExperienceShop => "ExperienceShop",
        }
    }

    /// Whether rustblox draws a panel for this item.
    pub const fn implemented(self) -> bool {
        matches!(
            self,
            Self::PlayerList | Self::Health | Self::Backpack | Self::Chat
        )
    }
}

/// One queued `StarterGui:SetCore("SendNotification", ...)` payload.
#[derive(Debug, Clone, PartialEq)]
pub struct CoreNotification {
    /// The notification title.
    pub title: String,
    /// The notification body text.
    pub text: String,
    /// An optional content id for an original icon; unused by the embedded
    /// notifications module, which draws text only.
    pub icon: Option<String>,
    /// Display duration in seconds, already clamped by the script layer.
    pub duration: f32,
}

/// The client core UI registry.
///
/// Every method takes `&self`; an implementation uses interior mutability so a
/// script call from inside an input handler stays safe.
pub trait CoreGuiService {
    /// Stores one `CoreGuiType` toggle. `All` applies to every item.
    fn set_enabled(&self, kind: CoreGuiType, enabled: bool);

    /// Reads one `CoreGuiType` toggle.
    fn enabled(&self, kind: CoreGuiType) -> bool;

    /// The current `GuiService.TopbarInset` rectangle.
    fn topbar_inset(&self) -> Rect;

    /// Replaces `GuiService.TopbarInset`.
    fn set_topbar_inset(&self, inset: Rect);

    /// The current `GuiService.MenuIsOpen` value.
    fn menu_is_open(&self) -> bool;

    /// Updates the menu state reported to scripts.
    fn set_menu_is_open(&self, open: bool, menu: Option<String>);

    /// The current `GuiService:GetInspectMenuEnabled()` value.
    fn inspect_menu_enabled(&self) -> bool {
        true
    }

    /// Updates the inspect-menu availability reported to scripts.
    fn set_inspect_menu_enabled(&self, _enabled: bool) {}

    /// Whether the emotes menu reports itself open.
    fn emotes_menu_open(&self) -> bool {
        false
    }

    /// Updates the emotes-menu state reported to scripts.
    fn set_emotes_menu_open(&self, _open: bool) {}

    /// Queues one notification for the notifications module.
    fn send_notification(&self, notification: CoreNotification);

    /// Takes the oldest queued notification, if any.
    fn take_notification(&self) -> Option<CoreNotification>;

    /// The implementation version reported by `StarterGui:GetCore("Version")`.
    fn core_version(&self) -> String;
}
