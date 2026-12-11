-- rustblox core UI: topbar.
--
-- Creates the always-present top strip and reports its height through
-- GuiService:SetTopbarInset. The icon-only toggles only flip CoreGui
-- attributes; each panel module owns its own ScreenGui. Hover labels are drawn
-- by the shared component library, never loaded from an image. This is an
-- original design; the tokens live in theme.luau and the contract in
-- docs/spec/ui-design.md.

local StarterGui = game:GetService("StarterGui")
local GuiService = game:GetService("GuiService")
local CoreGui = game:GetService("CoreGui")

local TOPBAR_HEIGHT = Theme.topbar.height

local screen = Instance.new("ScreenGui")
screen.Name = "CoreTopbar"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 10
screen.ResetOnSpawn = false
screen.Parent = CoreGui

local bar = Instance.new("Frame")
bar.Name = "Topbar"
bar.Size = UDim2.new(1, 0, 0, TOPBAR_HEIGHT)
bar.BackgroundColor3 = Theme.color("surface")
bar.BackgroundTransparency = 0
bar.BorderSizePixel = 0
bar.ZIndex = 0
bar.Parent = screen

local edge = Instance.new("Frame")
edge.Name = "Border"
edge.AnchorPoint = Vector2.new(0, 1)
edge.Position = UDim2.new(0, 0, 1, 0)
edge.Size = UDim2.new(1, 0, 0, 1)
edge.BackgroundColor3 = Theme.color("border")
edge.BorderSizePixel = 0
edge.ZIndex = 1
edge.Parent = bar

local menuButton = UI.Button(bar, {
    name = "MenuButton",
    variant = "icon",
    icon = "menu",
    order = 1,
    position = UDim2.fromOffset(Theme.topbar.inset, 6),
    label = "Menu (Esc)",
})

local brand = UI.VersionBadge(bar, {
    position = UDim2.fromOffset(44, 9),
})

local divider = UI.Divider(bar, {
    name = "BrandDivider",
    position = UDim2.fromOffset(118, 10),
    size = UDim2.new(0, 1, 0, 20),
})

local buttons = Instance.new("Frame")
buttons.Name = "Toggles"
buttons.Position = UDim2.fromOffset(126, 6)
buttons.Size = UDim2.new(0, 92, 0, Theme.topbar.button)
buttons.BackgroundTransparency = 1
buttons.BorderSizePixel = 0
buttons.Parent = bar

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Horizontal
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, Theme.topbar.gap)
layout.VerticalAlignment = Enum.VerticalAlignment.Center
layout.Parent = buttons

local chatButton = UI.Button(buttons, {
    name = "ChatButton",
    variant = "icon",
    icon = "chat",
    order = 1,
    label = "Chat (/)",
})
local playersButton = UI.Button(buttons, {
    name = "PlayersButton",
    variant = "icon",
    icon = "players",
    order = 2,
    label = "Players (Tab)",
})
local bagButton = UI.Button(buttons, {
    name = "BagButton",
    variant = "icon",
    icon = "bag",
    order = 3,
    label = "Backpack",
})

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
badge.AnchorPoint = Vector2.new(1, 0)
badge.Position = UDim2.new(1, -12, 0, 11)
badge.Size = UDim2.fromOffset(18, 18)
badge.BackgroundColor3 = Theme.color("warning")
badge.BackgroundTransparency = 0
badge.BorderSizePixel = 0
badge.Visible = false
badge.ZIndex = 2
badge.Parent = bar

local badgeCorner = Instance.new("UICorner")
badgeCorner.CornerRadius = UDim.new(1, 0)
badgeCorner.Parent = badge

local badgeLabel = Instance.new("TextLabel")
badgeLabel.Name = "Count"
badgeLabel.Size = UDim2.new(1, 0, 1, 0)
badgeLabel.BackgroundTransparency = 1
badgeLabel.BorderSizePixel = 0
badgeLabel.Text = "0"
badgeLabel.TextColor3 = Theme.color("onAccent")
badgeLabel.TextSize = Theme.type.micro
badgeLabel.TextXAlignment = Enum.TextXAlignment.Center
badgeLabel.TextYAlignment = Enum.TextYAlignment.Center
badgeLabel.ZIndex = 3
badgeLabel.Parent = badge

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
    local height = bar.AbsoluteSize.Y
    if height <= 0 then
        height = TOPBAR_HEIGHT
    end
    GuiService:SetTopbarInset(Rect.new(0, 0, width, height))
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
