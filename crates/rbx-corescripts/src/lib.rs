//! Original Luau sources for the rustblox core user interface.
//!
//! The modules are plain Luau text compiled with [`include_str!`]; they are not
//! representations of Roblox's proprietary CoreScripts. Each module creates
//! its own `ScreenGui` under the client-only `CoreGui` service and uses the
//! same `Instance`, GUI, input and `StarterGui`/`GuiService` APIs a place
//! script uses. The observable contract is `docs/spec/coregui.md`.
//!
//! The fixed [`BOOT_ORDER`] starts the topbar first: it reports the topbar
//! inset and creates the toggles the other modules react to. A host may replace
//! the whole set with user-supplied sources; see `rbx_coregui`'s loader.

/// One embedded core UI module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreScript {
    /// The script instance name.
    pub name: &'static str,
    /// The Luau source text.
    pub source: &'static str,
}

/// The canonical boot order of the embedded modules.
///
/// A client starts these modules before any place script. A module later in the
/// list may rely on the topbar created by [`Self`]'s first entry; the modules
/// otherwise communicate through attributes on `CoreGui`, never through
/// sharing Lua state.
pub const BOOT_ORDER: [&str; 7] = [
    "Topbar",
    "PlayerList",
    "Backpack",
    "Chat",
    "Health",
    "Notifications",
    "EscapeMenu",
];

/// The embedded modules, in [`BOOT_ORDER`].
static SCRIPTS: [CoreScript; 7] = [
    CoreScript {
        name: "Topbar",
        source: include_str!("luau/topbar.luau"),
    },
    CoreScript {
        name: "PlayerList",
        source: include_str!("luau/player_list.luau"),
    },
    CoreScript {
        name: "Backpack",
        source: include_str!("luau/backpack.luau"),
    },
    CoreScript {
        name: "Chat",
        source: include_str!("luau/chat.luau"),
    },
    CoreScript {
        name: "Health",
        source: include_str!("luau/health.luau"),
    },
    CoreScript {
        name: "Notifications",
        source: include_str!("luau/notifications.luau"),
    },
    CoreScript {
        name: "EscapeMenu",
        source: include_str!("luau/escape_menu.luau"),
    },
];

/// The embedded modules, in boot order.
pub fn scripts() -> &'static [CoreScript] {
    &SCRIPTS
}

/// Looks up one embedded module by its instance name.
pub fn script(name: &str) -> Option<&'static CoreScript> {
    SCRIPTS.iter().find(|script| script.name == name)
}
