-- rustblox core UI: escape menu.
--
-- Escape or the topbar Menu button opens a centered modal with Resume,
-- Settings and Leave. The header is left-aligned and Leave is the only row
-- with danger styling. Settings is a minimal stub: it toggles the engine's
-- mute flag. Leave raises a CoreGui attribute the player host turns into a
-- session exit. This is an original design; the tokens live in theme.luau and
-- the contract in docs/spec/ui-design.md.

local GuiService = game:GetService("GuiService")
local ContextActionService = game:GetService("ContextActionService")
local CoreGui = game:GetService("CoreGui")

local screen = Instance.new("ScreenGui")
screen.Name = "CoreEscapeMenu"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 50
screen.ResetOnSpawn = false
screen.Enabled = false
screen.Parent = CoreGui

local scrim = Instance.new("Frame")
scrim.Name = "Scrim"
scrim.Size = UDim2.new(1, 0, 1, 0)
scrim.BackgroundColor3 = Theme.color("scrim")
scrim.BackgroundTransparency = 0.4
scrim.BorderSizePixel = 0
scrim.Active = true
scrim.Parent = screen

local panel, content = UI.Modal(screen, {
    name = "Panel",
    anchor = Vector2.new(0.5, 0.5),
    position = UDim2.new(0.5, 0, 0.5, 0),
    size = UDim2.fromOffset(380, 360),
    title = "Menu",
    subtitle = "rustblox core UI",
    onClose = function()
        CoreGui:SetAttribute("RustbloxMenu", false)
    end,
})

local main = Instance.new("Frame")
main.Name = "Main"
main.Size = UDim2.new(1, 0, 1, 0)
main.BackgroundTransparency = 1
main.BorderSizePixel = 0
main.Parent = content

local mainLayout = Instance.new("UIListLayout")
mainLayout.FillDirection = Enum.FillDirection.Vertical
mainLayout.SortOrder = Enum.SortOrder.LayoutOrder
mainLayout.Padding = UDim.new(0, 6)
mainLayout.Parent = main

local resume = UI.Button(main, {
    name = "Resume",
    variant = "row",
    text = "Resume",
    detail = "Esc",
    order = 1,
})
local settingsButton = UI.Button(main, {
    name = "Settings",
    variant = "row",
    text = "Settings",
    detail = "Sound",
    order = 2,
})
local leave = UI.Button(main, {
    name = "Leave",
    variant = "dangerRow",
    text = "Leave",
    order = 3,
})

local settings = Instance.new("Frame")
settings.Name = "SettingsPage"
settings.Size = UDim2.new(1, 0, 1, 0)
settings.BackgroundTransparency = 1
settings.BorderSizePixel = 0
settings.Visible = false
settings.Parent = content

local settingsLayout = Instance.new("UIListLayout")
settingsLayout.FillDirection = Enum.FillDirection.Vertical
settingsLayout.SortOrder = Enum.SortOrder.LayoutOrder
settingsLayout.Padding = UDim.new(0, 6)
settingsLayout.Parent = settings

local settingsTitle = Instance.new("TextLabel")
settingsTitle.Name = "Heading"
settingsTitle.LayoutOrder = 0
settingsTitle.Size = UDim2.new(1, 0, 0, 22)
settingsTitle.BackgroundTransparency = 1
settingsTitle.BorderSizePixel = 0
settingsTitle.Text = "Settings"
settingsTitle.TextColor3 = Theme.color("text")
settingsTitle.TextSize = Theme.type.subhead
settingsTitle.TextXAlignment = Enum.TextXAlignment.Left
settingsTitle.Parent = settings

local muteButton = UI.Button(settings, {
    name = "MuteToggle",
    variant = "row",
    text = "Sound: On",
    order = 1,
})
local back = UI.Button(settings, {
    name = "Back",
    variant = "row",
    text = "Back",
    order = 2,
})

local settingsHint = Instance.new("TextLabel")
settingsHint.Name = "Hint"
settingsHint.LayoutOrder = 3
settingsHint.Size = UDim2.new(1, 0, 0, 52)
settingsHint.BackgroundTransparency = 1
settingsHint.BorderSizePixel = 0
settingsHint.Text = "Volume, graphics and input settings are not implemented yet."
settingsHint.TextColor3 = Theme.color("textSubtle")
settingsHint.TextSize = Theme.type.caption
settingsHint.TextWrapped = true
settingsHint.TextXAlignment = Enum.TextXAlignment.Left
settingsHint.TextYAlignment = Enum.TextYAlignment.Top
settingsHint.Parent = settings

UI.Divider(panel, {
    name = "FooterDivider",
    position = UDim2.new(0, Theme.space.xl, 1, -46),
    size = UDim2.new(1, -Theme.space.xl * 2, 0, 1),
})

local footerBadge = UI.VersionBadge(panel, {
    position = UDim2.new(0, Theme.space.xl, 1, -36),
})

local footerHint = Instance.new("TextLabel")
footerHint.Name = "FooterHint"
footerHint.AnchorPoint = Vector2.new(1, 0)
footerHint.Position = UDim2.new(1, -Theme.space.xl, 1, -33)
footerHint.Size = UDim2.fromOffset(90, 16)
footerHint.BackgroundTransparency = 1
footerHint.BorderSizePixel = 0
footerHint.Text = "Esc to close"
footerHint.TextColor3 = Theme.color("textSubtle")
footerHint.TextSize = Theme.type.caption
footerHint.TextXAlignment = Enum.TextXAlignment.Right
footerHint.Parent = panel

local function isMuted()
    return CoreGui:GetAttribute("RustbloxMuted") == true
end

local function refreshMute()
    muteButton.Text = ""
    local label = muteButton:FindFirstChild("Label")
    if label ~= nil then
        label.Text = isMuted() and "Sound: Off" or "Sound: On"
    end
end

local function closeMenu()
    CoreGui:SetAttribute("RustbloxMenu", false)
end

local function showMain()
    settings.Visible = false
    main.Visible = true
end

local function showSettings()
    main.Visible = false
    settings.Visible = true
end

resume.Activated:Connect(closeMenu)
leave.Activated:Connect(function()
    CoreGui:SetAttribute("RustbloxLeave", true)
    closeMenu()
end)
settingsButton.Activated:Connect(showSettings)
back.Activated:Connect(showMain)
muteButton.Activated:Connect(function()
    CoreGui:SetAttribute("RustbloxMuted", not isMuted())
    refreshMute()
end)

CoreGui:GetAttributeChangedSignal("RustbloxMuted"):Connect(refreshMute)

CoreGui:GetAttributeChangedSignal("RustbloxMenu"):Connect(function()
    local open = CoreGui:GetAttribute("RustbloxMenu") == true
    screen.Enabled = open
    if open then
        showMain()
        GuiService:SetMenuIsOpen(true, "EscapeMenu")
    else
        GuiService:SetMenuIsOpen(false, "EscapeMenu")
    end
end)

ContextActionService:BindActionAtPriority(
    "RustbloxCoreEscape",
    function(_, state)
        if state.Name == "Begin" then
            CoreGui:SetAttribute("RustbloxMenu", not (CoreGui:GetAttribute("RustbloxMenu") == true))
        end
        return Enum.ContextActionResult.Sink
    end,
    false,
    3000,
    Enum.KeyCode.Escape
)

refreshMute()
