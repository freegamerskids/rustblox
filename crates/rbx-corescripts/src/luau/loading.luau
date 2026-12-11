-- rustblox core UI: loading overlay.
--
-- A flat full-screen canvas shown while the host sets
-- `CoreGui:SetAttribute("RustbloxLoading", true)`. The player host may raise it
-- during join; the embedded client leaves it hidden once the world is up. The
-- overlay is intentionally the same surface treatment as every other panel:
-- one accent, a geometric mark, no spinner textures. This is an original
-- design; the tokens live in theme.luau and the contract in
-- docs/spec/ui-design.md.

local CoreGui = game:GetService("CoreGui")

local screen = Instance.new("ScreenGui")
screen.Name = "CoreLoading"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 5
screen.ResetOnSpawn = false
screen.Enabled = false
screen.Parent = CoreGui

local canvas = Instance.new("Frame")
canvas.Name = "Canvas"
canvas.Size = UDim2.new(1, 0, 1, 0)
canvas.BackgroundColor3 = Theme.color("canvas")
canvas.BackgroundTransparency = 0
canvas.BorderSizePixel = 0
canvas.Parent = screen

local group = Instance.new("Frame")
group.Name = "Mark"
group.AnchorPoint = Vector2.new(0.5, 0.5)
group.Position = UDim2.new(0.5, 0, 0.5, 0)
group.Size = UDim2.fromOffset(220, 96)
group.BackgroundTransparency = 1
group.BorderSizePixel = 0
group.Parent = canvas

local mark = UI.Icon(group, {
    kind = "brand",
    size = 24,
    color = Theme.color("accent"),
    anchor = Vector2.new(0.5, 0),
    position = UDim2.new(0.5, 0, 0, 0),
})

local name = Instance.new("TextLabel")
name.Name = "Name"
name.Position = UDim2.fromOffset(0, 32)
name.Size = UDim2.new(1, 0, 0, 20)
name.BackgroundTransparency = 1
name.BorderSizePixel = 0
name.Text = "rustblox"
name.TextColor3 = Theme.color("text")
name.TextSize = Theme.type.subhead
name.TextXAlignment = Enum.TextXAlignment.Center
name.Parent = group

local status = Instance.new("TextLabel")
status.Name = "Status"
status.Position = UDim2.fromOffset(0, 54)
status.Size = UDim2.new(1, 0, 0, 14)
status.BackgroundTransparency = 1
status.BorderSizePixel = 0
status.Text = "Loading"
status.TextColor3 = Theme.color("textSubtle")
status.TextSize = Theme.type.caption
status.TextXAlignment = Enum.TextXAlignment.Center
status.Parent = group

local track = Instance.new("Frame")
track.Name = "Track"
track.AnchorPoint = Vector2.new(0.5, 0)
track.Position = UDim2.new(0.5, 0, 0, 78)
track.Size = UDim2.fromOffset(160, 2)
track.BackgroundColor3 = Theme.color("raised")
track.BorderSizePixel = 0
track.Parent = group

local fill = Instance.new("Frame")
fill.Name = "Progress"
fill.Size = UDim2.new(0.2, 0, 1, 0)
fill.BackgroundColor3 = Theme.color("accent")
fill.BorderSizePixel = 0
fill.Parent = track

local elapsed = 0

local function sync()
    screen.Enabled = CoreGui:GetAttribute("RustbloxLoading") == true
    local message = CoreGui:GetAttribute("RustbloxLoadingText")
    if type(message) == "string" and message ~= "" then
        status.Text = message
    else
        status.Text = "Loading"
    end
end

CoreGui:GetAttributeChangedSignal("RustbloxLoading"):Connect(sync)
CoreGui:GetAttributeChangedSignal("RustbloxLoadingText"):Connect(sync)

sync()
while true do
    sync()
    if screen.Enabled then
        elapsed = elapsed + 0.05
        local phase = (elapsed % 1.4) / 1.4
        fill.Size = UDim2.new(0.18 + 0.62 * phase, 0, 1, 0)
    end
    task.wait(0.05)
end
