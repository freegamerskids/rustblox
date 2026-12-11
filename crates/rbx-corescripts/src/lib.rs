//! Original Luau sources for the rustblox core user interface and the default
//! player scripts.
//!
//! The core UI modules are plain Luau text compiled with [`include_str!`]; they
//! are not representations of Roblox's proprietary CoreScripts. Each module
//! creates its own `ScreenGui` under the client-only `CoreGui` service and uses
//! the same `Instance`, GUI, input and `StarterGui`/`GuiService` APIs a place
//! script uses. The observable contract is `docs/spec/coregui.md`; the visual
//! identity is `docs/spec/ui-design.md`.
//!
//! `luau/theme.luau` holds the design tokens and `luau/components.luau` the
//! shared widgets. They are source fragments, not separate scripts: each
//! embedded module is assembled with them inside one local IIFE, so the module
//! set still has no shared Lua state and every module can be loaded alone.
//! [`ui_prelude_source`] exposes the same prelude to tests.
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

/// Assembles a module body with the shared design system in a local scope.
macro_rules! with_ui {
    ($body:literal) => {
        concat!(
            "local Theme, UI = (function()\n",
            include_str!("luau/theme.luau"),
            "\n",
            include_str!("luau/components.luau"),
            "\nreturn Theme, UI\nend)()\n",
            include_str!($body),
        )
    };
}

/// The canonical boot order of the embedded modules.
///
/// A client starts these modules before any place script. A module later in the
/// list may rely on the topbar created by [`Self`]'s first entry; the modules
/// otherwise communicate through attributes on `CoreGui`, never through
/// sharing Lua state.
pub const BOOT_ORDER: [&str; 8] = [
    "Topbar",
    "PlayerList",
    "Backpack",
    "Chat",
    "Health",
    "Notifications",
    "EscapeMenu",
    "Loading",
];

/// The embedded modules, in [`BOOT_ORDER`].
static SCRIPTS: [CoreScript; 8] = [
    CoreScript {
        name: "Topbar",
        source: with_ui!("luau/topbar.luau"),
    },
    CoreScript {
        name: "PlayerList",
        source: with_ui!("luau/player_list.luau"),
    },
    CoreScript {
        name: "Backpack",
        source: with_ui!("luau/backpack.luau"),
    },
    CoreScript {
        name: "Chat",
        source: with_ui!("luau/chat.luau"),
    },
    CoreScript {
        name: "Health",
        source: with_ui!("luau/health.luau"),
    },
    CoreScript {
        name: "Notifications",
        source: with_ui!("luau/notifications.luau"),
    },
    CoreScript {
        name: "EscapeMenu",
        source: with_ui!("luau/escape_menu.luau"),
    },
    CoreScript {
        name: "Loading",
        source: with_ui!("luau/loading.luau"),
    },
];

/// The instance name the host gives the default `PlayerModule` ModuleScript.
pub const PLAYER_MODULE_NAME: &str = "PlayerModule";
/// The instance name the host gives the `PlayerScriptsLoader` LocalScript.
pub const PLAYER_SCRIPTS_LOADER_NAME: &str = "PlayerScriptsLoader";

/// The design-system prelude `theme.luau` and `components.luau` produce.
///
/// It defines `Theme` and `UI` locals and can be prepended to a test chunk.
pub fn ui_prelude_source() -> &'static str {
    concat!(
        "local Theme, UI = (function()\n",
        include_str!("luau/theme.luau"),
        "\n",
        include_str!("luau/components.luau"),
        "\nreturn Theme, UI\nend)()\n",
    )
}

/// The original Luau source of the default `PlayerModule`.
///
/// The module is a plain `ModuleScript`; `GetControls`, `GetCameras` and
/// `GetClickToMoveController` start the controllers the first time they are
/// called. The observable contract is `docs/spec/client-app.md`.
pub fn player_module_source() -> &'static str {
    include_str!("luau/player_module.luau")
}

/// The original Luau source of the `PlayerScriptsLoader` LocalScript.
///
/// It requires the sibling `PlayerModule` and calls the three getters so the
/// default behaviour exists even in a place with no client scripts.
pub fn player_scripts_loader_source() -> &'static str {
    include_str!("luau/player_scripts_loader.luau")
}

/// The embedded modules, in boot order.
pub fn scripts() -> &'static [CoreScript] {
    &SCRIPTS
}

/// Looks up one embedded module by its instance name.
pub fn script(name: &str) -> Option<&'static CoreScript> {
    SCRIPTS.iter().find(|script| script.name == name)
}
