-- rustblox core UI: health display.
--
-- A slim bar above the hotbar with a numeric label, fed by the local
-- character's Humanoid. It hides when the local player has no character or
-- CoreGuiType.Health is disabled. This is an original design; the tokens live
-- in theme.luau and the contract in docs/spec/ui-design.md.

local Players = game:GetService("Players")
local StarterGui = game:GetService("StarterGui")
local CoreGui = game:GetService("CoreGui")

local screen = Instance.new("ScreenGui")
screen.Name = "CoreHealth"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 70
screen.ResetOnSpawn = false
screen.Parent = CoreGui

local root = Instance.new("Frame")
root.Name = "Health"
root.AnchorPoint = Vector2.new(0, 1)
root.Position = UDim2.new(0, Theme.space.lg, 1, -88)
root.Size = UDim2.fromOffset(196, 22)
root.BackgroundTransparency = 1
root.BorderSizePixel = 0
root.Parent = screen

local label = Instance.new("TextLabel")
label.Name = "Label"
label.Size = UDim2.new(1, 0, 0, 14)
label.BackgroundTransparency = 1
label.BorderSizePixel = 0
label.Text = "Health"
label.TextColor3 = Theme.color("textMuted")
label.TextSize = Theme.type.caption
label.TextXAlignment = Enum.TextXAlignment.Left
label.Parent = root

local track = Instance.new("Frame")
track.Name = "Track"
track.AnchorPoint = Vector2.new(0, 1)
track.Position = UDim2.new(0, 0, 1, 0)
track.Size = UDim2.new(1, 0, 0, 4)
track.BackgroundColor3 = Theme.color("raised")
track.BackgroundTransparency = 0
track.BorderSizePixel = 0
track.Parent = root

local trackCorner = Instance.new("UICorner")
trackCorner.CornerRadius = UDim.new(1, 0)
trackCorner.Parent = track

local fill = Instance.new("Frame")
fill.Name = "Fill"
fill.Size = UDim2.new(1, 0, 1, 0)
fill.BackgroundColor3 = Theme.color("success")
fill.BackgroundTransparency = 0
fill.BorderSizePixel = 0
fill.Parent = track

local fillCorner = Instance.new("UICorner")
fillCorner.CornerRadius = UDim.new(1, 0)
fillCorner.Parent = fill

local function localHumanoid()
    local player = Players.LocalPlayer
    if player == nil then
        return nil
    end
    local character = player.Character
    if character == nil then
        return nil
    end
    return character:FindFirstChildOfClass("Humanoid")
end

local function tone(ratio)
    if ratio < 0.2 then
        return Theme.color("danger")
    elseif ratio < 0.5 then
        return Theme.color("warning")
    end
    return Theme.color("success")
end

local function sync()
    local enabled = StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType.Health)
    local humanoid = enabled and localHumanoid() or nil
    screen.Enabled = humanoid ~= nil
    if humanoid == nil then
        return
    end
    local health = humanoid.Health
    local maxHealth = humanoid.MaxHealth
    if type(health) ~= "number" or type(maxHealth) ~= "number" or maxHealth <= 0 then
        screen.Enabled = false
        return
    end
    local ratio = health / maxHealth
    if ratio < 0 then
        ratio = 0
    elseif ratio > 1 then
        ratio = 1
    end
    fill.Size = UDim2.new(ratio, 0, 1, 0)
    fill.BackgroundColor3 = tone(ratio)
    label.Text = string.format(
        "Health %d / %d",
        math.floor(health + 0.5),
        math.floor(maxHealth + 0.5)
    )
end

while true do
    sync()
    task.wait(0.1)
end
