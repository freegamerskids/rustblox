//! Luau-level tests for the datatype bindings.

use mlua::{Lua, Value};
use rbx_math::{
    Axes, BrickColor, CFrame, Color3, ColorSequence, Faces, NumberRange, NumberSequence, Ray, Rect,
    Region3, Region3int16, UDim, UDim2, Vector2, Vector2int16, Vector3, Vector3int16,
};
use rbx_variant::{
    Color3uint8, Content, CustomPhysicalProperties, EnumValue, Font, FontStyle, Variant,
    VariantType,
};

use super::{lua_to_variant, register, variant_to_lua};

const PRELUDE: &str = r##"
local EPS = 1e-5
local function near(a, b, eps)
    return math.abs(a - b) <= (eps or EPS)
end
local function veq(a, b, eps)
    return (a - b).Magnitude <= (eps or EPS)
end
"##;

fn lua() -> Lua {
    let lua = Lua::new();
    register(&lua).expect("datatypes register");
    lua
}

fn run(lua: &Lua, source: &str) {
    let source = format!("{PRELUDE}\n{source}");
    lua.load(&source).exec().unwrap_or_else(|error| {
        let numbered = source
            .lines()
            .enumerate()
            .map(|(index, line)| format!("{:4} {line}", index + 1))
            .collect::<Vec<_>>()
            .join("\n");
        panic!("Luau assertion failed: {error}\n{numbered}");
    });
}

#[test]
fn vector3_from_luau() {
    let lua = lua();
    run(
        &lua,
        r##"
        local v = Vector3.new(1, 2, 3)
        assert(v.X == 1 and v.Y == 2 and v.Z == 3)
        assert(v.x == 1 and v.y == 2 and v.z == 3)
        assert(v.Magnitude == math.sqrt(14) or near(v.Magnitude, math.sqrt(14)))
        assert(veq(v.Unit, Vector3.new(1 / math.sqrt(14), 2 / math.sqrt(14), 3 / math.sqrt(14))))
        assert(Vector3.new() == Vector3.zero)
        assert(Vector3.new(5) == Vector3.new(5, 0, 0))
        assert(Vector3.new(Vector3int16.new(1, 2, 3)) == Vector3.zero)
        assert(Vector2.new(Vector2int16.new(1, 2)) == Vector2.zero)
        assert(Vector3.one == Vector3.new(1, 1, 1))
        assert(Vector3.xAxis == Vector3.new(1, 0, 0))
        assert(Vector3.yAxis == Vector3.new(0, 1, 0))
        assert(Vector3.zAxis == Vector3.new(0, 0, 1))
        assert(Vector3.FromAxis("Y") == Vector3.yAxis)
        assert(Vector3.FromNormalId("Front") == Vector3.new(0, 0, -1))

        assert(v + Vector3.one == Vector3.new(2, 3, 4))
        assert(v - Vector3.one == Vector3.new(0, 1, 2))
        assert(v * 2 == Vector3.new(2, 4, 6))
        assert(2 * v == Vector3.new(2, 4, 6))
        assert(v / 2 == Vector3.new(0.5, 1, 1.5))
        assert(6 / Vector3.new(2, 3, 6) == Vector3.new(3, 2, 1))
        assert(-v == Vector3.new(-1, -2, -3))
        assert(Vector3.new(7, -1, 5) // 2 == Vector3.new(3, -1, 2))
        assert(Vector3.new(7, -1, 5) // Vector3.new(2, 2, 2) == Vector3.new(3, -1, 2))

        assert(v:Dot(Vector3.one) == 6)
        assert(v:Cross(Vector3.yAxis) == Vector3.new(-3, 0, 1))
        assert(v:Abs() == v)
        assert(Vector3.new(1.2, -1.2, 0):Floor() == Vector3.new(1, -2, 0))
        assert(Vector3.new(1.2, -1.2, 0):Ceil() == Vector3.new(2, -1, 0))
        assert(Vector3.new(-3, 0, 8):Sign() == Vector3.new(-1, 0, 1))
        assert(near(Vector3.xAxis:Angle(Vector3.yAxis), math.pi / 2))
        assert(near(Vector3.xAxis:Angle(Vector3.yAxis, Vector3.zAxis), math.pi / 2))
        assert(near(Vector3.yAxis:Angle(Vector3.xAxis, Vector3.zAxis), -math.pi / 2))
        assert(v:Lerp(Vector3.new(2, 4, 6), 0.5) == Vector3.new(1.5, 3, 4.5))
        assert(v:lerp(Vector3.new(2, 4, 6), 1) == Vector3.new(2, 4, 6))
        assert(v:Max(Vector3.new(0, 5, 0)) == Vector3.new(1, 5, 3))
        assert(v:Min(Vector3.new(0, 5, 0)) == Vector3.new(0, 2, 0))
        assert(Vector3.max(Vector3.zero, Vector3.one) == Vector3.one)
        assert(Vector3.min(Vector3.zero, Vector3.one) == Vector3.zero)

        assert(Vector3.new(1, 0, 0):FuzzyEq(Vector3.new(1 + 1e-6, 0, 0)))
        assert(Vector3.new(1, 0, 0):isClose(Vector3.new(1, 0, 0)))
        assert(Vector3.new(20, 0, 0):FuzzyEq(Vector3.zero, 1))
        assert(not Vector3.zero:FuzzyEq(Vector3.new(20, 0, 0), 1))
        assert(Vector3.new(100, 100, 100):FuzzyEq(Vector3.new(1000, 1000, 1000), 10))

        assert(typeof(v) == "Vector3")
        assert(tostring(v) == "1, 2, 3")
        assert(tostring(Vector3.new(0.5, -0.25, 0)) == "0.5, -0.25, 0")
        assert(v.Nope == nil)
        assert(not pcall(function() v.X = 5 end))

        local ok, message = pcall(function() return v + "x" end)
        assert(not ok and tostring(message):find("Vector3") ~= nil)
        "##,
    );
}

#[test]
fn vector2_from_luau() {
    let lua = lua();
    run(
        &lua,
        r##"
        local v = Vector2.new(3, 4)
        assert(v.X == 3 and v.Y == 4 and v.x == 3 and v.y == 4)
        assert(v.Magnitude == 5)
        assert(veq(v.Unit, Vector2.new(0.6, 0.8)))
        assert(Vector2.new() == Vector2.zero)
        assert(Vector2.new(5) == Vector2.new(5, 0))
        assert(Vector2.xAxis == Vector2.new(1, 0))
        assert(Vector2.yAxis == Vector2.new(0, 1))
        assert(Vector2.one == Vector2.new(1, 1))

        assert(v + Vector2.one == Vector2.new(4, 5))
        assert(v - Vector2.one == Vector2.new(2, 3))
        assert(v * 2 == Vector2.new(6, 8))
        assert(2 * v == Vector2.new(6, 8))
        assert(v / 2 == Vector2.new(1.5, 2))
        assert(-v == Vector2.new(-3, -4))
        assert(Vector2.new(7, -1) // 2 == Vector2.new(3, -1))

        assert(v:Dot(Vector2.one) == 7)
        assert(Vector2.new(1, 2):Cross(Vector2.new(3, 4)) == -2)
        assert(Vector2.new(3, 4):Abs() == Vector2.new(3, 4))
        assert(near(Vector2.xAxis:Angle(Vector2.yAxis), math.pi / 2))
        assert(near(Vector2.yAxis:Angle(Vector2.xAxis, true), -math.pi / 2))
        assert(v:Lerp(Vector2.zero, 0.5) == Vector2.new(1.5, 2))
        assert(v:Max(Vector2.new(10, 0)) == Vector2.new(10, 4))
        assert(Vector2.max(Vector2.zero, Vector2.one) == Vector2.one)
        assert(Vector2.new(1.000001, 0):FuzzyEq(Vector2.xAxis))
        assert(not Vector2.new(20, 0):FuzzyEq(Vector2.zero, 1))
        assert(typeof(v) == "Vector2")
        assert(tostring(v) == "3, 4")
        "##,
    );
}

#[test]
fn int16_vectors_from_luau() {
    let lua = lua();
    run(
        &lua,
        r##"
        local v = Vector3int16.new(1.9, -1.9, 32768)
        assert(v.X == 1 and v.Y == -2 and v.Z == -32768)
        assert(Vector3int16.new() == Vector3int16.new(0, 0, 0))
        assert(Vector3int16.new(5, 6) == Vector3int16.new(5, 6, 0))

        assert(Vector3int16.new(1, 2, 3) + Vector3int16.new(1, 1, 1) == Vector3int16.new(2, 3, 4))
        assert(Vector3int16.new(1, 2, 3) - Vector3int16.new(1, 1, 1) == Vector3int16.new(0, 1, 2))
        assert(Vector3int16.new(32767, 0, 0) + Vector3int16.new(1, 0, 0) == Vector3int16.new(-32768, 0, 0))
        assert(Vector3int16.new(2, 3, 4) * Vector3int16.new(2, 2, 2) == Vector3int16.new(4, 6, 8))
        assert(2 * Vector3int16.new(1, 2, 3) == Vector3int16.new(2, 4, 6))
        assert(Vector3int16.new(7, 1, 0) / Vector3int16.new(2, 2, 1) == Vector3int16.new(3, 0, 0))
        assert(Vector3int16.new(-7, 0, 0) / Vector3int16.new(2, 1, 1) == Vector3int16.new(-4, 0, 0))
        assert(Vector3int16.new(7, 0, 0) / 2 == Vector3int16.new(3, 0, 0))
        assert(Vector3int16.new(-7, 0, 0) / 2 == Vector3int16.new(-3, 0, 0))
        assert(not pcall(function() return Vector3int16.new(1, 0, 0) / 0 end))

        local v2 = Vector2int16.new(1.9, -1.9)
        assert(v2.X == 1 and v2.Y == -2)
        assert(v2 + Vector2int16.new(1, 1) == Vector2int16.new(2, -1))
        assert(v2 * 2 == Vector2int16.new(2, -4))
        assert(Vector2int16.new(5, 0) / 2 == Vector2int16.new(2, 0))
        assert(typeof(v) == "Vector3int16")
        assert(typeof(v2) == "Vector2int16")
        assert(tostring(v) == "1, -2, -32768")
        "##,
    );
}

#[test]
fn cframe_from_luau() {
    let lua = lua();
    run(
        &lua,
        r##"
        local identity = CFrame.new()
        assert(identity.Position == Vector3.zero)
        assert(identity.RightVector == Vector3.xAxis)
        assert(identity.UpVector == Vector3.yAxis)
        assert(identity.LookVector == Vector3.new(0, 0, -1))
        assert(CFrame.identity == identity)
        assert(tostring(identity) == "0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1")

        local x, y, z, r00, r01, r02, r10, r11, r12, r20, r21, r22 = identity:GetComponents()
        assert(x == 0 and y == 0 and z == 0)
        assert(r00 == 1 and r11 == 1 and r22 == 1)
        assert(r01 == 0 and r02 == 0 and r10 == 0 and r12 == 0 and r20 == 0 and r21 == 0)

        local quarter = CFrame.Angles(0, math.pi / 2, 0)
        assert(veq(quarter * Vector3.xAxis, Vector3.new(0, 0, -1)))
        assert(veq(quarter * Vector3.zAxis, Vector3.new(1, 0, 0)))
        assert(veq(quarter.RightVector, Vector3.new(0, 0, -1)))
        assert(veq(quarter.UpVector, Vector3.yAxis))
        assert(veq(quarter.LookVector, Vector3.new(-1, 0, 0)))

        local pitch = CFrame.Angles(math.pi / 2, 0, 0)
        assert(veq(pitch.UpVector, Vector3.new(0, 0, 1)))
        assert(veq(pitch.LookVector, Vector3.yAxis))

        local roll = CFrame.Angles(0, 0, math.pi / 2)
        assert(veq(roll.RightVector, Vector3.yAxis))
        assert(veq(roll.UpVector, Vector3.new(-1, 0, 0)))

        local up = CFrame.lookAt(Vector3.zero, Vector3.yAxis)
        assert(veq(up.RightVector, Vector3.new(0, 0, -1)))
        assert(veq(up.UpVector, Vector3.xAxis))
        assert(veq(up.LookVector, Vector3.yAxis))
        local down = CFrame.lookAt(Vector3.zero, -Vector3.yAxis)
        assert(veq(down.RightVector, Vector3.new(0, 0, 1)))
        assert(veq(down.UpVector, Vector3.xAxis))
        assert(veq(down.LookVector, -Vector3.yAxis))

        local axis = CFrame.fromAxisAngle(Vector3.new(0, 2, 0), math.pi / 2)
        assert(veq(axis.RightVector, quarter.RightVector))
        assert(veq(axis.UpVector, quarter.UpVector))
        assert(veq(axis.LookVector, quarter.LookVector))

        local matrix = CFrame.fromMatrix(Vector3.new(0, 5, 0), Vector3.xAxis, Vector3.yAxis)
        assert(veq(matrix.Position, Vector3.new(0, 5, 0)))
        assert(veq(matrix.RightVector, Vector3.xAxis))
        assert(veq(matrix.UpVector, Vector3.yAxis))
        assert(veq(matrix.LookVector, Vector3.new(0, 0, -1)))

        local straight_up = CFrame.fromComponents(0,0,0, 0,1,0, 0,0,-1, -1,0,0)
        assert(veq(straight_up.RightVector, Vector3.new(0, 0, -1)))
        assert(veq(straight_up.UpVector, Vector3.xAxis))
        assert(veq(straight_up.LookVector, Vector3.yAxis))

        local quaternion = CFrame.new(1, 2, 3, 0, math.sin(math.pi / 4), 0, math.cos(math.pi / 4))
        assert(veq(quaternion.Position, Vector3.new(1, 2, 3)))
        assert(veq(quaternion.RightVector, quarter.RightVector))
        assert(veq(quaternion.LookVector, quarter.LookVector))

        local a = CFrame.new(1, 2, 3) * CFrame.Angles(0, math.pi / 2, 0)
        local b = CFrame.new(4, 5, 6)
        local product = a * b
        assert(veq(product.Position, Vector3.new(7, 7, -1)))
        assert(veq(product.Rotation.RightVector, a.Rotation.RightVector))
        assert(veq(a * Vector3.xAxis, Vector3.new(1, 2, 2)))
        assert(veq((a + Vector3.yAxis).Position, Vector3.new(1, 3, 3)))
        assert(veq((a - Vector3.yAxis).Position, Vector3.new(1, 1, 3)))

        assert(veq(a:Inverse().Position, Vector3.new(3, -2, -1)))
        assert(veq(a:Inverse().RightVector, CFrame.Angles(0, -math.pi / 2, 0).RightVector))
        assert(veq((a * a:Inverse()).Position, Vector3.zero))

        local lerped = CFrame.identity:Lerp(CFrame.new(10, 20, 30) * CFrame.Angles(0, math.pi / 2, 0), 0.5)
        assert(veq(lerped.Position, Vector3.new(5, 10, 15)))
        assert(veq(lerped.RightVector, CFrame.Angles(0, math.pi / 4, 0).RightVector))

        local euler = CFrame.fromEulerAnglesXYZ(0.3, -0.7, 1.1)
        local ex, ey, ez = euler:ToEulerAnglesXYZ()
        assert(near(ex, 0.3, 1e-4) and near(ey, -0.7, 1e-4) and near(ez, 1.1, 1e-4))
        local rebuilt = CFrame.fromEulerAnglesXYZ(ex, ey, ez)
        assert(veq(rebuilt.RightVector, euler.RightVector, 1e-4))

        local orientation = CFrame.fromOrientation(0.3, 0.4, 0.5)
        local ox, oy, oz = orientation:ToOrientation()
        assert(veq(CFrame.fromOrientation(ox, oy, oz).LookVector, orientation.LookVector, 1e-4))

        local about_axis = CFrame.fromAxisAngle(Vector3.new(1, 2, 3), 0.7)
        local axis_vector, angle = about_axis:ToAxisAngle()
        assert(near(angle, 0.7))
        assert(veq(CFrame.fromAxisAngle(axis_vector, angle).RightVector, about_axis.RightVector))

        assert(near(CFrame.identity:AngleBetween(quarter), math.pi / 2))
        assert(quarter:FuzzyEq(quarter))
        assert(quarter:FuzzyEq(quarter + Vector3.new(1e-6, 0, 0)))
        assert(not quarter:FuzzyEq(quarter + Vector3.new(1e-4, 0, 0)))

        local world = CFrame.new(5, 10, 0)
        assert(veq(world:ToWorldSpace(CFrame.new(0, 2, 0)).Position, Vector3.new(5, 12, 0)))
        assert(veq(world:PointToWorldSpace(Vector3.new(0, 4, 0)), Vector3.new(5, 14, 0)))
        assert(veq(world:VectorToWorldSpace(Vector3.new(0, 4, 0)), Vector3.new(0, 4, 0)))
        assert(veq(world:PointToObjectSpace(Vector3.new(5, 14, 0)), Vector3.new(0, 4, 0)))

        local skew = CFrame.fromMatrix(Vector3.new(1, 2, 3), Vector3.new(2, 0, 0), Vector3.new(2, 3, 0))
        assert(veq(skew:Orthonormalize().RightVector, Vector3.xAxis))
        assert(veq(skew:Orthonormalize().UpVector, Vector3.yAxis))
        assert(veq(skew:Orthonormalize().Position, Vector3.new(1, 2, 3)))

        assert(typeof(identity) == "CFrame")
        assert(not pcall(function() return identity + 1 end))
        "##,
    );
}

#[test]
fn color3_and_brickcolor_from_luau() {
    let lua = lua();
    run(
        &lua,
        r##"
        local orange = Color3.fromRGB(255, 128, 0)
        assert(orange.R == 1)
        assert(near(orange.G, 128 / 255))
        assert(orange.B == 0)
        assert(orange:ToHex() == "ff8000")
        assert(Color3.fromHex("#FF8000") == orange)
        assert(Color3.fromHex("0f0") == Color3.new(0, 1, 0))
        assert(not pcall(Color3.fromHex, "ggg"))
        assert(not pcall(Color3.fromHex, "#12345"))

        assert(Color3.fromHSV(0, 1, 1) == Color3.new(1, 0, 0))
        assert(near(Color3.fromHSV(1 / 3, 1, 1).G, 1))
        assert(near(Color3.fromHSV(1 / 3, 1, 1).R, 0))
        assert(Color3.fromHSV(1, 1, 1) == Color3.new(1, 0, 0))
        local hue, saturation, value = orange:ToHSV()
        assert(near(hue, 0.08366013) and saturation == 1 and value == 1)

        assert(Color3.new(1, 1, 1):Lerp(Color3.new(0, 0, 0), 0.5) == Color3.new(0.5, 0.5, 0.5))
        assert(Color3.new(1, 0, 0) + Color3.new(0, 1, 0) == Color3.new(1, 1, 0))
        assert(Color3.new(1, 0, 0) - Color3.new(0, 1, 0) == Color3.new(1, -1, 0))
        assert(Color3.new(1, 0, 0) * 0.5 == Color3.new(0.5, 0, 0))
        assert(1 - Color3.new(0, 0.25, 1) == Color3.new(1, 0.75, 0))
        assert(typeof(orange) == "Color3")
        assert(tostring(orange) == "1, 0.5019608, 0")

        local white = BrickColor.new(1)
        assert(white.Number == 1 and white.Name == "White")
        assert(near(white.Color.R, 242 / 255))
        assert(BrickColor.new("Bright red").Number == 21)
        assert(BrickColor.new(Color3.new(1, 0, 0)).Number == 1004)
        assert(BrickColor.new(0.502, 0.734, 0.859).Number == 11)
        assert(BrickColor.palette(0).Name == "Earth green")
        assert(not pcall(BrickColor.new, "No such colour"))
        assert(not pcall(BrickColor.palette, 128))
        assert(typeof(white) == "BrickColor")
        assert(tostring(white) == "White")
        assert(tostring(BrickColor.new(1003)) == "Really black")
        "##,
    );
}

#[test]
fn ui_values_from_luau() {
    let lua = lua();
    run(
        &lua,
        r##"
        local udim = UDim.new(0.5, 10.7)
        assert(udim.Scale == 0.5 and udim.Offset == 10)
        assert(UDim.new() == UDim.new(0, 0))
        assert((udim + UDim.new(0.25, 40)) == UDim.new(0.75, 50))
        assert((udim - UDim.new(0.25, 40)) == UDim.new(0.25, -30))
        assert(UDim.new(0.5, 10):Lerp(UDim.new(1, 20), 0.5) == UDim.new(0.75, 15))
        assert(UDim.new(0, 0):Lerp(UDim.new(0, 3), 0.5).Offset == 1)
        assert(tostring(udim) == "{0.5, 10}")
        assert(typeof(udim) == "UDim")

        local udim2 = UDim2.new(0.5, 10, 0.25, 20)
        assert(udim2.X == UDim.new(0.5, 10))
        assert(udim2.Y == UDim.new(0.25, 20))
        assert(udim2.Width == udim2.X and udim2.Height == udim2.Y)
        assert(UDim2.fromScale(0.5, 1) == UDim2.new(0.5, 0, 1, 0))
        assert(UDim2.fromOffset(100, 40) == UDim2.new(0, 100, 0, 40))
        assert(UDim2.new(UDim.new(0.5, 10), UDim.new(1, 0)) == UDim2.new(0.5, 10, 1, 0))
        assert(UDim2.fromOffset(100, 50):Lerp(UDim2.fromScale(1, 1), 0.5) == UDim2.new(0.5, 50, 0.5, 25))
        assert((udim2 + UDim2.new(0.25, -4, 1, 5)) == UDim2.new(0.75, 6, 1.25, 25))
        assert((udim2 - UDim2.new(0.25, -4, 1, 5)) == UDim2.new(0.25, 14, -0.75, 15))
        assert(tostring(udim2) == "{0.5, 10}, {0.25, 20}")
        assert(typeof(udim2) == "UDim2")

        local rect = Rect.new(Vector2.new(110, 70), Vector2.new(10, 20))
        assert(rect.Min == Vector2.new(10, 20))
        assert(rect.Max == Vector2.new(110, 70))
        assert(rect.Width == 100 and rect.Height == 50)
        assert(rect == Rect.new(10, 20, 110, 70))
        assert(Rect.new(110, 70, 10, 20) == rect)
        assert(Rect.new() == Rect.new(0, 0, 0, 0))
        assert(tostring(rect) == "10, 20, 110, 70")
        assert(typeof(rect) == "Rect")
        "##,
    );
}

#[test]
fn geometry_values_from_luau() {
    let lua = lua();
    run(
        &lua,
        r##"
        local ray = Ray.new(Vector3.zero, Vector3.new(10, 0, 0))
        assert(ray.Origin == Vector3.zero)
        assert(ray.Direction == Vector3.new(10, 0, 0))
        assert(ray.Unit.Direction == Vector3.xAxis)
        assert(ray:ClosestPoint(Vector3.new(4, 3, 0)) == Vector3.new(4, 0, 0))
        assert(ray:ClosestPoint(Vector3.new(-5, 2, 0)) == Vector3.zero)
        assert(ray:Distance(Vector3.new(4, 3, 0)) == 3)
        assert(Ray.new().Direction == Vector3.zero)
        assert(tostring(ray) == "{0, 0, 0}, {10, 0, 0}")
        assert(typeof(ray) == "Ray")

        local region = Region3.new(Vector3.zero, Vector3.new(4, 2, 6))
        assert(region.Size == Vector3.new(4, 2, 6))
        assert(region.CFrame.Position == Vector3.new(2, 1, 3))
        assert(region:ExpandToGrid(4) == Region3.new(Vector3.zero, Vector3.new(4, 4, 8)))
        assert(Region3.new().Size == Vector3.zero)
        assert(tostring(region) == "{0, 0, 0}, {4, 2, 6}")
        assert(typeof(region) == "Region3")

        local ir = Region3int16.new(Vector3int16.new(0, 0, -3), Vector3int16.new(4, 4, 4))
        assert(ir.Min == Vector3int16.new(0, 0, -3))
        assert(ir.Max == Vector3int16.new(4, 4, 4))
        assert(Region3int16.new() == Region3int16.new(Vector3int16.new(), Vector3int16.new()))
        assert(tostring(ir) == "{0, 0, -3}, {4, 4, 4}")
        assert(typeof(ir) == "Region3int16")

        local faces = Faces.new("Top", "Left")
        assert(faces.Top and faces.Left)
        assert(not faces.Right and not faces.Bottom and not faces.Front and not faces.Back)
        assert(Faces.new() == Faces.new())
        assert(Faces.new("Top", "Top") == Faces.new("Top"))
        assert(tostring(faces) == "Top, Left")
        assert(typeof(faces) == "Faces")

        local axes = Axes.new("X", "Front")
        assert(axes.X and axes.Z and not axes.Y)
        assert(Axes.new("Top", "Right") == Axes.new("X", "Y"))
        assert(Axes.new() == Axes.new())
        assert(tostring(axes) == "X, Z")
        assert(typeof(axes) == "Axes")
        assert(not pcall(Faces.new, "Nope"))
        "##,
    );
}

#[test]
fn ranges_and_sequences_from_luau() {
    let lua = lua();
    run(
        &lua,
        r##"
        local range = NumberRange.new(1, 3)
        assert(range.Min == 1 and range.Max == 3)
        assert(NumberRange.new(5).Min == 5 and NumberRange.new(5).Max == 5)
        assert(NumberRange.new(2, 2).Min == 2)
        assert(not pcall(NumberRange.new, 3, 1))
        assert(not pcall(NumberRange.new, 0 / 0, 1))
        assert(tostring(range) == "1, 3")
        assert(typeof(range) == "NumberRange")

        local keypoint = NumberSequenceKeypoint.new(0.5, 2, 0.25)
        assert(keypoint.Time == 0.5 and keypoint.Value == 2 and keypoint.Envelope == 0.25)
        assert(NumberSequenceKeypoint.new(0.5, 2).Envelope == 0)
        assert(not pcall(NumberSequenceKeypoint.new, 0.5, 2, -0.1))
        assert(tostring(keypoint) == "0.5, 2, 0.25")
        assert(typeof(keypoint) == "NumberSequenceKeypoint")

        local constant = NumberSequence.new(3)
        assert(#constant.Keypoints == 2)
        assert(constant.Keypoints[1].Value == 3 and constant.Keypoints[2].Value == 3)
        assert(constant.Keypoints[1].Time == 0 and constant.Keypoints[2].Time == 1)
        local linear = NumberSequence.new(0, 1)
        assert(linear.Keypoints[1].Value == 0 and linear.Keypoints[2].Value == 1)
        local explicit = NumberSequence.new({
            NumberSequenceKeypoint.new(0, 0),
            NumberSequenceKeypoint.new(0.5, 0.5, 0.1),
            NumberSequenceKeypoint.new(1, 1),
        })
        assert(#explicit.Keypoints == 3)
        assert(near(explicit.Keypoints[2].Envelope, 0.1))
        assert(NumberSequence.new(NumberSequenceKeypoint.new(0, 0), NumberSequenceKeypoint.new(1, 1)) == linear)
        assert(not pcall(NumberSequence.new, { NumberSequenceKeypoint.new(0.1, 0), NumberSequenceKeypoint.new(1, 1) }))
        assert(not pcall(NumberSequence.new, {}))
        assert(typeof(constant) == "NumberSequence")

        local color_keypoint = ColorSequenceKeypoint.new(0.5, Color3.new(1, 0, 0))
        assert(color_keypoint.Time == 0.5)
        assert(color_keypoint.Value == Color3.new(1, 0, 0))
        assert(not pcall(ColorSequenceKeypoint.new, 0.5, Color3.new(1.5, 0, 0)))
        assert(tostring(color_keypoint) == "0.5, 1, 0, 0")
        assert(typeof(color_keypoint) == "ColorSequenceKeypoint")

        local color_constant = ColorSequence.new(Color3.new(0, 0.75, 0.75))
        assert(#color_constant.Keypoints == 2)
        assert(color_constant.Keypoints[1].Value == Color3.new(0, 0.75, 0.75))
        local color_linear = ColorSequence.new(Color3.new(0, 0, 0), Color3.new(1, 1, 1))
        assert(color_linear.Keypoints[1].Value == Color3.new(0, 0, 0))
        assert(color_linear.Keypoints[2].Value == Color3.new(1, 1, 1))
        local color_explicit = ColorSequence.new({
            ColorSequenceKeypoint.new(0, Color3.new(1, 0, 0)),
            ColorSequenceKeypoint.new(1, Color3.new(0, 0, 1)),
        })
        assert(#color_explicit.Keypoints == 2)
        assert(typeof(color_constant) == "ColorSequence")
        assert(not pcall(ColorSequence.new, { ColorSequenceKeypoint.new(0, Color3.new(1, 0, 0)) }))
        "##,
    );
}

#[test]
fn font_and_physical_properties_from_luau() {
    let lua = lua();
    run(
        &lua,
        r##"
        local font = Font.new("rbxasset://fonts/families/SourceSansPro.json", 700, "Italic")
        assert(font.Family == "rbxasset://fonts/families/SourceSansPro.json")
        assert(font.Weight == 700 and font.Style == "Italic")
        assert(Font.new("x") == Font.new("x", 400, "Normal"))
        assert(Font.new("x", "Bold", 1) == Font.new("x", 700, "Italic"))
        assert(not pcall(Font.new, "x", "NotAWeight"))
        assert(typeof(font) == "Font")
        assert(tostring(font) == "rbxasset://fonts/families/SourceSansPro.json, 700, Italic")

        local properties = PhysicalProperties.new(0.7, 0.3, 0.5, 1, 1)
        assert(near(properties.Density, 0.7))
        assert(near(properties.Friction, 0.3))
        assert(properties.Elasticity == 0.5)
        assert(properties.FrictionWeight == 1)
        assert(properties.ElasticityWeight == 1)
        assert(PhysicalProperties.new(0.7, 0.3, 0.5) == properties)
        assert(not pcall(PhysicalProperties.new, 0, 0.3, 0.5))
        assert(not pcall(PhysicalProperties.new, 0.7, 3, 0.5))
        assert(typeof(properties) == "PhysicalProperties")
        assert(tostring(properties) == "0.7, 0.3, 0.5, 1, 1")
        "##,
    );
}

#[test]
fn arithmetic_errors_are_reported() {
    let lua = lua();
    run(
        &lua,
        r##"
        local function fails(f)
            local ok, message = pcall(f)
            assert(not ok)
            return tostring(message)
        end
        assert(fails(function() return Vector3.zero + "x" end):find("Vector3") ~= nil)
        assert(fails(function() return Vector2.zero - true end):find("Vector2") ~= nil)
        assert(fails(function() return CFrame.new() * 2 end):find("CFrame") ~= nil)
        assert(fails(function() return Color3.new() / {} end):find("Color3") ~= nil)
        assert(fails(function() return UDim.new() + 1 end):find("UDim") ~= nil)
        assert(fails(function() return Vector3int16.new() + Vector2int16.new() end) ~= nil)
        assert(fails(function() return Vector3.new(1, 0, 0):Dot(Vector2.new(1, 0)) end):find("Vector3") ~= nil)
        local unit = Vector3.zero.Unit
        assert(unit.X ~= unit.X and unit.Y ~= unit.Y and unit.Z ~= unit.Z)
        "##,
    );
}

fn lua_value(lua: &Lua, source: &str) -> Value {
    lua.load(source)
        .eval::<Value>()
        .expect("evaluate Lua value")
}

#[test]
fn variants_round_trip_through_lua() {
    let lua = lua();
    let cases: Vec<(Variant, VariantType)> = vec![
        (Variant::Bool(true), VariantType::Bool),
        (Variant::Int32(-7), VariantType::Int32),
        (Variant::Int64(1 << 40), VariantType::Int64),
        (Variant::Float32(1.25), VariantType::Float32),
        (Variant::Float64(1.25), VariantType::Float64),
        (Variant::String("hello".into()), VariantType::String),
        (
            Variant::BinaryString(vec![0, 1, 255]),
            VariantType::BinaryString,
        ),
        (
            Variant::ProtectedString(rbx_variant::ProtectedString("source".into())),
            VariantType::ProtectedString,
        ),
        (
            Variant::ContentId(rbx_variant::ContentId("rbxassetid://1".into())),
            VariantType::ContentId,
        ),
        (
            Variant::SharedString(rbx_variant::SharedString::new(vec![1, 2, 3])),
            VariantType::SharedString,
        ),
        (
            Variant::Content(Content::Uri("rbxassetid://2".into())),
            VariantType::Content,
        ),
        (Variant::Enum(EnumValue(256)), VariantType::Enum),
        (
            Variant::Axes(Axes::new([rbx_math::Axis::X])),
            VariantType::Axes,
        ),
        (
            Variant::Faces(Faces::new([rbx_math::NormalId::Top])),
            VariantType::Faces,
        ),
        (
            Variant::BrickColor(BrickColor::from_number(21)),
            VariantType::BrickColor,
        ),
        (
            Variant::CFrame(CFrame::new(1.0, 2.0, 3.0)),
            VariantType::CFrame,
        ),
        (
            Variant::OptionalCFrame(Some(CFrame::IDENTITY)),
            VariantType::OptionalCFrame,
        ),
        (Variant::OptionalCFrame(None), VariantType::OptionalCFrame),
        (
            Variant::Color3(Color3::from_rgb(255.0, 128.0, 0.0)),
            VariantType::Color3,
        ),
        (
            Variant::Color3uint8(Color3uint8 {
                r: 255,
                g: 128,
                b: 0,
            }),
            VariantType::Color3uint8,
        ),
        (
            Variant::ColorSequence(ColorSequence::constant(Color3::new(0.0, 0.5, 1.0)).unwrap()),
            VariantType::ColorSequence,
        ),
        (
            Variant::NumberSequence(NumberSequence::linear(0.0, 1.0)),
            VariantType::NumberSequence,
        ),
        (
            Variant::NumberRange(NumberRange::try_new(1.0, 3.0).unwrap()),
            VariantType::NumberRange,
        ),
        (
            Variant::Font(Font {
                family: "rbxasset://fonts/families/SourceSansPro.json".into(),
                weight: 700,
                style: FontStyle::Italic,
                cached_face_id: None,
            }),
            VariantType::Font,
        ),
        (
            Variant::PhysicalProperties(Some(CustomPhysicalProperties {
                density: 0.7,
                friction: 0.3,
                elasticity: 0.5,
                friction_weight: 1.0,
                elasticity_weight: 1.0,
                acoustic_absorption: 1.0,
            })),
            VariantType::PhysicalProperties,
        ),
        (
            Variant::PhysicalProperties(None),
            VariantType::PhysicalProperties,
        ),
        (
            Variant::Ray(Ray::new(Vector3::ZERO, Vector3::X_AXIS)),
            VariantType::Ray,
        ),
        (
            Variant::Rect(Rect::new(Vector2::new(1.0, 2.0), Vector2::new(3.0, 4.0))),
            VariantType::Rect,
        ),
        (Variant::Ref(None), VariantType::Ref),
        (
            Variant::Region3(Region3::new(Vector3::ZERO, Vector3::new(4.0, 2.0, 6.0))),
            VariantType::Region3,
        ),
        (
            Variant::Region3int16(Region3int16::new(
                Vector3int16::new(0, 0, -3),
                Vector3int16::new(4, 4, 4),
            )),
            VariantType::Region3int16,
        ),
        (Variant::UDim(UDim::new(0.5, 10.0)), VariantType::UDim),
        (
            Variant::UDim2(UDim2::new(0.5, 10.0, 0.25, 20.0)),
            VariantType::UDim2,
        ),
        (
            Variant::Vector2(Vector2::new(1.0, 2.0)),
            VariantType::Vector2,
        ),
        (
            Variant::Vector2int16(Vector2int16::new(1, -2)),
            VariantType::Vector2int16,
        ),
        (
            Variant::Vector3(Vector3::new(1.0, 2.0, 3.0)),
            VariantType::Vector3,
        ),
        (
            Variant::Vector3int16(Vector3int16::new(1, -2, 3)),
            VariantType::Vector3int16,
        ),
        (
            Variant::SecurityCapabilities(rbx_variant::SecurityCapabilities(3)),
            VariantType::SecurityCapabilities,
        ),
    ];

    for (variant, expected) in cases {
        let value = variant_to_lua(&lua, &variant).expect("variant to Lua");
        let back = lua_to_variant(&value, expected).expect("Lua to variant");
        assert_eq!(back, variant, "round trip for {expected:?}");
    }
}

#[test]
fn variant_conversion_errors() {
    let lua = lua();

    assert!(matches!(
        lua_to_variant(&Value::Boolean(true), VariantType::Vector3),
        Err(super::DatatypeError::UnexpectedUserData {
            expected: "Vector3",
            ..
        })
    ));
    assert!(matches!(
        lua_to_variant(&Value::Nil, VariantType::Bool),
        Err(super::DatatypeError::UnexpectedType { .. })
    ));
    assert!(lua_to_variant(&Value::Integer(1), VariantType::Ref).is_err());
    assert!(lua_to_variant(&Value::Boolean(true), VariantType::String).is_err());

    let unique = Variant::UniqueId(rbx_variant::UniqueId::default());
    assert!(variant_to_lua(&lua, &unique).is_err());
}

#[test]
fn lua_primitive_conversions() {
    let lua = lua();
    let int = lua_value(&lua, "return 3");
    assert_eq!(
        lua_to_variant(&int, VariantType::Int32).unwrap(),
        Variant::Int32(3)
    );
    assert_eq!(
        lua_to_variant(&int, VariantType::Float32).unwrap(),
        Variant::Float32(3.0)
    );
    let float = lua_value(&lua, "return 3.75");
    assert_eq!(
        lua_to_variant(&float, VariantType::Int32).unwrap(),
        Variant::Int32(3)
    );
    // Number-to-integer conversion saturates instead of raising: a script
    // writes `math.huge` for the largest int and gets the width's maximum.
    assert_eq!(
        lua_to_variant(&Value::Number(f64::INFINITY), VariantType::Int32).unwrap(),
        Variant::Int32(i32::MAX)
    );
    assert_eq!(
        lua_to_variant(&Value::Number(f64::NEG_INFINITY), VariantType::Int32).unwrap(),
        Variant::Int32(i32::MIN)
    );
    assert_eq!(
        lua_to_variant(&Value::Number(f64::NAN), VariantType::Int32).unwrap(),
        Variant::Int32(0)
    );
    assert_eq!(
        lua_to_variant(&Value::Number(1e300), VariantType::Int32).unwrap(),
        Variant::Int32(i32::MAX)
    );
    assert_eq!(
        lua_to_variant(&Value::Number(f64::INFINITY), VariantType::Int64).unwrap(),
        Variant::Int64(i64::MAX)
    );
    let text = lua_value(&lua, r##"return "abc""##);
    assert_eq!(
        lua_to_variant(&text, VariantType::String).unwrap(),
        Variant::String("abc".into())
    );
    assert_eq!(
        lua_to_variant(&Value::Nil, VariantType::Content).unwrap(),
        Variant::Content(Content::None)
    );
    assert_eq!(
        lua_to_variant(&Value::Nil, VariantType::Ref).unwrap(),
        Variant::Ref(None)
    );
    assert_eq!(
        lua_to_variant(&Value::Nil, VariantType::OptionalCFrame).unwrap(),
        Variant::OptionalCFrame(None)
    );
}
