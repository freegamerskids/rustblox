-- rustblox core UI: chat.
--
-- The panel owns an input TextBox and an eight-line message log. Slash or
-- Return opens and focuses the box; Enter sends, Escape closes. Messages are
-- local only: chat channels and moderation are outside this host. This is an
-- original design; the palette and measurements are rustblox choices.

local StarterGui = game:GetService("StarterGui")
local UserInputService = game:GetService("UserInputService")
local ContextActionService = game:GetService("ContextActionService")
local CoreGui = game:GetService("CoreGui")

local PANEL = Color3.fromRGB(22, 25, 32)
local EDGE = Color3.fromRGB(62, 70, 90)
local TEXT = Color3.fromRGB(235, 238, 245)
local MUTED = Color3.fromRGB(150, 160, 180)
local INPUT_BG = Color3.fromRGB(36, 41, 53)
local MAX_MESSAGES = 8

local screen = Instance.new("ScreenGui")
screen.Name = "CoreChat"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 30
screen.ResetOnSpawn = false
screen.Enabled = false
screen.Parent = CoreGui

local panel = Instance.new("Frame")
panel.Name = "Panel"
panel.AnchorPoint = Vector2.new(0, 1)
panel.Position = UDim2.new(0, 16, 1, -86)
panel.Size = UDim2.fromOffset(420, 220)
panel.BackgroundColor3 = PANEL
panel.BackgroundTransparency = 0.08
panel.BorderSizePixel = 0
panel.ClipsDescendants = true
panel.Parent = screen

local corner = Instance.new("UICorner")
corner.CornerRadius = UDim.new(0, 10)
corner.Parent = panel

local stroke = Instance.new("UIStroke")
stroke.Color = EDGE
stroke.Thickness = 1
stroke.Transparency = 0.4
stroke.Parent = panel

local log = Instance.new("Frame")
log.Name = "Log"
log.Position = UDim2.fromOffset(10, 10)
log.Size = UDim2.new(1, -20, 0, 162)
log.BackgroundTransparency = 1
log.BorderSizePixel = 0
log.ClipsDescendants = true
log.Parent = panel

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Vertical
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, 4)
layout.Parent = log

local input = Instance.new("TextBox")
input.Name = "ChatInput"
input.Position = UDim2.new(0, 10, 1, -38)
input.Size = UDim2.new(1, -20, 0, 28)
input.BackgroundColor3 = INPUT_BG
input.BackgroundTransparency = 0
input.BorderSizePixel = 0
input.Text = ""
input.PlaceholderText = "Say something…"
input.ClearTextOnFocus = false
input.TextColor3 = TEXT
input.PlaceholderColor3 = MUTED
input.TextSize = 14
input.TextXAlignment = Enum.TextXAlignment.Left
input.TextYAlignment = Enum.TextYAlignment.Center
input.Parent = panel

local inputCorner = Instance.new("UICorner")
inputCorner.CornerRadius = UDim.new(0, 6)
inputCorner.Parent = input

local hint = Instance.new("TextLabel")
hint.Name = "Hint"
hint.AnchorPoint = Vector2.new(1, 0)
hint.Position = UDim2.new(1, -10, 0, 6)
hint.Size = UDim2.fromOffset(170, 14)
hint.BackgroundTransparency = 1
hint.Text = "Enter to send · Esc to close"
hint.TextColor3 = MUTED
hint.TextSize = 10
hint.TextXAlignment = Enum.TextXAlignment.Right
hint.Parent = panel

local function isEnabled()
    return StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.Chat)
end

local orders = {}
local nextOrder = 0

local function pushLine(text, color)
    local label = Instance.new("TextLabel")
    label.Name = "Message"
    nextOrder = nextOrder + 1
    label.LayoutOrder = nextOrder
    label.Size = UDim2.new(1, 0, 0, 18)
    label.BackgroundTransparency = 1
    label.Text = text
    label.TextColor3 = color
    label.TextSize = 14
    label.TextXAlignment = Enum.TextXAlignment.Left
    label.TextTruncate = Enum.TextTruncate.AtEnd
    label.Parent = log
    table.insert(orders, { label = label, order = nextOrder })
    while #orders > MAX_MESSAGES do
        local oldest = table.remove(orders, 1)
        oldest.label:Destroy()
    end
end

local function addMessage(sender, text)
    pushLine(sender .. ": " .. text, TEXT)
end

local function show()
    if not isEnabled() then
        return
    end
    screen.Enabled = true
    input:CaptureFocus()
end

local function hide()
    input:ReleaseFocus()
    screen.Enabled = false
end

local function setOpen(open)
    if open then
        CoreGui:SetAttribute("RustbloxChat", true)
    else
        CoreGui:SetAttribute("RustbloxChat", false)
        hide()
    end
end

input.FocusLost:Connect(function(enterPressed)
    if enterPressed then
        local text = input.Text
        input.Text = ""
        if text ~= "" then
            addMessage("You", text)
        end
        if screen.Enabled and isEnabled() then
            input:CaptureFocus()
        end
    else
        if CoreGui:GetAttribute("RustbloxChat") == true then
            CoreGui:SetAttribute("RustbloxChat", false)
        end
    end
end)

CoreGui:GetAttributeChangedSignal("RustbloxChat"):Connect(function()
    if not isEnabled() then
        CoreGui:SetAttribute("RustbloxChat", false)
        return
    end
    if CoreGui:GetAttribute("RustbloxChat") == true then
        show()
    else
        hide()
    end
end)

ContextActionService:BindActionAtPriority(
    "RustbloxCoreChat",
    function(_, state)
        if not isEnabled() or state.Name ~= "Begin" then
            return Enum.ContextActionResult.Pass
        end
        if UserInputService:GetFocusedTextBox() ~= nil then
            return Enum.ContextActionResult.Pass
        end
        setOpen(true)
        return Enum.ContextActionResult.Sink
    end,
    false,
    3000,
    Enum.KeyCode.Slash,
    Enum.KeyCode.Return
)

while true do
    if not isEnabled() and CoreGui:GetAttribute("RustbloxChat") == true then
        CoreGui:SetAttribute("RustbloxChat", false)
        hide()
    end
    task.wait(0.2)
end
