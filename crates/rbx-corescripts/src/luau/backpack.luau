-- rustblox core UI: backpack hotbar.
--
-- Ten slots are always laid out; the selected slot is highlighted with an
-- accent stroke. Tool names come from the local player's Backpack children.
-- Tool activation is not implemented by the host yet, so selecting a slot
-- only records the selection. This is an original design; the palette and
-- measurements are rustblox choices.

local Players = game:GetService("Players")
local StarterGui = game:GetService("StarterGui")
local UserInputService = game:GetService("UserInputService")
local CoreGui = game:GetService("CoreGui")

local SLOT_COUNT = 10
local SLOT_SIZE = 52
local SLOT_GAP = 6
local SLOT = Color3.fromRGB(34, 38, 49)
local SLOT_SELECTED = Color3.fromRGB(48, 78, 122)
local EDGE = Color3.fromRGB(74, 84, 106)
local ACCENT = Color3.fromRGB(86, 156, 255)
local TEXT = Color3.fromRGB(235, 238, 245)
local MUTED = Color3.fromRGB(150, 160, 180)

local screen = Instance.new("ScreenGui")
screen.Name = "CoreBackpack"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 40
screen.ResetOnSpawn = false
screen.Parent = CoreGui

local hotbar = Instance.new("Frame")
hotbar.Name = "Hotbar"
hotbar.AnchorPoint = Vector2.new(0.5, 1)
hotbar.Position = UDim2.new(0.5, 0, 1, -12)
hotbar.Size = UDim2.fromOffset(SLOT_COUNT * SLOT_SIZE + (SLOT_COUNT - 1) * SLOT_GAP, SLOT_SIZE)
hotbar.BackgroundTransparency = 1
hotbar.BorderSizePixel = 0
hotbar.Parent = screen

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Horizontal
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, SLOT_GAP)
layout.Parent = hotbar

local slots = {}
local toolLabels = {}
local strokes = {}
local selected = 1

local function paintSelection()
    for index, slot in ipairs(slots) do
        local chosen = index == selected
        slot.BackgroundColor3 = chosen and SLOT_SELECTED or SLOT
        local stroke = strokes[index]
        stroke.Color = chosen and ACCENT or EDGE
        stroke.Transparency = chosen and 0 or 0.6
        stroke.Thickness = chosen and 2 or 1
    end
end

local function select(index)
    if index < 1 or index > SLOT_COUNT then
        return
    end
    selected = index
    paintSelection()
end

for index = 1, SLOT_COUNT do
    local slot = Instance.new("TextButton")
    slot.Name = "Slot" .. tostring(index)
    slot.LayoutOrder = index
    slot.Size = UDim2.fromOffset(SLOT_SIZE, SLOT_SIZE)
    slot.BackgroundColor3 = SLOT
    slot.BackgroundTransparency = 0.05
    slot.BorderSizePixel = 0
    slot.AutoButtonColor = false
    slot.Text = tostring(index)
    slot.TextColor3 = MUTED
    slot.TextSize = 11
    slot.TextXAlignment = Enum.TextXAlignment.Left
    slot.TextYAlignment = Enum.TextYAlignment.Top
    slot.Parent = hotbar

    local corner = Instance.new("UICorner")
    corner.CornerRadius = UDim.new(0, 7)
    corner.Parent = slot

    local stroke = Instance.new("UIStroke")
    stroke.Color = EDGE
    stroke.Thickness = 1
    stroke.Transparency = 0.6
    stroke.Parent = slot

    local tool = Instance.new("TextLabel")
    tool.Name = "ToolName"
    tool.Position = UDim2.fromOffset(4, 20)
    tool.Size = UDim2.fromOffset(SLOT_SIZE - 8, SLOT_SIZE - 24)
    tool.BackgroundTransparency = 1
    tool.Text = ""
    tool.TextColor3 = TEXT
    tool.TextSize = 11
    tool.TextWrapped = true
    tool.TextTruncate = Enum.TextTruncate.AtEnd
    tool.TextXAlignment = Enum.TextXAlignment.Left
    tool.TextYAlignment = Enum.TextYAlignment.Top
    tool.Parent = slot

    slot.Activated:Connect(function()
        select(index)
    end)

    slots[index] = slot
    toolLabels[index] = tool
    strokes[index] = stroke
end

local function isVisible()
    local attribute = CoreGui:GetAttribute("RustbloxBackpack")
    return attribute == nil or attribute == true
end

local function syncVisibility()
    local enabled = StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.Backpack)
    screen.Enabled = enabled and isVisible()
end

local function refreshTools()
    for index = 1, SLOT_COUNT do
        toolLabels[index].Text = ""
    end
    local player = Players.LocalPlayer
    if player == nil then
        return
    end
    local backpack = player:FindFirstChild("Backpack")
    if backpack == nil then
        return
    end
    local index = 0
    for _, child in ipairs(backpack:GetChildren()) do
        if child:IsA("Tool") and index < SLOT_COUNT then
            index = index + 1
            toolLabels[index].Text = child.Name
        end
    end
end

local keySlots = {
    One = 1,
    Two = 2,
    Three = 3,
    Four = 4,
    Five = 5,
    Six = 6,
    Seven = 7,
    Eight = 8,
    Nine = 9,
    Zero = 10,
}

UserInputService.InputBegan:Connect(function(input, processed)
    if processed or input.UserInputType.Name ~= "Keyboard" then
        return
    end
    if UserInputService:GetFocusedTextBox() ~= nil then
        return
    end
    local index = keySlots[input.KeyCode.Name]
    if index ~= nil then
        select(index)
    end
end)

CoreGui:GetAttributeChangedSignal("RustbloxBackpack"):Connect(syncVisibility)
paintSelection()
syncVisibility()

while true do
    syncVisibility()
    if screen.Enabled then
        refreshTools()
    end
    task.wait(0.25)
end
