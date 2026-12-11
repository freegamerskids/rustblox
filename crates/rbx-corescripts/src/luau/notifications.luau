-- rustblox core UI: transient notifications.
--
-- StarterGui:SetCore("SendNotification", table) queues a notification in the
-- host registry. This module drains one per poll and shows a stacked toast
-- for its duration. This is an original design; the palette and measurements
-- are rustblox choices.

local StarterGui = game:GetService("StarterGui")
local CoreGui = game:GetService("CoreGui")

local PANEL = Color3.fromRGB(30, 34, 44)
local EDGE = Color3.fromRGB(86, 156, 255)
local TEXT = Color3.fromRGB(235, 238, 245)
local MUTED = Color3.fromRGB(170, 179, 198)
local DEFAULT_DURATION = 5

local screen = Instance.new("ScreenGui")
screen.Name = "CoreNotifications"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 60
screen.ResetOnSpawn = false
screen.Parent = CoreGui

local stack = Instance.new("Frame")
stack.Name = "Stack"
stack.AnchorPoint = Vector2.new(1, 0)
stack.Position = UDim2.new(1, -16, 0, 56)
stack.Size = UDim2.fromOffset(320, 440)
stack.BackgroundTransparency = 1
stack.BorderSizePixel = 0
stack.Parent = screen

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Vertical
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, 8)
layout.Parent = stack

local active = 0
local nextOrder = 0

local function publishCount()
    CoreGui:SetAttribute("RustbloxNotifications", active)
end

local function remove(toast)
    if toast.Parent == nil then
        return
    end
    toast:Destroy()
    active = active - 1
    publishCount()
end

local function addToast(note)
    nextOrder = nextOrder + 1
    local toast = Instance.new("Frame")
    toast.Name = "Toast"
    toast.LayoutOrder = nextOrder
    toast.Size = UDim2.fromOffset(320, 72)
    toast.BackgroundColor3 = PANEL
    toast.BackgroundTransparency = 0.05
    toast.BorderSizePixel = 0
    toast.Parent = stack

    local corner = Instance.new("UICorner")
    corner.CornerRadius = UDim.new(0, 8)
    corner.Parent = toast

    local stroke = Instance.new("UIStroke")
    stroke.Color = EDGE
    stroke.Thickness = 1
    stroke.Transparency = 0.25
    stroke.Parent = toast

    local title = Instance.new("TextLabel")
    title.Name = "Title"
    title.Position = UDim2.fromOffset(12, 8)
    title.Size = UDim2.new(1, -24, 0, 18)
    title.BackgroundTransparency = 1
    title.Text = note.Title ~= nil and note.Title ~= "" and note.Title or "Notification"
    title.TextColor3 = TEXT
    title.TextSize = 14
    title.TextXAlignment = Enum.TextXAlignment.Left
    title.Parent = toast

    local body = Instance.new("TextLabel")
    body.Name = "Body"
    body.Position = UDim2.fromOffset(12, 28)
    body.Size = UDim2.new(1, -24, 0, 36)
    body.BackgroundTransparency = 1
    body.Text = note.Text or ""
    body.TextColor3 = MUTED
    body.TextSize = 12
    body.TextWrapped = true
    body.TextXAlignment = Enum.TextXAlignment.Left
    body.TextYAlignment = Enum.TextYAlignment.Top
    body.Parent = toast

    local duration = note.Duration
    if type(duration) ~= "number" or duration <= 0 then
        duration = DEFAULT_DURATION
    end
    active = active + 1
    publishCount()
    task.delay(duration, function()
        remove(toast)
    end)
end

publishCount()
while true do
    local note = StarterGui:GetCore("Notification")
    if note ~= nil then
        addToast(note)
    end
    task.wait(0.1)
end
