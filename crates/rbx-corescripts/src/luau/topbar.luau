-- rustblox core UI: topbar.
--
-- Creates the always-present top strip and reports its height through
-- GuiService:SetTopbarInset. The toggle buttons only flip CoreGui attributes;
-- each panel module owns its own ScreenGui. This is an original design; the
-- palette and measurements are rustblox choices.

local StarterGui = game:GetService("StarterGui")
local GuiService = game:GetService("GuiService")
local CoreGui = game:GetService("CoreGui")

local TOPBAR_HEIGHT = 40
local PANEL = Color3.fromRGB(24, 27, 34)
local PANEL_LIGHT = Color3.fromRGB(33, 37, 48)
local EDGE = Color3.fromRGB(62, 70, 90)
local TEXT = Color3.fromRGB(235, 238, 245)
local ALERT = Color3.fromRGB(235, 92, 92)

local screen = Instance.new("ScreenGui")
screen.Name = "CoreTopbar"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 10
screen.ResetOnSpawn = false
screen.Parent = CoreGui

local bar = Instance.new("Frame")
bar.Name = "Topbar"
bar.Size = UDim2.new(1, 0, 0, TOPBAR_HEIGHT)
bar.BackgroundColor3 = PANEL
bar.BackgroundTransparency = 0.05
bar.BorderSizePixel = 0
bar.Parent = screen

local gradient = Instance.new("UIGradient")
gradient.Color = ColorSequence.new(Color3.fromRGB(34, 38, 49), Color3.fromRGB(17, 19, 25))
gradient.Rotation = 90
gradient.Parent = bar

local buttons = Instance.new("Frame")
buttons.Name = "Toggles"
buttons.Position = UDim2.fromOffset(8, 6)
buttons.Size = UDim2.new(0, 320, 0, 28)
buttons.BackgroundTransparency = 1
buttons.BorderSizePixel = 0
buttons.Parent = bar

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Horizontal
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, 6)
layout.VerticalAlignment = Enum.VerticalAlignment.Center
layout.Parent = buttons

local function makeToggle(name, text, order)
    local button = Instance.new("TextButton")
    button.Name = name
    button.Text = text
    button.LayoutOrder = order
    button.Size = UDim2.fromOffset(74, 28)
    button.BackgroundColor3 = PANEL_LIGHT
    button.BackgroundTransparency = 0.1
    button.BorderSizePixel = 0
    button.TextColor3 = TEXT
    button.TextSize = 14
    button.AutoButtonColor = false
    button.Parent = buttons

    local corner = Instance.new("UICorner")
    corner.CornerRadius = UDim.new(0, 6)
    corner.Parent = button

    local stroke = Instance.new("UIStroke")
    stroke.Color = EDGE
    stroke.Thickness = 1
    stroke.Transparency = 0.45
    stroke.Parent = button
    return button
end

local menuButton = makeToggle("MenuButton", "Menu", 1)
local chatButton = makeToggle("ChatButton", "Chat", 2)
local playersButton = makeToggle("PlayersButton", "Players", 3)
local bagButton = makeToggle("BagButton", "Bag", 4)

menuButton.Activated:Connect(function()
    CoreGui:SetAttribute("RustbloxMenu", not (CoreGui:GetAttribute("RustbloxMenu") == true))
end)
chatButton.Activated:Connect(function()
    CoreGui:SetAttribute("RustbloxChat", not (CoreGui:GetAttribute("RustbloxChat") == true))
end)
playersButton.Activated:Connect(function()
    CoreGui:SetAttribute(
        "RustbloxPlayerList",
        not (CoreGui:GetAttribute("RustbloxPlayerList") == true)
    )
end)
bagButton.Activated:Connect(function()
    local visible = CoreGui:GetAttribute("RustbloxBackpack")
    if visible == nil then
        visible = true
    end
    CoreGui:SetAttribute("RustbloxBackpack", not visible)
end)

local badge = Instance.new("Frame")
badge.Name = "NotificationBadge"
badge.Position = UDim2.new(1, -34, 0, 11)
badge.Size = UDim2.fromOffset(18, 18)
badge.BackgroundColor3 = ALERT
badge.BackgroundTransparency = 0
badge.Visible = false
badge.Parent = bar

local badgeCorner = Instance.new("UICorner")
badgeCorner.CornerRadius = UDim.new(1, 0)
badgeCorner.Parent = badge

local badgeLabel = Instance.new("TextLabel")
badgeLabel.Name = "Count"
badgeLabel.Size = UDim2.new(1, 0, 1, 0)
badgeLabel.BackgroundTransparency = 1
badgeLabel.Text = "0"
badgeLabel.TextColor3 = TEXT
badgeLabel.TextSize = 11
badgeLabel.TextXAlignment = Enum.TextXAlignment.Center
badgeLabel.TextYAlignment = Enum.TextYAlignment.Center
badgeLabel.Parent = badge

local title = Instance.new("TextLabel")
title.Name = "Title"
title.Position = UDim2.new(1, -130, 0, 0)
title.Size = UDim2.fromOffset(90, TOPBAR_HEIGHT)
title.BackgroundTransparency = 1
title.Text = "rustblox"
title.TextColor3 = Color3.fromRGB(150, 160, 180)
title.TextSize = 13
title.TextXAlignment = Enum.TextXAlignment.Right
title.Parent = bar

local function updateBadge()
    local count = CoreGui:GetAttribute("RustbloxNotifications")
    if type(count) ~= "number" then
        count = 0
    end
    badge.Visible = count > 0
    badgeLabel.Text = tostring(count)
end
CoreGui:GetAttributeChangedSignal("RustbloxNotifications"):Connect(updateBadge)
updateBadge()

local function reportInset()
    local width = bar.AbsoluteSize.X
    if width <= 0 then
        local camera = workspace.CurrentCamera
        width = camera and camera.ViewportSize.X or 1920
    end
    GuiService:SetTopbarInset(Rect.new(0, 0, width, TOPBAR_HEIGHT))
end
reportInset()
bar:GetPropertyChangedSignal("AbsoluteSize"):Connect(reportInset)

-- Toggles disappear when their CoreGuiType is disabled, and an open panel is
-- asked to close. The panels poll the same setting and hide themselves.
local function refreshToggles()
    local chatEnabled = StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.Chat)
    local listEnabled = StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.PlayerList)
    local bagEnabled = StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.Backpack)
    chatButton.Visible = chatEnabled
    playersButton.Visible = listEnabled
    bagButton.Visible = bagEnabled
    if not chatEnabled and CoreGui:GetAttribute("RustbloxChat") == true then
        CoreGui:SetAttribute("RustbloxChat", false)
    end
    if not listEnabled and CoreGui:GetAttribute("RustbloxPlayerList") == true then
        CoreGui:SetAttribute("RustbloxPlayerList", false)
    end
    if not bagEnabled and CoreGui:GetAttribute("RustbloxBackpack") == true then
        CoreGui:SetAttribute("RustbloxBackpack", false)
    end
end

while true do
    refreshToggles()
    task.wait(0.2)
end
