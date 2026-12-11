-- rustblox core UI: backpack hotbar.
--
-- Ten squared slots are always laid out; the selected slot gets an accent
-- edge and a lighter surface. Tool names come from the local player's Backpack
-- children. Tool activation is not implemented by the host yet, so selecting a
-- slot only records the selection. This is an original design; the tokens live
-- in theme.luau and the contract in docs/spec/ui-design.md.

local Players = game:GetService("Players")
local StarterGui = game:GetService("StarterGui")
local UserInputService = game:GetService("UserInputService")
local CoreGui = game:GetService("CoreGui")

local SLOT_COUNT = Theme.hotbar.count
local SLOT_SIZE = Theme.hotbar.slot
local SLOT_GAP = Theme.hotbar.gap

local screen = Instance.new("ScreenGui")
screen.Name = "CoreBackpack"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 40
screen.ResetOnSpawn = false
screen.Parent = CoreGui

local hotbar = Instance.new("Frame")
hotbar.Name = "Hotbar"
hotbar.AnchorPoint = Vector2.new(0.5, 1)
hotbar.Position = UDim2.new(0.5, 0, 1, -Theme.hotbar.margin)
hotbar.Size = UDim2.fromOffset(
    SLOT_COUNT * SLOT_SIZE + (SLOT_COUNT - 1) * SLOT_GAP,
    SLOT_SIZE
)
hotbar.BackgroundTransparency = 1
hotbar.BorderSizePixel = 0
hotbar.Parent = screen

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Horizontal
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, SLOT_GAP)
layout.Parent = hotbar

local slots = {}
local numbers = {}
local selections = {}
local toolLabels = {}
local selected = 1

local function paintSelection()
    for index, slot in ipairs(slots) do
        local chosen = index == selected
        slot.BackgroundColor3 = chosen and Theme.color("raised") or Theme.color("surface")
        selections[index].Visible = chosen
        numbers[index].TextColor3 = chosen and Theme.color("accent") or Theme.color("textMuted")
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
    local slot = UI.Button(hotbar, {
        name = "Slot" .. tostring(index),
        variant = "secondary",
        order = index,
        size = UDim2.fromOffset(SLOT_SIZE, SLOT_SIZE),
        radius = Theme.radius.sm,
    })

    local number = Instance.new("TextLabel")
    number.Name = "Number"
    number.Position = UDim2.fromOffset(6, 4)
    number.Size = UDim2.fromOffset(20, 12)
    number.BackgroundTransparency = 1
    number.BorderSizePixel = 0
    number.Text = tostring(index)
    number.TextColor3 = Theme.color("textSubtle")
    number.TextSize = Theme.type.micro
    number.TextXAlignment = Enum.TextXAlignment.Left
    number.ZIndex = 2
    number.Parent = slot

    local selection = Instance.new("Frame")
    selection.Name = "Selection"
    selection.Position = UDim2.fromOffset(0, 0)
    selection.Size = UDim2.new(0, 2, 1, 0)
    selection.BackgroundColor3 = Theme.color("accent")
    selection.BorderSizePixel = 0
    selection.Visible = false
    selection.ZIndex = 3
    selection.Parent = slot

    local tool = Instance.new("TextLabel")
    tool.Name = "ToolName"
    tool.Position = UDim2.fromOffset(6, 22)
    tool.Size = UDim2.new(1, -12, 1, -28)
    tool.BackgroundTransparency = 1
    tool.BorderSizePixel = 0
    tool.Text = ""
    tool.TextColor3 = Theme.color("textMuted")
    tool.TextSize = 9
    tool.TextWrapped = true
    tool.TextTruncate = Enum.TextTruncate.AtEnd
    tool.TextXAlignment = Enum.TextXAlignment.Left
    tool.TextYAlignment = Enum.TextYAlignment.Top
    tool.ZIndex = 2
    tool.Parent = slot

    slot.Activated:Connect(function()
        select(index)
    end)

    slots[index] = slot
    numbers[index] = number
    selections[index] = selection
    toolLabels[index] = tool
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
