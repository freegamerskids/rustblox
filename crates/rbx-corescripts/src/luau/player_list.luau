-- rustblox core UI: player list.
--
-- Toggled with Tab or the topbar button. Rows are rebuilt from the Players
-- service; the ping column is a documented placeholder because the public
-- participant API is not implemented by the host. This is an original design;
-- the palette and measurements are rustblox choices.

local Players = game:GetService("Players")
local StarterGui = game:GetService("StarterGui")
local ContextActionService = game:GetService("ContextActionService")
local CoreGui = game:GetService("CoreGui")

local PANEL = Color3.fromRGB(26, 29, 37)
local EDGE = Color3.fromRGB(62, 70, 90)
local TEXT = Color3.fromRGB(235, 238, 245)
local MUTED = Color3.fromRGB(155, 164, 184)
local ACCENT = Color3.fromRGB(86, 156, 255)
local PING = "ping --"

local screen = Instance.new("ScreenGui")
screen.Name = "CorePlayerList"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 20
screen.ResetOnSpawn = false
screen.Enabled = false
screen.Parent = CoreGui

local panel = Instance.new("Frame")
panel.Name = "Panel"
panel.AnchorPoint = Vector2.new(1, 0)
panel.Position = UDim2.new(1, -16, 0, 56)
panel.Size = UDim2.fromOffset(300, 380)
panel.BackgroundColor3 = PANEL
panel.BackgroundTransparency = 0.05
panel.BorderSizePixel = 0
panel.ClipsDescendants = true
panel.Parent = screen

local corner = Instance.new("UICorner")
corner.CornerRadius = UDim.new(0, 10)
corner.Parent = panel

local stroke = Instance.new("UIStroke")
stroke.Color = EDGE
stroke.Thickness = 1
stroke.Transparency = 0.35
stroke.Parent = panel

local title = Instance.new("TextLabel")
title.Name = "Title"
title.Position = UDim2.fromOffset(14, 10)
title.Size = UDim2.new(1, -28, 0, 24)
title.BackgroundTransparency = 1
title.Text = "Players"
title.TextColor3 = TEXT
title.TextSize = 18
title.TextXAlignment = Enum.TextXAlignment.Left
title.Parent = panel

local hint = Instance.new("TextLabel")
hint.Name = "Hint"
hint.AnchorPoint = Vector2.new(1, 0)
hint.Position = UDim2.new(1, -14, 0, 14)
hint.Size = UDim2.fromOffset(120, 16)
hint.BackgroundTransparency = 1
hint.Text = "Tab to close"
hint.TextColor3 = MUTED
hint.TextSize = 11
hint.TextXAlignment = Enum.TextXAlignment.Right
hint.Parent = panel

local list = Instance.new("Frame")
list.Name = "Rows"
list.Position = UDim2.fromOffset(10, 44)
list.Size = UDim2.new(1, -20, 1, -54)
list.BackgroundTransparency = 1
list.BorderSizePixel = 0
list.ClipsDescendants = true
list.Parent = panel

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Vertical
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, 4)
layout.Parent = list

local function isOpen()
    return CoreGui:GetAttribute("RustbloxPlayerList") == true
end

local function displayName(player)
    local display = player.DisplayName
    if display == nil or display == "" then
        display = player.Name
    end
    return display
end

local function rowFor(player, order)
    local row = Instance.new("TextLabel")
    row.Name = "Player"
    row.LayoutOrder = order
    row.Size = UDim2.new(1, 0, 0, 22)
    row.BackgroundTransparency = 1
    row.TextSize = 14
    row.TextColor3 = player == Players.LocalPlayer and ACCENT or TEXT
    row.TextXAlignment = Enum.TextXAlignment.Left
    row.TextTruncate = Enum.TextTruncate.AtEnd

    local team = player.Team
    local line = displayName(player) .. "  @" .. player.Name
    if team ~= nil then
        line = line .. "  [" .. team.Name .. "]"
    end
    line = line .. "  " .. PING
    row.Text = line
    return row
end

local function rebuild()
    for _, child in ipairs(list:GetChildren()) do
        if child:IsA("TextLabel") then
            child:Destroy()
        end
    end
    local order = 0
    local shown = 0
    for _, player in ipairs(Players:GetChildren()) do
        if player:IsA("Player") and shown < 24 then
            order = order + 1
            rowFor(player, order).Parent = list
            shown = shown + 1
        end
    end
    if shown == 0 then
        local empty = Instance.new("TextLabel")
        empty.Name = "Empty"
        empty.Size = UDim2.new(1, 0, 0, 22)
        empty.BackgroundTransparency = 1
        empty.Text = "No other players"
        empty.TextColor3 = MUTED
        empty.TextSize = 13
        empty.TextXAlignment = Enum.TextXAlignment.Left
        empty.Parent = list
    end
end

local function sync()
    local enabled = StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.PlayerList)
    if not enabled and isOpen() then
        CoreGui:SetAttribute("RustbloxPlayerList", false)
    end
    screen.Enabled = enabled and isOpen()
    if screen.Enabled then
        rebuild()
    end
end

CoreGui:GetAttributeChangedSignal("RustbloxPlayerList"):Connect(sync)

ContextActionService:BindActionAtPriority(
    "RustbloxCorePlayerList",
    function(_, state)
        if state.Name == "Begin" and StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.PlayerList) then
            CoreGui:SetAttribute("RustbloxPlayerList", not isOpen())
        end
        return Enum.ContextActionResult.Sink
    end,
    false,
    3000,
    Enum.KeyCode.Tab
)

sync()
while true do
    sync()
    task.wait(0.25)
end
