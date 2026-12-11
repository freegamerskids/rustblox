-- rustblox design tokens.
--
-- This fragment is embedded at the top of each core UI module. It defines
-- `Theme` but never returns: `components.luau` follows in the same IIFE and
-- exposes it as `UI.Theme`. The token table is the single source of truth for
-- the visual identity documented in docs/spec/ui-design.md.
--
-- Nothing here copies a Roblox palette, measurement or asset. The accent is
-- rust orange, chosen to read as rustblox rather than as another product.

-- Engine Color3 components are linear radiance, so a display palette entry is
-- converted from its sRGB bytes exactly once here. UI code only ever sees the
-- linear token.
local function srgb(red, green, blue)
    local function channel(value)
        local c = value / 255
        if c <= 0.04045 then
            return c / 12.92
        end
        return ((c + 0.055) / 1.055) ^ 2.4
    end
    return Color3.new(channel(red), channel(green), channel(blue))
end

local Theme = {
    name = "rustblox",
    palette = {
        -- The table lists display sRGB bytes; Color3 components are linear
        -- radiance (docs/spec/rendering.md), so each token is converted.
        canvas = srgb(13, 15, 18),
        surface = srgb(19, 22, 27),
        raised = srgb(25, 29, 35),
        hover = srgb(33, 38, 46),
        pressed = srgb(15, 18, 22),
        border = srgb(44, 50, 60),
        borderStrong = srgb(62, 70, 83),
        text = srgb(230, 233, 239),
        textMuted = srgb(158, 167, 181),
        textSubtle = srgb(108, 117, 131),
        accent = srgb(200, 109, 62),
        accentHover = srgb(220, 126, 76),
        accentPressed = srgb(172, 90, 48),
        onAccent = srgb(22, 16, 12),
        success = srgb(94, 170, 120),
        warning = srgb(214, 166, 74),
        danger = srgb(212, 88, 88),
        dangerHover = srgb(230, 104, 104),
        dangerSurface = srgb(52, 26, 28),
        scrim = srgb(5, 6, 8),
        transparent = srgb(0, 0, 0),
    },
    type = {
        micro = 10,
        caption = 11,
        small = 12,
        body = 13,
        label = 14,
        subhead = 16,
        title = 20,
        display = 24,
    },
    space = {
        xxs = 2,
        xs = 4,
        sm = 8,
        md = 12,
        lg = 16,
        xl = 24,
        xxl = 32,
    },
    radius = {
        sm = 4,
        md = 8,
        lg = 12,
        pill = 999,
    },
    stroke = 1,
    motion = {
        hover = 0.12,
        press = 0.16,
        panel = 0.18,
        modal = 0.24,
    },
    topbar = {
        height = 40,
        inset = 8,
        gap = 4,
        button = 28,
    },
    hotbar = {
        count = 10,
        slot = 48,
        gap = 4,
        margin = 12,
    },
    icon = {
        size = 16,
        stroke = 1.5,
    },
}

-- Named lookup with a text fallback so a mistyped role is visible, not silent.
function Theme.color(role)
    return Theme.palette[role] or Theme.palette.text
end

-- The system font is the engine default: rustblox never requests a Roblox
-- font family. This helper documents that choice for callers that pass a
-- family through.
function Theme.font()
    return nil
end

Theme.version_text = function()
    local StarterGui = game:GetService("StarterGui")
    local ok, value = pcall(function()
        return StarterGui:GetCore("Version")
    end)
    if not ok or type(value) ~= "string" or value == "" then
        return "vdev"
    end
    local tail = string.match(value, "^rustblox%s+(.+)$")
    if tail ~= nil then
        return "v" .. tail
    end
    return value
end
