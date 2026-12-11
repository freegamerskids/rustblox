-- rustblox core UI: player list.
--
-- Toggled with Tab or the topbar Players button. Rows are rebuilt from the
-- Players service; the ping column is a documented placeholder because the
-- public participant API is not implemented by the host. This is an original
-- design; the tokens live in theme.luau and the contract in
-- docs/spec/ui-design.md.

local Players = game:GetService("Players")
local StarterGui = game:GetService("StarterGui")
local ContextActionService = game:GetService("ContextActionService")
local CoreGui = game:GetService("CoreGui")

local PING = "ping --"

local screen = Instance.new("ScreenGui")
screen.Name = "CorePlayerList"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 20
screen.ResetOnSpawn = false
screen.Enabled = false
screen.Parent = CoreGui

local panel = UI.Panel(screen, {
    name = "Panel",
    anchor = Vector2.new(1, 0),
    position = UDim2.new(1, -16, 0, 56),
    size = UDim2.fromOffset(292, 360),
    variant = "surface",
    radius = Theme.radius.lg,
    clip = true,
})

local title = Instance.new("TextLabel")
title.Name = "Title"
title.Position = UDim2.fromOffset(Theme.space.lg, 14)
title.Size = UDim2.new(1, -32, 0, 22)
title.BackgroundTransparency = 1
title.BorderSizePixel = 0
title.Text = "Players"
title.TextColor3 = Theme.color("text")
title.TextSize = Theme.type.subhead
title.TextXAlignment = Enum.TextXAlignment.Left
title.Parent = panel

local hint = Instance.new("TextLabel")
hint.Name = "Hint"
hint.AnchorPoint = Vector2.new(1, 0)
hint.Position = UDim2.new(1, -Theme.space.lg, 0, 17)
hint.Size = UDim2.fromOffset(48, 14)
hint.BackgroundTransparency = 1
hint.BorderSizePixel = 0
hint.Text = "Tab"
hint.TextColor3 = Theme.color("textSubtle")
hint.TextSize = Theme.type.caption
hint.TextXAlignment = Enum.TextXAlignment.Right
hint.Parent = panel

UI.Divider(panel, {
    name = "HeaderDivider",
    position = UDim2.fromOffset(Theme.space.lg, 44),
    size = UDim2.new(1, -Theme.space.lg * 2, 0, 1),
})

local list = Instance.new("Frame")
list.Name = "Rows"
list.Position = UDim2.fromOffset(10, 52)
list.Size = UDim2.new(1, -20, 1, -60)
list.BackgroundTransparency = 1
list.BorderSizePixel = 0
list.ClipsDescendants = true
list.Parent = panel

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Vertical
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, 2)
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
    local line = "@" .. player.Name
    local team = player.Team
    if team ~= nil then
        line = line .. " / " .. team.Name
    end
    line = line .. "  " .. PING
    local localPlayer = player == Players.LocalPlayer
    return UI.ListRow(list, {
        name = "Player",
        order = order,
        label = displayName(player),
        detail = line,
        accent = localPlayer,
        color = localPlayer and Theme.color("accent") or Theme.color("text"),
        detailWidth = 132,
        detailSize = Theme.type.micro,
    })
end

local function rebuild()
    for _, child in ipairs(list:GetChildren()) do
        if child:IsA("Frame") then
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
        local empty = UI.ListRow(list, {
            name = "Empty",
            label = "No other players",
            detail = "",
            color = Theme.color("textMuted"),
        })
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
