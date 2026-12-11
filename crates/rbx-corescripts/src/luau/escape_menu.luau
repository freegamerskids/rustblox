-- rustblox core UI: escape menu.
--
-- Escape or the topbar Menu button opens a centered panel with Resume,
-- Settings and Leave. Settings is a minimal stub: it toggles the engine's
-- mute flag. Leave raises a CoreGui attribute the player host turns into a
-- session exit. This is an original design; the palette and measurements are
-- rustblox choices.

local GuiService = game:GetService("GuiService")
local ContextActionService = game:GetService("ContextActionService")
local CoreGui = game:GetService("CoreGui")

local SCRIM = Color3.fromRGB(6, 8, 12)
local PANEL = Color3.fromRGB(26, 29, 37)
local BUTTON = Color3.fromRGB(38, 43, 56)
local EDGE = Color3.fromRGB(68, 77, 99)
local TEXT = Color3.fromRGB(235, 238, 245)
local MUTED = Color3.fromRGB(160, 169, 188)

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
scrim.BackgroundColor3 = SCRIM
scrim.BackgroundTransparency = 0.35
scrim.BorderSizePixel = 0
scrim.Active = true
scrim.Parent = screen

local panel = Instance.new("Frame")
panel.Name = "Panel"
panel.AnchorPoint = Vector2.new(0.5, 0.5)
panel.Position = UDim2.new(0.5, 0, 0.5, 0)
panel.Size = UDim2.fromOffset(360, 340)
panel.BackgroundColor3 = PANEL
panel.BackgroundTransparency = 0.02
panel.BorderSizePixel = 0
panel.Parent = screen

local corner = Instance.new("UICorner")
corner.CornerRadius = UDim.new(0, 12)
corner.Parent = panel

local stroke = Instance.new("UIStroke")
stroke.Color = EDGE
stroke.Thickness = 1
stroke.Transparency = 0.25
stroke.Parent = panel

local title = Instance.new("TextLabel")
title.Name = "Title"
title.Position = UDim2.fromOffset(24, 18)
title.Size = UDim2.new(1, -48, 0, 28)
title.BackgroundTransparency = 1
title.Text = "Menu"
title.TextColor3 = TEXT
title.TextSize = 22
title.TextXAlignment = Enum.TextXAlignment.Left
title.Parent = panel

local subtitle = Instance.new("TextLabel")
subtitle.Name = "Subtitle"
subtitle.Position = UDim2.fromOffset(24, 46)
subtitle.Size = UDim2.new(1, -48, 0, 16)
subtitle.BackgroundTransparency = 1
subtitle.Text = "rustblox core UI"
subtitle.TextColor3 = MUTED
subtitle.TextSize = 11
subtitle.TextXAlignment = Enum.TextXAlignment.Left
subtitle.Parent = panel

local function makeButton(name, text, order, color)
    local button = Instance.new("TextButton")
    button.Name = name
    button.LayoutOrder = order
    button.Size = UDim2.new(1, 0, 0, 40)
    button.BackgroundColor3 = color
    button.BackgroundTransparency = 0.05
    button.BorderSizePixel = 0
    button.TextColor3 = TEXT
    button.TextSize = 15
    button.AutoButtonColor = false
    button.Text = text

    local buttonCorner = Instance.new("UICorner")
    buttonCorner.CornerRadius = UDim.new(0, 8)
    buttonCorner.Parent = button

    local buttonStroke = Instance.new("UIStroke")
    buttonStroke.Color = EDGE
    buttonStroke.Thickness = 1
    buttonStroke.Transparency = 0.4
    buttonStroke.Parent = button
    return button
end

local main = Instance.new("Frame")
main.Name = "Main"
main.Position = UDim2.fromOffset(24, 84)
main.Size = UDim2.new(1, -48, 0, 190)
main.BackgroundTransparency = 1
main.BorderSizePixel = 0
main.Parent = panel

local mainLayout = Instance.new("UIListLayout")
mainLayout.FillDirection = Enum.FillDirection.Vertical
mainLayout.SortOrder = Enum.SortOrder.LayoutOrder
mainLayout.Padding = UDim.new(0, 10)
mainLayout.Parent = main

local resume = makeButton("Resume", "Resume", 1, BUTTON)
local settingsButton = makeButton("Settings", "Settings", 2, BUTTON)
local leave = makeButton("Leave", "Leave", 3, Color3.fromRGB(74, 36, 40))

resume.Parent = main
settingsButton.Parent = main
leave.Parent = main

local settings = Instance.new("Frame")
settings.Name = "SettingsPage"
settings.Position = UDim2.fromOffset(24, 84)
settings.Size = UDim2.new(1, -48, 0, 230)
settings.BackgroundTransparency = 1
settings.BorderSizePixel = 0
settings.Visible = false
settings.Parent = panel

local settingsLayout = Instance.new("UIListLayout")
settingsLayout.FillDirection = Enum.FillDirection.Vertical
settingsLayout.SortOrder = Enum.SortOrder.LayoutOrder
settingsLayout.Padding = UDim.new(0, 10)
settingsLayout.Parent = settings

local settingsTitle = Instance.new("TextLabel")
settingsTitle.Name = "Heading"
settingsTitle.LayoutOrder = 0
settingsTitle.Size = UDim2.new(1, 0, 0, 24)
settingsTitle.BackgroundTransparency = 1
settingsTitle.Text = "Settings"
settingsTitle.TextColor3 = TEXT
settingsTitle.TextSize = 17
settingsTitle.TextXAlignment = Enum.TextXAlignment.Left
settingsTitle.Parent = settings

local muteButton = makeButton("MuteToggle", "Sound: On", 1, BUTTON)
local back = makeButton("Back", "Back", 2, BUTTON)
muteButton.Parent = settings
back.Parent = settings

local settingsHint = Instance.new("TextLabel")
settingsHint.Name = "Hint"
settingsHint.LayoutOrder = 3
settingsHint.Size = UDim2.new(1, 0, 0, 34)
settingsHint.BackgroundTransparency = 1
settingsHint.Text = "Volume, graphics and input settings are not implemented yet."
settingsHint.TextColor3 = MUTED
settingsHint.TextSize = 11
settingsHint.TextWrapped = true
settingsHint.TextXAlignment = Enum.TextXAlignment.Left
settingsHint.TextYAlignment = Enum.TextYAlignment.Top
settingsHint.Parent = settings

local function isMuted()
    return CoreGui:GetAttribute("RustbloxMuted") == true
end

local function refreshMute()
    muteButton.Text = isMuted() and "Sound: Off" or "Sound: On"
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
