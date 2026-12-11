-- rustblox core UI components.
--
-- Follows `theme.luau` in the same embedded IIFE and defines `UI`; it never
-- returns. Every visual is a plain GuiObject tree: no image assets, no
-- Roblox icon set. The published contract is docs/spec/ui-design.md.

local UI = {
    Theme = Theme,
}

local function color(role)
    return Theme.palette[role] or Theme.palette.text
end

local function corner(instance, radius)
    if radius == nil then
        return nil
    end
    local item = Instance.new("UICorner")
    item.Name = "Corner"
    item.CornerRadius = UDim.new(0, radius)
    item.Parent = instance
    return item
end

local function band(instance, spec)
    local stroke = Instance.new("UIStroke")
    stroke.Name = spec.name or "Border"
    stroke.Color = spec.color or color("border")
    stroke.Thickness = spec.thickness or Theme.stroke
    stroke.Transparency = spec.transparency or 0
    stroke.Parent = instance
    return stroke
end

local function text(parent, spec)
    local item = Instance.new("TextLabel")
    item.Name = spec.name or "Label"
    item.BackgroundTransparency = 1
    item.BorderSizePixel = 0
    item.Position = spec.position or UDim2.fromOffset(0, 0)
    item.Size = spec.size or UDim2.fromScale(1, 1)
    item.Text = spec.text or ""
    item.TextColor3 = spec.color or color("text")
    item.TextSize = spec.textSize or Theme.type.body
    item.TextXAlignment = spec.xalign or Enum.TextXAlignment.Left
    item.TextYAlignment = spec.yalign or Enum.TextYAlignment.Center
    item.TextWrapped = spec.wrap == true
    item.TextTruncate = spec.truncate or Enum.TextTruncate.None
    item.TextScaled = false
    item.LayoutOrder = spec.order or 0
    item.ZIndex = spec.zindex or 1
    item.Parent = parent
    return item
end

local function layer_of(instance)
    local current = instance
    while current ~= nil do
        if current:IsA("ScreenGui") then
            return current
        end
        current = current.Parent
    end
    return nil
end

-- A 2 px inner ring that starts invisible. Components show it on hover; a
-- caller may also drive it as a keyboard-focus indicator.
function UI.FocusRing(target, spec)
    spec = spec or {}
    local ring = band(target, {
        name = "FocusRing",
        color = spec.color or color("accent"),
        thickness = spec.thickness or 2,
        transparency = 1,
    })
    local api = {}
    function api.show(visible)
        ring.Transparency = visible and 0 or 1
    end
    function api.visible()
        return ring.Transparency < 0.5
    end
    return api
end

local function hover_tooltip(button, copy)
    local screen = layer_of(button)
    if screen == nil then
        return
    end
    local width = math.max(#copy * 6 + 16, 36)
    local tip = Instance.new("Frame")
    tip.Name = "Tooltip"
    tip.Size = UDim2.fromOffset(width, 22)
    tip.BackgroundColor3 = color("raised")
    tip.BackgroundTransparency = 0
    tip.BorderSizePixel = 0
    tip.Visible = false
    tip.ZIndex = 30
    tip.Parent = screen
    corner(tip, Theme.radius.sm)
    band(tip, { color = color("borderStrong"), thickness = 1, transparency = 0 })

    local item = text(tip, {
        name = "TooltipLabel",
        text = copy,
        size = UDim2.new(1, 0, 1, 0),
        color = color("textMuted"),
        textSize = Theme.type.caption,
        xalign = Enum.TextXAlignment.Center,
    })
    item.ZIndex = 31

    button.MouseEnter:Connect(function()
        local origin = button.AbsolutePosition
        local extent = button.AbsoluteSize
        local x = origin.X + extent.X * 0.5 - width * 0.5
        local viewport = screen.AbsoluteSize.X
        if viewport > width then
            x = math.clamp(x, 4, viewport - width - 4)
        end
        tip.Position = UDim2.fromOffset(math.floor(x), math.floor(origin.Y + extent.Y + 6))
        tip.Visible = true
    end)
    button.MouseLeave:Connect(function()
        tip.Visible = false
    end)
end

-- A flat surface with one-pixel border and a fixed corner radius.
function UI.Panel(parent, spec)
    spec = spec or {}
    local variant = spec.variant or "surface"
    local frame = Instance.new("Frame")
    frame.Name = spec.name or "Panel"
    frame.Position = spec.position or UDim2.fromOffset(0, 0)
    frame.Size = spec.size or UDim2.fromOffset(300, 200)
    frame.AnchorPoint = spec.anchor or Vector2.new(0, 0)
    frame.LayoutOrder = spec.order or 0
    frame.ZIndex = spec.zindex or 1
    frame.ClipsDescendants = spec.clip == true
    frame.BorderSizePixel = 0
    frame.BackgroundTransparency = 0
    if variant == "canvas" then
        frame.BackgroundColor3 = color("canvas")
    elseif variant == "raised" then
        frame.BackgroundColor3 = color("raised")
    elseif variant == "danger" then
        frame.BackgroundColor3 = color("dangerSurface")
    else
        frame.BackgroundColor3 = color("surface")
    end
    frame.Parent = parent
    corner(frame, spec.radius or Theme.radius.lg)
    band(frame, {
        color = spec.border or color("border"),
        thickness = 1,
        transparency = 0,
    })
    return frame
end

-- A button in one of the documented variants. `text` labels are child
-- TextLabels so rows can pad text independently of the click target.
function UI.Button(parent, spec)
    spec = spec or {}
    local variant = spec.variant or "secondary"
    local button = Instance.new("TextButton")
    button.Name = spec.name or "Button"
    button.AutoButtonColor = false
    button.Text = ""
    button.TextColor3 = color("text")
    button.BorderSizePixel = 0
    button.LayoutOrder = spec.order or 0
    button.ZIndex = spec.zindex or 1
    button.Position = spec.position or UDim2.fromOffset(0, 0)
    button.AnchorPoint = spec.anchor or Vector2.new(0, 0)
    if spec.size ~= nil then
        button.Size = spec.size
    elseif variant == "icon" then
        button.Size = UDim2.fromOffset(Theme.topbar.button, Theme.topbar.button)
    elseif variant == "row" or variant == "dangerRow" then
        button.Size = UDim2.new(1, 0, 0, 40)
    else
        button.Size = UDim2.fromOffset(120, 32)
    end

    local rest = color("raised")
    local hover = color("hover")
    local pressed = color("pressed")
    local border = color("border")
    local borderHover = color("borderStrong")
    local labelColor = color("text")
    local transparency = 0

    if variant == "primary" then
        rest = color("accent")
        hover = color("accentHover")
        pressed = color("accentPressed")
        border = color("accent")
        borderHover = color("accentHover")
        labelColor = color("onAccent")
    elseif variant == "ghost" then
        transparency = 1
        border = color("border")
        borderHover = color("border")
    elseif variant == "dangerRow" then
        rest = color("dangerSurface")
        hover = color("surface")
        pressed = color("pressed")
        border = color("danger")
        borderHover = color("dangerHover")
        labelColor = color("danger")
    elseif variant == "icon" then
        rest = color("raised")
        hover = color("hover")
        pressed = color("pressed")
    end

    button.BackgroundColor3 = rest
    button.BackgroundTransparency = transparency
    button.Parent = parent
    local radius = spec.radius
    if radius == nil then
        radius = variant == "icon" and Theme.radius.sm or Theme.radius.md
    end
    corner(button, radius)
    local outline = band(button, {
        color = border,
        thickness = 1,
        transparency = variant == "ghost" and 1 or 0,
    })
    local ring = UI.FocusRing(button, { thickness = 2 })

    if spec.text ~= nil and spec.text ~= "" then
        local inset = spec.inset
        if inset == nil then
            inset = (variant == "row" or variant == "dangerRow") and Theme.space.lg or 0
        end
        text(button, {
            name = "Label",
            text = spec.text,
            position = UDim2.fromOffset(inset, 0),
            size = UDim2.new(1, -inset * 2, 1, 0),
            color = labelColor,
            textSize = spec.textSize or Theme.type.label,
            xalign = (variant == "row" or variant == "dangerRow")
                    and Enum.TextXAlignment.Left
                or Enum.TextXAlignment.Center,
        })
    end
    if spec.detail ~= nil and spec.detail ~= "" then
        text(button, {
            name = "Detail",
            text = spec.detail,
            position = UDim2.new(0, 0, 0, 0),
            size = UDim2.new(1, -Theme.space.lg, 1, 0),
            color = color("textSubtle"),
            textSize = Theme.type.caption,
            xalign = Enum.TextXAlignment.Right,
        })
    end
    if spec.icon ~= nil then
        local iconSize = spec.iconSize or Theme.icon.size
        UI.Icon(button, {
            kind = spec.icon,
            size = iconSize,
            color = spec.iconColor or (variant == "primary" and color("onAccent") or color("textMuted")),
            anchor = Vector2.new(0.5, 0.5),
            position = UDim2.fromScale(0.5, 0.5),
        })
    end
    if spec.label ~= nil and spec.label ~= "" then
        hover_tooltip(button, spec.label)
    end

    local function paint(background, outlineColor, outlineTransparency, ringVisible)
        button.BackgroundColor3 = background
        button.BackgroundTransparency = spec.disableFill and 1 or transparency
        outline.Color = outlineColor
        outline.Transparency = outlineTransparency
        ring.show(ringVisible)
    end

    button.MouseEnter:Connect(function()
        paint(hover, borderHover, variant == "ghost" and 0 or 0, true)
    end)
    button.MouseLeave:Connect(function()
        paint(rest, border, variant == "ghost" and 1 or 0, false)
    end)
    button.InputBegan:Connect(function()
        paint(pressed, borderHover, 0, true)
    end)
    button.InputEnded:Connect(function()
        paint(hover, borderHover, variant == "ghost" and 0 or 0, true)
    end)
    return button
end

-- A compact row for the player list and other read-only lists.
function UI.ListRow(parent, spec)
    spec = spec or {}
    local row = Instance.new("Frame")
    row.Name = spec.name or "Row"
    row.Size = spec.size or UDim2.new(1, 0, 0, 32)
    row.Position = spec.position or UDim2.fromOffset(0, 0)
    row.BackgroundTransparency = 1
    row.BorderSizePixel = 0
    row.LayoutOrder = spec.order or 0
    row.ZIndex = spec.zindex or 1
    row.Parent = parent

    if spec.accent == true then
        local stripe = Instance.new("Frame")
        stripe.Name = "Accent"
        stripe.Position = UDim2.fromOffset(0, 0)
        stripe.Size = UDim2.new(0, 2, 1, 0)
        stripe.BackgroundColor3 = color("accent")
        stripe.BorderSizePixel = 0
        stripe.Parent = row
    end

    text(row, {
        name = "Name",
        text = spec.label or "",
        position = UDim2.fromOffset(10, 0),
        size = UDim2.new(1, -10 - (spec.detailWidth or 96), 1, 0),
        color = spec.color or color("text"),
        textSize = spec.textSize or Theme.type.body,
        xalign = Enum.TextXAlignment.Left,
        truncate = Enum.TextTruncate.AtEnd,
        zindex = 1,
    })
    text(row, {
        name = "Detail",
        text = spec.detail or "",
        position = UDim2.fromOffset(0, 0),
        size = UDim2.new(1, -10, 1, 0),
        color = spec.detailColor or color("textSubtle"),
        textSize = spec.detailSize or Theme.type.micro,
        xalign = Enum.TextXAlignment.Right,
        truncate = Enum.TextTruncate.AtEnd,
        zindex = 1,
    })
    return row
end

function UI.Divider(parent, spec)
    spec = spec or {}
    local line = Instance.new("Frame")
    line.Name = spec.name or "Divider"
    line.Position = spec.position or UDim2.fromOffset(0, 0)
    line.Size = spec.size or UDim2.new(1, 0, 0, 1)
    line.BackgroundColor3 = spec.color or color("border")
    line.BackgroundTransparency = spec.transparency or 0
    line.BorderSizePixel = 0
    line.ZIndex = spec.zindex or 1
    line.Parent = parent
    return line
end

-- Icon set: geometric GuiObjects only. Each kind is drawn inside an N x N
-- frame from bars, rounded rectangles, circles and rotations.
function UI.Icon(parent, spec)
    spec = spec or {}
    local size = spec.size or Theme.icon.size
    local tint = spec.color or color("textMuted")
    local icon = Instance.new("Frame")
    icon.Name = spec.name or "Icon"
    icon.Size = UDim2.fromOffset(size, size)
    icon.Position = spec.position or UDim2.fromOffset(0, 0)
    icon.AnchorPoint = spec.anchor or Vector2.new(0, 0)
    icon.BackgroundTransparency = 1
    icon.BorderSizePixel = 0
    icon.ZIndex = spec.zindex or 2
    icon.Parent = parent

    local function shape(name, x, y, w, h, radius, rotation, fill)
        local part = Instance.new("Frame")
        part.Name = name
        part.Position = UDim2.fromOffset(x, y)
        part.Size = UDim2.fromOffset(w, h)
        part.BackgroundColor3 = tint
        part.BackgroundTransparency = fill == false and 1 or 0
        part.BorderSizePixel = 0
        part.Rotation = rotation or 0
        part.Parent = icon
        if radius ~= nil and radius > 0 then
            corner(part, radius)
        end
        if fill == false then
            band(part, {
                color = tint,
                thickness = 1,
                transparency = 0,
            })
        end
        return part
    end

    local function centered(name, w, h, angle, radius)
        local part = shape(
            name,
            math.floor((size - w) * 0.5),
            math.floor((size - h) * 0.5),
            w,
            h,
            radius,
            angle,
            true
        )
        part.AnchorPoint = Vector2.new(0.5, 0.5)
        part.Position = UDim2.fromScale(0.5, 0.5)
        return part
    end

    local kind = spec.kind or "dot"
    if kind == "menu" then
        local width = math.floor(size * 0.72)
        local x = math.floor((size - width) * 0.5)
        local height = math.max(2, math.floor(size * 0.11))
        for index = 1, 3 do
            shape(
                "Shape" .. index,
                x,
                math.floor(size * (0.24 + (index - 1) * 0.26) - height * 0.5),
                width,
                height,
                1,
                0,
                true
            )
        end
    elseif kind == "chat" then
        local bubble = shape(
            "Shape1",
            math.floor(size * 0.14),
            math.floor(size * 0.2),
            math.floor(size * 0.72),
            math.floor(size * 0.52),
            math.floor(size * 0.16),
            0,
            false
        )
        for index = 1, 3 do
            shape(
                "Shape" .. (index + 1),
                math.floor(size * (0.3 + (index - 1) * 0.16)),
                math.floor(size * 0.44),
                math.max(2, math.floor(size * 0.08)),
                math.max(2, math.floor(size * 0.08)),
                Theme.radius.pill,
                0,
                true
            )
        end
        bubble.Name = "Bubble"
    elseif kind == "players" then
        shape(
            "Shape1",
            math.floor(size * 0.36),
            math.floor(size * 0.14),
            math.floor(size * 0.28),
            math.floor(size * 0.28),
            Theme.radius.pill,
            0,
            true
        )
        shape(
            "Shape2",
            math.floor(size * 0.16),
            math.floor(size * 0.52),
            math.floor(size * 0.68),
            math.floor(size * 0.3),
            math.floor(size * 0.15),
            0,
            true
        )
    elseif kind == "bag" then
        shape(
            "Handle",
            math.floor(size * 0.32),
            math.floor(size * 0.1),
            math.floor(size * 0.36),
            math.floor(size * 0.3),
            math.floor(size * 0.08),
            0,
            false
        )
        shape(
            "Body",
            math.floor(size * 0.12),
            math.floor(size * 0.36),
            math.floor(size * 0.76),
            math.floor(size * 0.52),
            math.floor(size * 0.1),
            0,
            true
        )
    elseif kind == "close" then
        centered("Shape1", math.floor(size * 0.66), 2, 45, 1)
        centered("Shape2", math.floor(size * 0.66), 2, -45, 1)
    elseif kind == "check" then
        centered("Shape1", math.floor(size * 0.3), 2, 45, 1)
        centered("Shape2", math.floor(size * 0.56), 2, -45, 1)
    elseif kind == "chevron" then
        local part1 = shape(
            "Shape1",
            math.floor(size * 0.38),
            math.floor(size * 0.3),
            math.floor(size * 0.3),
            2,
            1,
            45,
            true
        )
        local part2 = shape(
            "Shape2",
            math.floor(size * 0.38),
            math.floor(size * 0.56),
            math.floor(size * 0.3),
            2,
            1,
            -45,
            true
        )
        part1.AnchorPoint = Vector2.new(0.5, 0.5)
        part1.Position = UDim2.fromScale(0.55, 0.42)
        part2.AnchorPoint = Vector2.new(0.5, 0.5)
        part2.Position = UDim2.fromScale(0.55, 0.58)
    elseif kind == "warning" then
        shape(
            "Shape1",
            math.floor(size * 0.14),
            math.floor(size * 0.14),
            math.floor(size * 0.72),
            math.floor(size * 0.72),
            Theme.radius.pill,
            0,
            false
        )
        shape(
            "Shape2",
            math.floor(size * 0.46),
            math.floor(size * 0.3),
            math.max(2, math.floor(size * 0.08)),
            math.floor(size * 0.28),
            1,
            0,
            true
        )
        shape(
            "Shape3",
            math.floor(size * 0.46),
            math.floor(size * 0.64),
            math.max(2, math.floor(size * 0.08)),
            math.max(2, math.floor(size * 0.08)),
            1,
            0,
            true
        )
    elseif kind == "sliders" then
        for index = 1, 3 do
            local y = math.floor(size * (0.24 + (index - 1) * 0.26))
            shape("Shape" .. index, math.floor(size * 0.14), y, math.floor(size * 0.72), 2, 1, 0, true)
            shape(
                "Knob" .. index,
                math.floor(size * (0.28 + (index - 1) * 0.2)),
                y - 2,
                math.max(3, math.floor(size * 0.2)),
                math.max(3, math.floor(size * 0.2)),
                Theme.radius.pill,
                0,
                true
            )
        end
    elseif kind == "exit" then
        shape(
            "Door",
            math.floor(size * 0.18),
            math.floor(size * 0.14),
            math.floor(size * 0.34),
            math.floor(size * 0.72),
            2,
            0,
            false
        )
        shape("Arrow", math.floor(size * 0.44), math.floor(size * 0.49), math.floor(size * 0.4), 2, 1, 0, true)
        centered("Head1", math.floor(size * 0.28), 2, 45, 1)
        centered("Head2", math.floor(size * 0.28), 2, -45, 1)
    elseif kind == "brand" then
        shape("Spine", 2, 2, math.max(2, math.floor(size * 0.16)), size - 4, 1, 0, true)
        shape(
            "Top",
            2,
            2,
            math.floor(size * 0.62),
            math.max(2, math.floor(size * 0.16)),
            1,
            0,
            true
        )
        shape(
            "Middle",
            2,
            math.floor(size * 0.43),
            math.floor(size * 0.46),
            math.max(2, math.floor(size * 0.14)),
            1,
            0,
            true
        )
        local leg = shape(
            "Leg",
            math.floor(size * 0.58),
            math.floor(size * 0.52),
            math.max(2, math.floor(size * 0.14)),
            math.floor(size * 0.46),
            1,
            38,
            true
        )
        leg.AnchorPoint = Vector2.new(0.5, 0.5)
        leg.Position = UDim2.fromScale(0.62, 0.71)
    else
        shape(
            "Shape1",
            math.floor(size * 0.3),
            math.floor(size * 0.3),
            math.floor(size * 0.4),
            math.floor(size * 0.4),
            Theme.radius.pill,
            0,
            true
        )
    end
    return icon
end

function UI.Toast(parent, note)
    note = note or {}
    local toast = Instance.new("Frame")
    toast.Name = note.name or "Toast"
    toast.Position = note.position or UDim2.fromOffset(0, 0)
    toast.LayoutOrder = note.order or 0
    toast.Size = UDim2.fromOffset(note.width or 300, note.height or 64)
    toast.BackgroundColor3 = color("raised")
    toast.BackgroundTransparency = 0
    toast.BorderSizePixel = 0
    toast.ZIndex = note.zindex or 1
    toast.Parent = parent
    corner(toast, Theme.radius.md)
    band(toast, { color = color("border"), thickness = 1, transparency = 0 })

    local tone = note.tone or "accent"
    local stripe = Instance.new("Frame")
    stripe.Name = "Tone"
    stripe.Position = UDim2.fromOffset(0, 0)
    stripe.Size = UDim2.new(0, 2, 1, 0)
    stripe.BackgroundColor3 = color(tone)
    stripe.BorderSizePixel = 0
    stripe.Parent = toast
    local stripeCorner = Instance.new("UICorner")
    stripeCorner.CornerRadius = UDim.new(0, 1)
    stripeCorner.Parent = stripe

    text(toast, {
        name = "Title",
        text = note.title or "Notification",
        position = UDim2.fromOffset(14, 8),
        size = UDim2.new(1, -28, 0, 18),
        color = color("text"),
        textSize = Theme.type.label,
        xalign = Enum.TextXAlignment.Left,
        truncate = Enum.TextTruncate.AtEnd,
    })
    text(toast, {
        name = "Body",
        text = note.body or "",
        position = UDim2.fromOffset(14, 28),
        size = UDim2.new(1, -28, 0, 30),
        color = color("textMuted"),
        textSize = Theme.type.small,
        wrap = true,
        yalign = Enum.TextYAlignment.Top,
    })
    return toast
end

-- A titled panel with a content frame. Callers fill `content`, which excludes
-- the header and its divider.
function UI.Modal(parent, spec)
    spec = spec or {}
    local modal = UI.Panel(parent, {
        name = spec.name or "Modal",
        position = spec.position,
        size = spec.size or UDim2.fromOffset(360, 340),
        anchor = spec.anchor,
        variant = "modal",
        radius = spec.radius or Theme.radius.lg,
    })
    text(modal, {
        name = "Title",
        text = spec.title or "Menu",
        position = UDim2.fromOffset(Theme.space.xl, 18),
        size = UDim2.new(1, -48, 0, 26),
        color = color("text"),
        textSize = Theme.type.title,
        xalign = Enum.TextXAlignment.Left,
    })
    if spec.subtitle ~= nil and spec.subtitle ~= "" then
        text(modal, {
            name = "Subtitle",
            text = spec.subtitle,
            position = UDim2.fromOffset(Theme.space.xl, 46),
            size = UDim2.new(1, -48, 0, 14),
            color = color("textMuted"),
            textSize = Theme.type.caption,
            xalign = Enum.TextXAlignment.Left,
        })
    end
    UI.Divider(modal, {
        name = "HeaderDivider",
        position = UDim2.fromOffset(Theme.space.xl, 68),
        size = UDim2.new(1, -Theme.space.xl * 2, 0, 1),
    })
    local content = Instance.new("Frame")
    content.Name = "Content"
    content.Position = UDim2.fromOffset(Theme.space.xl, 80)
    content.Size = UDim2.new(1, -Theme.space.xl * 2, 1, -104)
    content.BackgroundTransparency = 1
    content.BorderSizePixel = 0
    content.Parent = modal
    if spec.onClose ~= nil then
        local close = UI.Button(modal, {
            name = "CloseButton",
            icon = "close",
            variant = "icon",
            size = UDim2.fromOffset(28, 28),
            position = UDim2.new(1, -16, 0, 16),
            anchor = Vector2.new(1, 0),
            label = "Close",
            iconSize = 12,
        })
        close.Activated:Connect(spec.onClose)
    end
    return modal, content
end

function UI.VersionBadge(parent, spec)
    spec = spec or {}
    local label = spec.text or Theme.version_text()
    local width = spec.width or math.floor(#label * 6 + 30)
    local badge = Instance.new("Frame")
    badge.Name = spec.name or "VersionBadge"
    badge.Position = spec.position or UDim2.fromOffset(0, 0)
    badge.Size = UDim2.fromOffset(width, 22)
    badge.BackgroundColor3 = color("raised")
    badge.BackgroundTransparency = spec.transparency or 0
    badge.BorderSizePixel = 0
    badge.ZIndex = spec.zindex or 1
    badge.Parent = parent
    corner(badge, Theme.radius.sm)
    band(badge, { color = color("border"), thickness = 1, transparency = 0 })
    UI.Icon(badge, {
        kind = "brand",
        size = 12,
        color = color("accent"),
        position = UDim2.fromOffset(8, 5),
    })
    text(badge, {
        name = "Version",
        text = label,
        position = UDim2.fromOffset(24, 0),
        size = UDim2.new(1, -28, 1, 0),
        color = color("textMuted"),
        textSize = Theme.type.caption,
        xalign = Enum.TextXAlignment.Left,
    })
    return badge
end
