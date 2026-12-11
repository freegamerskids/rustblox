-- rustblox core UI: transient notifications.
--
-- StarterGui:SetCore("SendNotification", table) queues a notification in the
-- host registry. This module drains one per poll and shows a stacked toast in
-- the top-right, below the topbar. This is an original design; the tokens live
-- in theme.luau and the contract in docs/spec/ui-design.md.

local StarterGui = game:GetService("StarterGui")
local CoreGui = game:GetService("CoreGui")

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
stack.Position = UDim2.new(1, -Theme.space.lg, 0, 56)
stack.Size = UDim2.fromOffset(300, 440)
stack.BackgroundTransparency = 1
stack.BorderSizePixel = 0
stack.Parent = screen

local layout = Instance.new("UIListLayout")
layout.FillDirection = Enum.FillDirection.Vertical
layout.SortOrder = Enum.SortOrder.LayoutOrder
layout.Padding = UDim.new(0, Theme.space.sm)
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
    local toast = UI.Toast(stack, {
        order = nextOrder,
        width = 300,
        height = 64,
        title = note.Title ~= nil and note.Title ~= "" and note.Title or "Notification",
        body = note.Text or "",
        tone = "accent",
    })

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
