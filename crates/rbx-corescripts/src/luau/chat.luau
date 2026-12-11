-- rustblox core UI: chat.
--
-- The panel sits above the health bar and the hotbar. It owns a scrolling
-- message log and one input TextBox. Return or Slash opens the panel and
-- focuses the input; Return sends, Escape closes. The log keeps the newest
-- messages and follows them until the wheel or a drag scrolls it back.
-- Messages are local only: chat channels and moderation are outside this
-- host. This is an original design; the palette and measurements are
-- rustblox choices.

local Players = game:GetService("Players")
local StarterGui = game:GetService("StarterGui")
local UserInputService = game:GetService("UserInputService")
local ContextActionService = game:GetService("ContextActionService")
local CoreGui = game:GetService("CoreGui")

local TOPBAR_HEIGHT = 40
local HOTBAR_HEIGHT = 52
local HOTBAR_BOTTOM = 12
local HEALTH_HEIGHT = 32
local HEALTH_BOTTOM = HOTBAR_BOTTOM + HOTBAR_HEIGHT + 8
local CHAT_BOTTOM = HEALTH_BOTTOM + HEALTH_HEIGHT + 8
local CHAT_WIDTH = 420
local HEADER_HEIGHT = 26
local INPUT_HEIGHT = 28
local INPUT_BOTTOM = 10
local LOG_GAP = 8
local MIN_PANEL_HEIGHT = 120
local MAX_PANEL_HEIGHT = 300
local MAX_MESSAGES = 64
local AUTO_CLOSE_SECONDS = 4

local PANEL = Color3.fromRGB(22, 25, 32)
local EDGE = Color3.fromRGB(62, 70, 90)
local TEXT = Color3.fromRGB(235, 238, 245)
local MUTED = Color3.fromRGB(150, 160, 180)
local INPUT_BG = Color3.fromRGB(36, 41, 53)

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
panel.Position = UDim2.new(0, 16, 1, -CHAT_BOTTOM)
panel.Size = UDim2.fromOffset(CHAT_WIDTH, MIN_PANEL_HEIGHT)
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

local title = Instance.new("TextLabel")
title.Name = "Title"
title.Position = UDim2.fromOffset(12, 6)
title.Size = UDim2.fromOffset(120, 16)
title.BackgroundTransparency = 1
title.Text = "Chat"
title.TextColor3 = TEXT
title.TextSize = 12
title.TextXAlignment = Enum.TextXAlignment.Left
title.Parent = panel

local hint = Instance.new("TextLabel")
hint.Name = "Hint"
hint.AnchorPoint = Vector2.new(1, 0)
hint.Position = UDim2.new(1, -12, 0, 6)
hint.Size = UDim2.fromOffset(200, 16)
hint.BackgroundTransparency = 1
hint.Text = "Enter to send · Esc to close"
hint.TextColor3 = MUTED
hint.TextSize = 10
hint.TextXAlignment = Enum.TextXAlignment.Right
hint.Parent = panel

local log = Instance.new("ScrollingFrame")
log.Name = "Log"
log.Position = UDim2.fromOffset(10, HEADER_HEIGHT)
log.Size = UDim2.new(
    1,
    -20,
    1,
    -(HEADER_HEIGHT + LOG_GAP + INPUT_HEIGHT + INPUT_BOTTOM)
)
log.BackgroundTransparency = 1
log.BorderSizePixel = 0
log.ClipsDescendants = true
log.ScrollingDirection = Enum.ScrollingDirection.Y
log.ScrollingEnabled = true
log.CanvasSize = UDim2.fromOffset(0, 0)
log.AutomaticCanvasSize = Enum.AutomaticSize.Y
log.ScrollBarThickness = 4
log.ScrollBarImageColor3 = EDGE
log.Parent = panel

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Vertical
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, 4)
layout.Parent = log

local input = Instance.new("TextBox")
input.Name = "ChatInput"
input.Position = UDim2.new(0, 10, 1, -INPUT_BOTTOM - INPUT_HEIGHT)
input.Size = UDim2.new(1, -20, 0, INPUT_HEIGHT)
input.BackgroundColor3 = INPUT_BG
input.BackgroundTransparency = 0
input.BorderSizePixel = 0
input.Text = ""
input.PlaceholderText = "Say something…"
input.ClearTextOnFocus = false
input.MultiLine = false
input.TextColor3 = TEXT
input.PlaceholderColor3 = MUTED
input.TextSize = 14
input.TextXAlignment = Enum.TextXAlignment.Left
input.TextYAlignment = Enum.TextYAlignment.Center
input.Parent = panel

local inputCorner = Instance.new("UICorner")
inputCorner.CornerRadius = UDim.new(0, 6)
inputCorner.Parent = input

local inputStroke = Instance.new("UIStroke")
inputStroke.Color = EDGE
inputStroke.Thickness = 1
inputStroke.Transparency = 0.5
inputStroke.Parent = input

local orders = {}
local nextOrder = 0
local follow = true
local closeToken = 0
local panelHeight = MIN_PANEL_HEIGHT

local function isEnabled()
    return StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.Chat)
end

local function viewportHeight()
    local camera = workspace.CurrentCamera
    if camera ~= nil then
        local size = camera.ViewportSize
        if size.Y and size.Y > 0 then
            return size.Y
        end
    end
    return 1080
end

local function targetPanelHeight()
    local viewport = viewportHeight()
    local desired = math.floor(viewport * 0.35)
    if desired < MIN_PANEL_HEIGHT then
        desired = MIN_PANEL_HEIGHT
    elseif desired > MAX_PANEL_HEIGHT then
        desired = MAX_PANEL_HEIGHT
    end
    local available = math.floor(viewport - TOPBAR_HEIGHT - 8 - CHAT_BOTTOM)
    if available < 64 then
        available = 64
    end
    if desired > available then
        desired = available
    end
    return desired
end

local function resize()
    local height = targetPanelHeight()
    if height ~= panelHeight then
        panelHeight = height
        panel.Size = UDim2.fromOffset(CHAT_WIDTH, height)
    end
end

local function scrollToBottom()
    local canvas = log.AbsoluteCanvasSize.Y
    local window = log.AbsoluteWindowSize.Y
    if window <= 0 then
        window = log.AbsoluteSize.Y
    end
    if canvas <= 0 or window <= 0 then
        return
    end
    local maximum = canvas - window
    if maximum < 0 then
        maximum = 0
    end
    if log.CanvasPosition.Y >= maximum - 0.5 then
        follow = false
        return
    end
    log.CanvasPosition = Vector2.new(0, maximum)
end

local function followNewest()
    follow = true
    task.defer(scrollToBottom)
end

local function pushLine(text, color)
    local label = Instance.new("TextLabel")
    label.Name = "Message"
    nextOrder = nextOrder + 1
    label.LayoutOrder = nextOrder
    label.Size = UDim2.new(1, -6, 0, 18)
    label.AutomaticSize = Enum.AutomaticSize.Y
    label.BackgroundTransparency = 1
    label.Text = text
    label.TextColor3 = color
    label.TextSize = 13
    label.TextXAlignment = Enum.TextXAlignment.Left
    label.TextYAlignment = Enum.TextYAlignment.Top
    label.TextWrapped = true
    label.Parent = log
    table.insert(orders, label)
    while #orders > MAX_MESSAGES do
        local oldest = table.remove(orders, 1)
        oldest:Destroy()
    end
    followNewest()
end

local function speakerName()
    local player = Players.LocalPlayer
    if player ~= nil then
        local display = player.DisplayName
        if type(display) == "string" and display ~= "" then
            return display
        end
        local name = player.Name
        if type(name) == "string" and name ~= "" then
            return name
        end
    end
    return "You"
end

local function addMessage(sender, text)
    pushLine("[" .. sender .. "]: " .. text, TEXT)
end

local function addSystemMessage(text)
    pushLine("[System]: " .. text, MUTED)
end

local function cancelAutoClose()
    closeToken = closeToken + 1
end

local hiding = false
local function hide(releaseFocus)
    if hiding then
        return
    end
    hiding = true
    cancelAutoClose()
    screen.Enabled = false
    input.Text = ""
    if releaseFocus ~= false then
        input:ReleaseFocus()
    end
    follow = false
    hiding = false
end

local function show()
    if not isEnabled() then
        return
    end
    screen.Enabled = true
    resize()
    follow = true
    input:CaptureFocus()
    task.defer(scrollToBottom)
end

local function setOpen(open)
    if open then
        CoreGui:SetAttribute("RustbloxChat", true)
        show()
    else
        CoreGui:SetAttribute("RustbloxChat", false)
        hide()
    end
end

local function scheduleAutoClose()
    closeToken = closeToken + 1
    local token = closeToken
    task.delay(AUTO_CLOSE_SECONDS, function()
        if token ~= closeToken or CoreGui:GetAttribute("RustbloxChat") ~= true then
            return
        end
        if input.Text ~= "" then
            scheduleAutoClose()
            return
        end
        setOpen(false)
    end)
end

input.FocusLost:Connect(function(enterPressed)
    if hiding then
        return
    end
    if enterPressed then
        local text = input.Text
        input.Text = ""
        if text ~= "" then
            addMessage(speakerName(), text)
        end
        if screen.Enabled and isEnabled() then
            -- The release is still unwinding. Capture on the next task slice
            -- so the focus mutation is not swallowed by the open batch.
            task.defer(function()
                if hiding or not screen.Enabled or not isEnabled() then
                    return
                end
                if CoreGui:GetAttribute("RustbloxChat") == true then
                    input:CaptureFocus()
                end
            end)
            scheduleAutoClose()
        else
            setOpen(false)
        end
    else
        if CoreGui:GetAttribute("RustbloxChat") == true then
            CoreGui:SetAttribute("RustbloxChat", false)
        end
        hide(false)
    end
end)

CoreGui:GetAttributeChangedSignal("RustbloxChat"):Connect(function()
    if not isEnabled() then
        CoreGui:SetAttribute("RustbloxChat", false)
        hide()
        return
    end
    if CoreGui:GetAttribute("RustbloxChat") == true then
        show()
    else
        hide()
    end
end)

-- Core modules append a system line by writing a string to the attribute.
-- The attribute is cleared after it is consumed so the same text can be sent
-- again later.
local function consumeSystemMessage()
    local message = CoreGui:GetAttribute("RustbloxChatSystem")
    if type(message) ~= "string" or message == "" then
        return
    end
    CoreGui:SetAttribute("RustbloxChatSystem", "")
    addSystemMessage(message)
end
CoreGui:GetAttributeChangedSignal("RustbloxChatSystem"):Connect(consumeSystemMessage)
consumeSystemMessage()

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

resize()
while true do
    resize()
    if not isEnabled() and CoreGui:GetAttribute("RustbloxChat") == true then
        CoreGui:SetAttribute("RustbloxChat", false)
        hide()
    end
    if screen.Enabled and follow then
        scrollToBottom()
    end
    task.wait(0.1)
end
