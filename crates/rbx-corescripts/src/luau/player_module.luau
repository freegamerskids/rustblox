-- rustblox PlayerModule: an original Luau replacement for the default
-- camera, character-control and click-to-move controllers.
--
-- The module is a plain ModuleScript in Player.PlayerScripts. PlayerScriptsLoader
-- requires it at boot; a place may also require it and call the getters. The
-- controllers use only the public script API (UserInputService,
-- ContextActionService, RunService, Humanoid, Camera and WorldRoot:Raycast),
-- not host-side hooks. The observable contract is docs/spec/client-app.md.

local Players = game:GetService("Players")
local RunService = game:GetService("RunService")
local UserInputService = game:GetService("UserInputService")
local ContextActionService = game:GetService("ContextActionService")
local StarterPlayer = game:GetService("StarterPlayer")

local PlayerModule = {}

local MOUSE_SENSITIVITY = 0.005
local LOOK_RATE = 2.0
local ZOOM_STEP = 1.1
local ZOOM_REPEAT_HZ = 10.0
local DEFAULT_MIN_ZOOM = 0.5
local DEFAULT_MAX_ZOOM = 128.0
local INITIAL_DISTANCE = 12.5
local PITCH_LIMIT = math.rad(80)
local FIRST_PERSON_DISTANCE = 1.0
local CLICK_RAY_LENGTH = 4096.0
local COLLISION_MARGIN = 0.25
local ACTION_PRIORITY = 2000

local BUTTON_NAMES = {
    Jump = true,
    Forward = true,
    Back = true,
    Left = true,
    Right = true,
    Up = true,
    Down = true,
    LeftTrigger = true,
    RightTrigger = true,
}

-- Physical sources for each documented button. `Up` and `Down` are the
-- D-pad, not the arrow keys; the arrow keys move the character and rotate the
-- camera as they do in the native controller.
local BUTTON_KEYS = {
    Forward = { Enum.KeyCode.W },
    Back = { Enum.KeyCode.S },
    Left = { Enum.KeyCode.A },
    Right = { Enum.KeyCode.D },
    Jump = { Enum.KeyCode.Space, Enum.KeyCode.ButtonA },
    Up = { Enum.KeyCode.DPadUp },
    Down = { Enum.KeyCode.DPadDown },
    LeftTrigger = { Enum.KeyCode.ButtonL2 },
    RightTrigger = { Enum.KeyCode.ButtonR2 },
}

local CONTROLLER_NAMES = {
    keyboard = "Keyboard",
    gamepad = "Gamepad",
    touch = "Touch",
}

local function newVector(x, y, z)
    return Vector3.new(x or 0, y or 0, z or 0)
end

local function clamp(value, low, high)
    if value < low then
        return low
    elseif value > high then
        return high
    end
    return value
end

local function currentCamera()
    return workspace.CurrentCamera
end

local function localPlayer()
    return Players.LocalPlayer
end

local function localCharacter()
    local player = localPlayer()
    if player == nil then
        return nil
    end
    return player.Character
end

local function humanoidOf(character)
    if character == nil then
        return nil
    end
    return character:FindFirstChildOfClass("Humanoid")
end

local function rootOf(character, humanoid)
    if humanoid ~= nil then
        local root = humanoid.RootPart
        if root ~= nil then
            return root
        end
    end
    if character == nil then
        return nil
    end
    return character:FindFirstChild("HumanoidRootPart")
end

local function zoomBounds(player)
    local minimum = DEFAULT_MIN_ZOOM
    local maximum = DEFAULT_MAX_ZOOM
    if player ~= nil then
        local candidate = player.CameraMinZoomDistance
        if type(candidate) == "number" and candidate > 0 then
            minimum = candidate
        end
        candidate = player.CameraMaxZoomDistance
        if type(candidate) == "number" and candidate > 0 then
            maximum = candidate
        end
    end
    if maximum < minimum then
        maximum = minimum
    end
    return minimum, maximum
end

local function buttonKey(name)
    if type(name) == "string" and BUTTON_NAMES[name] then
        return name
    end
    return nil
end

local function controllerName(name)
    if type(name) ~= "string" then
        return nil
    end
    return CONTROLLER_NAMES[string.lower(name)]
end

local function buttonPressed(state)
    if state == Enum.UserInputState.Begin or state == Enum.UserInputState.Change then
        return true
    end
    if state == Enum.UserInputState.End or state == Enum.UserInputState.Cancel then
        return false
    end
    return not not state
end

-- ---------------------------------------------------------------------------
-- Controls
-- ---------------------------------------------------------------------------

local Controls = {}
local ControlsMeta = {}
ControlsMeta.__index = function(self, key)
    if key == "Enabled" then
        return self._enabled
    end
    if key == "MoveVector" then
        return self:GetMoveVector()
    end
    if key == "FocusedDirection" then
        return self:GetFocusedDirection()
    end
    return Controls[key]
end

local ACTION_BUTTONS = {
    RustbloxMoveForward = "Forward",
    RustbloxMoveBack = "Back",
    RustbloxMoveLeft = "Left",
    RustbloxMoveRight = "Right",
    RustbloxJump = "Jump",
    RustbloxUp = "Up",
    RustbloxDown = "Down",
    RustbloxLeftTrigger = "LeftTrigger",
    RustbloxRightTrigger = "RightTrigger",
}

function Controls.new(clickToMove)
    local self = setmetatable({}, ControlsMeta)
    self._enabled = true
    self._bound = false
    self._keyDown = {}
    self._virtual = {}
    self._moveVector = newVector()
    self._focused = newVector()
    self._selectedController = nil
    self._clickToMove = clickToMove
    self._actions = {}
    self:_bindActions()
    return self
end

function Controls:_bindActions()
    if self._bound then
        return
    end
    self._bound = true
    local function handler(actionName, inputState, inputObject)
        if not self._enabled then
            return Enum.ContextActionResult.Pass
        end
        local button = ACTION_BUTTONS[actionName]
        if button ~= nil then
            self._keyDown[button] = buttonPressed(inputState)
            if inputState == Enum.UserInputState.Begin and button == "Jump" then
                self._jumpQueued = true
            end
        end
        return Enum.ContextActionResult.Sink
    end
    local bindings = {
        { "RustbloxMoveForward", { Enum.KeyCode.W, Enum.KeyCode.Up } },
        { "RustbloxMoveBack", { Enum.KeyCode.S, Enum.KeyCode.Down } },
        { "RustbloxMoveLeft", { Enum.KeyCode.A } },
        { "RustbloxMoveRight", { Enum.KeyCode.D } },
        { "RustbloxJump", { Enum.KeyCode.Space, Enum.KeyCode.ButtonA } },
        { "RustbloxUp", { Enum.KeyCode.DPadUp } },
        { "RustbloxDown", { Enum.KeyCode.DPadDown } },
        { "RustbloxLeftTrigger", { Enum.KeyCode.ButtonL2 } },
        { "RustbloxRightTrigger", { Enum.KeyCode.ButtonR2 } },
    }
    for _, binding in ipairs(bindings) do
        local name = binding[1]
        local inputs = binding[2]
        if #inputs == 1 then
            ContextActionService:BindActionAtPriority(
                name,
                handler,
                false,
                ACTION_PRIORITY,
                inputs[1]
            )
        else
            ContextActionService:BindActionAtPriority(
                name,
                handler,
                false,
                ACTION_PRIORITY,
                inputs[1],
                inputs[2]
            )
        end
        table.insert(self._actions, name)
    end
end

function Controls:_unbindActions()
    if not self._bound then
        return
    end
    self._bound = false
    for _, name in ipairs(self._actions) do
        ContextActionService:UnbindAction(name)
    end
    self._actions = {}
    self._keyDown = {}
end

function Controls:_physical(name)
    if self._keyDown[name] == true then
        return true
    end
    local keys = BUTTON_KEYS[name]
    if keys == nil then
        return false
    end
    for _, code in ipairs(keys) do
        if UserInputService:IsKeyDown(code) then
            return true
        end
        for _, pad in ipairs(UserInputService:GetConnectedGamepads()) do
            if UserInputService:IsGamepadButtonDown(pad, code) then
                return true
            end
        end
    end
    return false
end

function Controls:_down(name)
    if self._virtual[name] == true then
        return true
    end
    return self:_physical(name)
end

function Controls:Enable(enabled)
    local value = true
    if type(enabled) == "boolean" then
        value = enabled
    end
    if value then
        self._enabled = true
        self:_bindActions()
    else
        self:Disable()
    end
end

function Controls:Disable()
    if not self._enabled then
        return
    end
    self._enabled = false
    self:_unbindActions()
    self._virtual = {}
    self._focused = newVector()
    self._moveVector = newVector()
    self._jumpQueued = false
    local humanoid = humanoidOf(localCharacter())
    if humanoid ~= nil then
        humanoid:Move(newVector(), false)
        humanoid.Jump = false
    end
end

function Controls:Select(name)
    local button = buttonKey(name)
    if button ~= nil then
        return self:SetButtonState(button, true)
    end
    local controller = controllerName(name)
    if controller ~= nil then
        self._selectedController = controller
        return true
    end
    return false
end

function Controls:Deselect(name)
    local button = buttonKey(name)
    if button ~= nil then
        return self:SetButtonState(button, false)
    end
    if name == nil or controllerName(name) == self._selectedController then
        self._selectedController = nil
        return true
    end
    return false
end

function Controls:GetButtonState(name)
    local button = buttonKey(name)
    if button == nil then
        return nil
    end
    return self:_down(button)
end

function Controls:SetButtonState(name, state)
    local button = buttonKey(name)
    if button == nil then
        return false
    end
    local pressed = buttonPressed(state)
    self._virtual[button] = pressed
    if pressed and button == "Jump" then
        self._jumpQueued = true
    end
    return true
end

function Controls:GetActiveController()
    return self._selectedController
end

function Controls:GetFocusedDirection()
    return self._focused
end

function Controls:GetMoveVector()
    return self._moveVector
end

function Controls:Move(direction, relativeToCamera)
    if not self._enabled then
        return
    end
    local humanoid = humanoidOf(localCharacter())
    if humanoid == nil or typeof(direction) ~= "Vector3" then
        return
    end
    humanoid:Move(direction, relativeToCamera == true)
end

function Controls:Jump()
    if not self._enabled then
        return
    end
    local humanoid = humanoidOf(localCharacter())
    if humanoid ~= nil then
        humanoid.Jump = true
    end
end

function Controls:_step()
    local player = localPlayer()
    local character = localCharacter()
    local humanoid = humanoidOf(character)
    if not self._enabled or humanoid == nil then
        self._focused = newVector()
        self._moveVector = newVector()
        return
    end

    -- Text entry owns the keyboard. The GUI layer marks the key events
    -- processed, but the held-key query below still sees the physical keys, so
    -- typing into chat must explicitly cancel movement and jumping.
    if UserInputService:GetFocusedTextBox() ~= nil then
        self._focused = newVector()
        self._moveVector = newVector()
        self._jumpQueued = false
        humanoid:Move(newVector(), false)
        humanoid.Jump = false
        return
    end

    local movementMode = player and player.DevComputerMovementMode or nil
    if movementMode == Enum.DevComputerMovementMode.Scriptable then
        self._focused = newVector()
        self._moveVector = newVector()
        self._jumpQueued = false
        return
    end
    local click = self._clickToMove
    if click ~= nil and click.ClickToMoveEnabled then
        self._focused = newVector()
        self._moveVector = newVector()
        return
    end
    if movementMode == Enum.DevComputerMovementMode.ClickToMove then
        self._focused = newVector()
        self._moveVector = newVector()
        return
    end

    local x = (self:_down("Right") and 1 or 0) - (self:_down("Left") and 1 or 0)
    local z = (self:_down("Forward") and 1 or 0) - (self:_down("Back") and 1 or 0)
    local focused = newVector(x, 0, z)
    if focused.Magnitude > 1 then
        focused = focused.Unit
    end
    self._focused = focused

    -- GetMoveVector is camera-local: X right, Z negative forward, matching
    -- the convention a caller converts with Camera.CFrame:VectorToWorldSpace.
    local localMove = newVector(x, 0, -z)
    if localMove.Magnitude > 1 then
        localMove = localMove.Unit
    end
    self._moveVector = localMove

    local camera = currentCamera()
    local look = newVector(0, 0, -1)
    local right = newVector(1, 0, 0)
    if camera ~= nil then
        local cameraLook = camera.CFrame.LookVector
        local flat = newVector(cameraLook.X, 0, cameraLook.Z)
        if flat.Magnitude > 1e-4 then
            look = flat.Unit
        end
        local cameraRight = camera.CFrame.RightVector
        local flatRight = newVector(cameraRight.X, 0, cameraRight.Z)
        if flatRight.Magnitude > 1e-4 then
            right = flatRight.Unit
        end
    end
    local world = right * x + look * z
    if world.Magnitude > 1 then
        world = world.Unit
    end
    humanoid:Move(world, false)

    local jump = self:_down("Jump") or self._jumpQueued == true
    humanoid.Jump = jump
    self._jumpQueued = false
end

-- ---------------------------------------------------------------------------
-- Cameras
-- ---------------------------------------------------------------------------

local Cameras = {}
local CamerasMeta = {}
CamerasMeta.__index = function(self, key)
    if key == "CameraType" then
        return self:GetCameraType()
    elseif key == "CameraSubject" then
        return self:GetCameraSubject()
    elseif key == "ActiveCamera" then
        return self:GetActiveCamera()
    end
    return Cameras[key]
end
CamerasMeta.__newindex = function(self, key, value)
    if key == "CameraType" then
        self:SetCameraType(value)
    elseif key == "CameraSubject" then
        self:SetCameraSubject(value)
    else
        rawset(self, key, value)
    end
end

function Cameras.new()
    local self = setmetatable({}, CamerasMeta)
    self._enabled = true
    self._yaw = 0
    self._pitch = 0
    self._distance = INITIAL_DISTANCE
    self._actualDistance = INITIAL_DISTANCE
    self._mouseLocked = false
    self._autoMouseLocked = false
    self._subjectExplicit = false
    self._lastSubject = nil
    self._lastCharacter = nil
    self._lastFirstPerson = false
    self._previousKeys = {}
    self._previousButtons = {}
    self._wheel = 0
    self._zoomRepeatAt = 0
    self._capture = nil
    self._lastMode = nil
    self:_connect()
    return self
end

function Cameras:_connect()
    UserInputService.InputBegan:Connect(function(input, gameProcessed)
        if not self._enabled or gameProcessed then
            return
        end
        local code = input.KeyCode
        if code == Enum.KeyCode.LeftShift or code == Enum.KeyCode.RightShift then
            if self:_mouseLockAllowed() then
                self._mouseLocked = not self._mouseLocked
                self._autoMouseLocked = false
                self:_applyMouseLock()
            end
        end
    end)
    UserInputService.InputChanged:Connect(function(input, gameProcessed)
        if not self._enabled or gameProcessed then
            return
        end
        if input.UserInputType == Enum.UserInputType.MouseWheel then
            self._wheel = self._wheel + input.Delta.Z
        end
    end)
    UserInputService.WindowFocusReleased:Connect(function()
        if self._mouseLocked then
            self._mouseLocked = false
            self:_applyMouseLock()
        end
    end)
end

function Cameras:_mouseLockAllowed()
    local player = localPlayer()
    if player == nil then
        return false
    end
    if UserInputService:GetFocusedTextBox() ~= nil then
        return false
    end
    if player.DevEnableMouseLock == true then
        return true
    end
    return StarterPlayer.EnableMouseLockOption ~= false
end

function Cameras:_applyMouseLock()
    if self._mouseLocked then
        UserInputService.MouseBehavior = Enum.MouseBehavior.LockCenter
        UserInputService.MouseIconEnabled = false
    else
        UserInputService.MouseBehavior = Enum.MouseBehavior.Default
        UserInputService.MouseIconEnabled = true
    end
end

function Cameras:Enable(enabled)
    if type(enabled) == "boolean" then
        self._enabled = enabled
    else
        self._enabled = true
    end
    if not self._enabled then
        self:_applyMouseLock()
    end
end

function Cameras:Disable()
    self._enabled = false
    self._mouseLocked = false
    self:_applyMouseLock()
end

function Cameras:GetActiveCamera()
    local camera = currentCamera()
    if camera == nil then
        return nil
    end
    return camera
end

function Cameras:GetCameraType()
    local camera = self:GetActiveCamera()
    if camera == nil then
        return Enum.CameraType.Custom
    end
    return camera.CameraType
end

function Cameras:SetCameraType(cameraType)
    local camera = self:GetActiveCamera()
    if camera == nil or typeof(cameraType) ~= "EnumItem" then
        return false
    end
    camera.CameraType = cameraType
    self._capture = nil
    self._lastMode = nil
    return true
end

function Cameras:GetCameraSubject()
    local camera = self:GetActiveCamera()
    if camera == nil then
        return nil
    end
    return camera.CameraSubject
end

function Cameras:SetCameraSubject(subject)
    local camera = self:GetActiveCamera()
    if camera == nil or subject == nil then
        return false
    end
    if typeof(subject) ~= "Instance" then
        return false
    end
    camera.CameraSubject = subject
    self._subjectExplicit = true
    self._capture = nil
    return true
end

function Cameras:GetZoom()
    return self._distance
end

function Cameras:SetZoom(distance)
    if type(distance) ~= "number" or distance ~= distance then
        return
    end
    local minimum, maximum = zoomBounds(localPlayer())
    self._distance = clamp(distance, minimum, maximum)
    self._actualDistance = self._distance
end

function Cameras:GetZoomDistance()
    return self._actualDistance
end

function Cameras:_subjectPivot(subject)
    if subject == nil then
        return nil
    end
    if subject:IsA("Humanoid") then
        local character = subject.Parent
        local root = rootOf(character, subject)
        if root == nil then
            return nil
        end
        local position = root.CFrame.Position
        local head = character and character:FindFirstChild("Head") or nil
        local headOffset
        if head ~= nil then
            headOffset = head.CFrame.Position - position
        else
            headOffset = newVector(0, 1.5, 0)
        end
        local cameraOffset = subject.CameraOffset
        if typeof(cameraOffset) ~= "Vector3" then
            cameraOffset = newVector()
        end
        return position + headOffset + root.CFrame:VectorToWorldSpace(cameraOffset)
    end
    if subject:IsA("BasePart") then
        return subject.CFrame.Position
    end
    if subject:IsA("Model") then
        return subject:GetPivot().Position
    end
    local ok, frame = pcall(function()
        return subject.CFrame
    end)
    if ok and typeof(frame) == "CFrame" then
        return frame.Position
    end
    return nil
end

function Cameras:_syncSubject(camera, player, character, humanoid)
    if self._lastSubject ~= nil and camera.CameraSubject ~= self._lastSubject then
        -- A script assigned CameraSubject directly; respect it from now on.
        self._subjectExplicit = true
        self._capture = nil
    end
    if humanoid ~= nil and not self._subjectExplicit then
        if self._lastCharacter ~= character then
            self._lastCharacter = character
            camera.CameraSubject = humanoid
            self._lastSubject = humanoid
            self._capture = nil
            self._yaw = 0
            self._pitch = 0
            local minimum, maximum = zoomBounds(player)
            self._distance = clamp(INITIAL_DISTANCE, minimum, maximum)
        elseif camera.CameraSubject == nil then
            camera.CameraSubject = humanoid
            self._lastSubject = humanoid
        end
    elseif camera.CameraSubject ~= nil then
        self._lastSubject = camera.CameraSubject
    end
end

function Cameras:_updateLook(dt)
    local yaw = 0
    local pitch = 0
    local firstPerson = self._distance < FIRST_PERSON_DISTANCE
    if UserInputService:GetFocusedTextBox() ~= nil then
        return firstPerson
    end
    local player = localPlayer()
    if player ~= nil and player.CameraMode == Enum.CameraMode.LockFirstPerson then
        firstPerson = true
    end
    local mouse = UserInputService:GetMouseDelta()
    if self._mouseLocked or firstPerson then
        yaw = yaw + mouse.X * MOUSE_SENSITIVITY
        pitch = pitch + mouse.Y * MOUSE_SENSITIVITY
    elseif UserInputService:IsMouseButtonPressed(Enum.UserInputType.MouseButton2) then
        yaw = yaw + mouse.X * MOUSE_SENSITIVITY
        pitch = pitch + mouse.Y * MOUSE_SENSITIVITY
    end
    if UserInputService:IsKeyDown(Enum.KeyCode.Right) then
        yaw = yaw + LOOK_RATE * dt
    end
    if UserInputService:IsKeyDown(Enum.KeyCode.Left) then
        yaw = yaw - LOOK_RATE * dt
    end
    for _, pad in ipairs(UserInputService:GetConnectedGamepads()) do
        for _, input in ipairs(UserInputService:GetGamepadState(pad)) do
            if input.KeyCode == Enum.KeyCode.Thumbstick2 then
                local active = input.UserInputState == Enum.UserInputState.Begin
                    or input.UserInputState == Enum.UserInputState.Change
                if active then
                    local position = input.Position
                    yaw = yaw + position.X * LOOK_RATE * dt
                    pitch = pitch + position.Y * LOOK_RATE * dt
                end
            end
        end
    end
    self._yaw = self._yaw + yaw
    self._pitch = clamp(self._pitch + pitch, -PITCH_LIMIT, PITCH_LIMIT)
    return firstPerson
end

function Cameras:_updateZoom(time)
    local minimum, maximum = zoomBounds(localPlayer())
    if UserInputService:GetFocusedTextBox() ~= nil then
        self._wheel = 0
        self._previousKeys[Enum.KeyCode.I] = UserInputService:IsKeyDown(Enum.KeyCode.I)
        self._previousKeys[Enum.KeyCode.O] = UserInputService:IsKeyDown(Enum.KeyCode.O)
        return
    end
    if self._wheel ~= 0 then
        self._distance = clamp(self._distance * ZOOM_STEP ^ self._wheel, minimum, maximum)
        self._wheel = 0
    end
    local zoomIn = UserInputService:IsKeyDown(Enum.KeyCode.I)
    local zoomOut = UserInputService:IsKeyDown(Enum.KeyCode.O)
    if zoomIn and not self._previousKeys[Enum.KeyCode.I] then
        self._distance = clamp(self._distance / ZOOM_STEP, minimum, maximum)
    end
    if zoomOut and not self._previousKeys[Enum.KeyCode.O] then
        self._distance = clamp(self._distance * ZOOM_STEP, minimum, maximum)
    end
    self._previousKeys[Enum.KeyCode.I] = zoomIn
    self._previousKeys[Enum.KeyCode.O] = zoomOut

    local up = false
    local down = false
    for _, pad in ipairs(UserInputService:GetConnectedGamepads()) do
        if UserInputService:IsGamepadButtonDown(pad, Enum.KeyCode.DPadUp) then
            up = true
        end
        if UserInputService:IsGamepadButtonDown(pad, Enum.KeyCode.DPadDown) then
            down = true
        end
    end
    local pressed = (up and not self._previousButtons.Up) or (down and not self._previousButtons.Down)
    if (up or down) and (pressed or time >= self._zoomRepeatAt) then
        local delta = up and (1 / ZOOM_STEP) or ZOOM_STEP
        self._distance = clamp(self._distance * delta, minimum, maximum)
        self._zoomRepeatAt = time + 1 / ZOOM_REPEAT_HZ
    elseif not up and not down then
        self._zoomRepeatAt = 0
    end
    self._previousButtons.Up = up
    self._previousButtons.Down = down
end

function Cameras:_collisionDistance(focus, direction, distance, character)
    if distance <= 0 then
        return distance
    end
    local params = RaycastParams.new()
    if character ~= nil then
        params.FilterDescendantsInstances = { character }
    end
    local result = workspace:Raycast(focus, direction * distance, params)
    if result == nil then
        return distance
    end
    local hit = (result.Position - focus).Magnitude
    return clamp(hit - COLLISION_MARGIN, 0.5, distance)
end

function Cameras:_setFirstPerson(character, firstPerson)
    if firstPerson == self._lastFirstPerson then
        return
    end
    self._lastFirstPerson = firstPerson
    if character == nil then
        return
    end
    for _, descendant in ipairs(character:GetDescendants()) do
        if descendant:IsA("BasePart") then
            descendant.LocalTransparencyModifier = firstPerson and 1 or 0
        end
    end
end

function Cameras:_applyCustom(camera, player, subjectPosition, character)
    local direction = newVector(
        math.sin(self._yaw) * math.cos(self._pitch),
        math.sin(self._pitch),
        math.cos(self._yaw) * math.cos(self._pitch)
    )
    local firstPerson = self._distance < FIRST_PERSON_DISTANCE
    if player ~= nil and player.CameraMode == Enum.CameraMode.LockFirstPerson then
        firstPerson = true
    end
    local distance = self._distance
    if not firstPerson then
        distance = self:_collisionDistance(subjectPosition, direction, distance, character)
    else
        distance = 0
    end
    self._actualDistance = distance
    local frame
    if firstPerson then
        frame = CFrame.lookAt(subjectPosition, subjectPosition - direction, newVector(0, 1, 0))
    else
        local position = subjectPosition + direction * distance
        frame = CFrame.lookAt(position, subjectPosition, newVector(0, 1, 0))
    end
    camera.CFrame = frame
    camera.Focus = CFrame.new(subjectPosition) * frame.Rotation
    self:_setFirstPerson(character, firstPerson)
end

function Cameras:_applyOther(camera, mode, subjectPosition)
    local current = camera.CFrame
    if self._capture == nil or self._lastMode ~= mode then
        self._capture = {
            camera = current,
            subject = subjectPosition,
        }
        self._lastMode = mode
        self._actualDistance = (current.Position - subjectPosition).Magnitude
        return
    end
    local captured = self._capture
    if mode == Enum.CameraType.Attach then
        local offset = CFrame.new(captured.subject):Inverse() * captured.camera
        camera.CFrame = CFrame.new(subjectPosition) * offset
    elseif mode == Enum.CameraType.Watch then
        camera.CFrame = CFrame.lookAt(captured.camera.Position, subjectPosition, newVector(0, 1, 0))
    elseif mode == Enum.CameraType.Track then
        local position = subjectPosition + (captured.camera.Position - captured.subject)
        camera.CFrame = CFrame.new(position) * captured.camera.Rotation
    elseif mode == Enum.CameraType.Follow then
        local position = subjectPosition + (captured.camera.Position - captured.subject)
        camera.CFrame = CFrame.lookAt(position, subjectPosition, newVector(0, 1, 0))
    elseif mode == Enum.CameraType.Orbital then
        local offset = captured.camera.Position - captured.subject
        local cos = math.cos(self._yaw)
        local sin = math.sin(self._yaw)
        local x = offset.X * cos + offset.Z * sin
        local z = -offset.X * sin + offset.Z * cos
        local position = subjectPosition + newVector(x, offset.Y, z)
        camera.CFrame = CFrame.lookAt(position, subjectPosition, newVector(0, 1, 0))
    end
    self._actualDistance = (camera.CFrame.Position - subjectPosition).Magnitude
end

function Cameras:_updateMouseLock(firstPerson, player)
    if not firstPerson then
        if self._autoMouseLocked then
            self._mouseLocked = false
            self._autoMouseLocked = false
            self:_applyMouseLock()
        end
        return
    end
    if self._mouseLocked then
        return
    end
    if player == nil or UserInputService:GetFocusedTextBox() ~= nil then
        return
    end
    if self:_mouseLockAllowed() then
        self._mouseLocked = true
        self._autoMouseLocked = true
        self:_applyMouseLock()
    end
end

function Cameras:_step(dt, time)
    if not self._enabled then
        return
    end
    local camera = self:GetActiveCamera()
    if camera == nil then
        return
    end
    local mode = camera.CameraType
    if mode == Enum.CameraType.Scriptable or mode == Enum.CameraType.Fixed then
        return
    end

    local player = localPlayer()
    local character = localCharacter()
    local humanoid = humanoidOf(character)
    self:_syncSubject(camera, player, character, humanoid)

    local firstPerson = self:_updateLook(dt or 0)
    self:_updateZoom(time or 0)
    self:_updateMouseLock(firstPerson, player)

    local subject = camera.CameraSubject
    local subjectPosition = self:_subjectPivot(subject)
    if subjectPosition == nil then
        self._actualDistance = self._distance
        return
    end

    if mode == Enum.CameraType.Custom then
        self:_applyCustom(camera, player, subjectPosition, character)
        self._lastMode = mode
    else
        self:_applyOther(camera, mode, subjectPosition)
    end
end

-- ---------------------------------------------------------------------------
-- Click to move
-- ---------------------------------------------------------------------------

local ClickToMove = {}
local ClickToMoveMeta = {}
ClickToMoveMeta.__index = function(self, key)
    if key == "ClickToMoveEnabled" or key == "Enabled" then
        return self._enabled
    end
    return ClickToMove[key]
end
ClickToMoveMeta.__newindex = function(self, key, value)
    if key == "ClickToMoveEnabled" or key == "Enabled" then
        self:SetClickToMoveEnabled(value)
    else
        rawset(self, key, value)
    end
end

function ClickToMove.new()
    local self = setmetatable({}, ClickToMoveMeta)
    self._enabled = false
    UserInputService.InputBegan:Connect(function(input, gameProcessed)
        self:_onInputBegan(input, gameProcessed)
    end)
    local player = localPlayer()
    if player ~= nil then
        player:GetPropertyChangedSignal("DevComputerMovementMode"):Connect(function()
            if player.DevComputerMovementMode == Enum.DevComputerMovementMode.ClickToMove then
                self._enabled = true
            else
                self._enabled = false
            end
        end)
    end
    return self
end

function ClickToMove:SetClickToMoveEnabled(enabled)
    self._enabled = enabled == true
end

function ClickToMove:GetClickToMoveEnabled()
    return self._enabled
end

function ClickToMove:IsClickToMoveEnabled()
    return self._enabled
end

function ClickToMove:Enable()
    self._enabled = true
end

function ClickToMove:Disable()
    self._enabled = false
end

function ClickToMove:_onInputBegan(input, gameProcessed)
    if not self._enabled or gameProcessed then
        return
    end
    if input.UserInputType ~= Enum.UserInputType.MouseButton1 then
        return
    end
    local character = localCharacter()
    local humanoid = humanoidOf(character)
    local camera = currentCamera()
    if humanoid == nil or camera == nil then
        return
    end
    local position = input.Position
    local ray = camera:ScreenPointToRay(position.X, position.Y)
    local params = RaycastParams.new()
    if character ~= nil then
        params.FilterDescendantsInstances = { character }
    end
    local result = workspace:Raycast(ray.Origin, ray.Direction * CLICK_RAY_LENGTH, params)
    if result ~= nil then
        humanoid:MoveTo(result.Position)
    end
end

-- ---------------------------------------------------------------------------
-- Module surface
-- ---------------------------------------------------------------------------

local clock = 0
local clickToMoveController = nil
local controls = nil
local cameras = nil

local function playerSettings()
    local player = localPlayer()
    if player ~= nil
        and player.DevComputerMovementMode == Enum.DevComputerMovementMode.ClickToMove
    then
        return true
    end
    return false
end

function PlayerModule:GetClickToMoveController()
    if clickToMoveController == nil then
        clickToMoveController = ClickToMove.new()
        clickToMoveController:SetClickToMoveEnabled(playerSettings())
    end
    return clickToMoveController
end

function PlayerModule:GetControls()
    if controls == nil then
        controls = Controls.new(self:GetClickToMoveController())
    end
    return controls
end

function PlayerModule:GetCameras()
    if cameras == nil then
        cameras = Cameras.new()
    end
    return cameras
end

PlayerModule.GetMoveVector = function(self)
    return self:GetControls():GetMoveVector()
end

PlayerModule.GetCamera = function(self)
    return self:GetCameras():GetActiveCamera()
end

-- The frame driver keeps both controllers on the RunService render step. The
-- loader calls the getters, so a place that never requires the module still
-- gets the default behaviour.
RunService.RenderStepped:Connect(function(dt)
    clock = clock + (dt or 0)
    local currentControls = controls
    if currentControls ~= nil then
        currentControls:_step()
    end
    local currentCameras = cameras
    if currentCameras ~= nil then
        currentCameras:_step(dt, clock)
    end
end)

return PlayerModule
