-- rustblox core UI: health display.
--
-- A compact bar above the hotbar, fed by the local character's Humanoid. It
-- hides when the local player has no character or CoreGuiType.Health is
-- disabled. This is an original design; the palette and measurements are
-- rustblox choices.

local Players = game:GetService("Players")
local StarterGui = game:GetService("StarterGui")
local CoreGui = game:GetService("CoreGui")

local TRACK = Color3.fromRGB(22, 25, 32)
local HEALTHY = Color3.fromRGB(92, 214, 132)
local LOW = Color3.fromRGB(235, 162, 72)
local TEXT = Color3.fromRGB(235, 238, 245)

local screen = Instance.new("ScreenGui")
screen.Name = "CoreHealth"
screen.IgnoreGuiInset = true
screen.DisplayOrder = 70
screen.ResetOnSpawn = false
screen.Parent = CoreGui

local root = Instance.new("Frame")
root.Name = "Health"
root.AnchorPoint = Vector2.new(0, 1)
root.Position = UDim2.new(0, 14, 1, -80)
root.Size = UDim2.fromOffset(180, 32)
root.BackgroundTransparency = 1
root.BorderSizePixel = 0
root.Parent = screen

local label = Instance.new("TextLabel")
label.Name = "Label"
label.Size = UDim2.fromOffset(180, 16)
label.BackgroundTransparency = 1
label.Text = "Health"
label.TextColor3 = TEXT
label.TextSize = 13
label.TextXAlignment = Enum.TextXAlignment.Left
label.Parent = root

local track = Instance.new("Frame")
track.Name = "Track"
track.Position = UDim2.fromOffset(0, 20)
track.Size = UDim2.fromOffset(180, 8)
track.BackgroundColor3 = TRACK
track.BackgroundTransparency = 0
track.BorderSizePixel = 0
track.Parent = root

local trackCorner = Instance.new("UICorner")
trackCorner.CornerRadius = UDim.new(1, 0)
trackCorner.Parent = track

local fill = Instance.new("Frame")
fill.Name = "Fill"
fill.Size = UDim2.new(1, 0, 1, 0)
fill.BackgroundColor3 = HEALTHY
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
    fill.BackgroundColor3 = ratio < 0.3 and LOW or HEALTHY
    label.Text = string.format("Health %d / %d", math.floor(health + 0.5), math.floor(maxHealth + 0.5))
end

while true do
    sync()
    task.wait(0.1)
end
