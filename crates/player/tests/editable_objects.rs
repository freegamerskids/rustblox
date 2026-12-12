//! Editable mesh and image behaviour, driven through `AssetService`.
//!
//! The objects are CPU representations: the tests read every edited value
//! back, check that IDs survive unrelated edits and raise after `Destroy`,
//! convert an edited mesh to a `MeshPart` and round-trip image pixels.

use player::engine::{Engine, PlaceClasses};
use rbx_dom::{Dom, Instance};
use rbx_script::ScriptContextKind;
use rbx_variant::{ProtectedString, Variant};

/// Builds a place with one server script running `source`.
fn place(source: &str) -> Dom {
    let dom = Dom::new(PlaceClasses::default());
    let server = dom
        .root()
        .get_service("ServerScriptService")
        .expect("create ServerScriptService")
        .expect("ServerScriptService is a service");
    let script: Instance = dom
        .new_instance_with_parent("Script", Some(&server))
        .expect("create Script");
    script
        .load_property("Name", Variant::String("Test".to_owned()))
        .expect("script name");
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(source.to_owned())),
        )
        .expect("script source");
    dom
}

/// Boots a fresh server engine running `source`.
fn engine(source: &str) -> Engine {
    let mut engine = Engine::new(place(source), ScriptContextKind::Server).expect("engine");
    engine.boot();
    engine
}

/// The error messages raised while the script ran.
fn errors(engine: &mut Engine) -> Vec<String> {
    engine
        .take_errors()
        .into_iter()
        .map(|record| record.message)
        .collect()
}

/// Runs `source` and asserts that it completed without raising.
fn run(source: &str) -> Vec<String> {
    let mut engine = engine(source);
    let errors = errors(&mut engine);
    assert!(errors.is_empty(), "script raised: {errors:#?}");
    engine
        .take_output()
        .into_iter()
        .map(|record| record.text)
        .collect()
}

#[test]
fn editable_mesh_edits_round_trip_and_ids_are_stable() {
    let output = run(r#"
local AssetService = game:GetService("AssetService")

local mesh = AssetService:CreateEditableMesh()
assert(mesh.FixedSize == false, "an empty mesh is resizable")

local a = mesh:AddVertex(Vector3.new(0, 0, 0))
local b = mesh:AddVertex(Vector3.new(2, 0, 0))
local c = mesh:AddVertex(Vector3.new(0, 3, 0))
assert(#mesh:GetVertices() == 3, "three vertices")
assert(mesh:GetPosition(a) == Vector3.new(0, 0, 0))
mesh:SetPosition(b, Vector3.new(4, 0, 0))
assert(mesh:GetPosition(b) == Vector3.new(4, 0, 0), "positions edit in place")
mesh:SetPosition(b, Vector3.new(2, 0, 0))

local face = mesh:AddTriangle(a, b, c)
assert(#mesh:GetFaces() == 1, "one face")
local corners = mesh:GetFaceVertices(face)
assert(#corners == 3, "a triangle has three corners")
assert(corners[1] == a and corners[2] == b and corners[3] == c, "winding is preserved")

-- Auto-assigned UVs are (0, 0) and shared per vertex across faces.
local uvs = mesh:GetFaceUVs(face)
assert(#uvs == 3, "one UV per corner")
assert(mesh:GetUV(uvs[1]) == Vector2.new(0, 0))
mesh:SetUV(uvs[2], Vector2.new(1, 0))
assert(mesh:GetUV(uvs[2]) == Vector2.new(1, 0), "UV edits round trip")

-- Replacing the face's UVs creates seams with fresh UV IDs.
local replacements = {}
for index = 1, 3 do
    replacements[index] = mesh:AddUV(Vector2.new(index / 10, 0))
end
mesh:SetFaceUVs(face, replacements)
local read_back = mesh:GetFaceUVs(face)
for index = 1, 3 do
    assert(read_back[index] == replacements[index], "UV ID assignment")
    assert(mesh:GetUV(read_back[index]) == Vector2.new(index / 10, 0))
end
assert(mesh:GetVertexFaceUV(c, face) == replacements[3])
assert(mesh:GetVertexUVs(a)[1] == replacements[1])

-- Vertex colors default to white and round trip with alpha.
local colors = mesh:GetFaceColors(face)
assert(#colors == 3)
assert(mesh:GetColor(colors[1]) == Color3.new(1, 1, 1), "default color is white")
assert(mesh:GetColorAlpha(colors[1]) == 1, "default alpha is opaque")
local red = mesh:AddColor(Color3.new(1, 0, 0), 0.25)
mesh:SetFaceColors(face, {red, red, red})
assert(mesh:GetColor(red) == Color3.new(1, 0, 0))
assert(mesh:GetColorAlpha(red) == 0.25)
mesh:SetColorAlpha(red, 0.5)
assert(mesh:GetColorAlpha(red) == 0.5)
mesh:SetColorAlpha(red, 4)
assert(mesh:GetColorAlpha(red) == 1, "alpha clamps to 1")
assert(#mesh:GetVertexColors(a) == 1 and mesh:GetVertexColors(a)[1] == red)
assert(#mesh:GetFacesWithColor(red) == 1)
assert(#mesh:GetVerticesWithColor(red) == 3)

-- Automatic normals come from the face normal; manual normals override.
local normals = mesh:GetFaceNormals(face)
assert(#normals == 3)
local automatic = mesh:GetNormal(normals[1])
assert((automatic - Vector3.new(0, 0, 1)).Magnitude < 1e-5, "automatic normal")
mesh:SetNormal(normals[1], Vector3.new(0, 1, 0))
assert(mesh:GetNormal(normals[1]) == Vector3.new(0, 1, 0))
mesh:ResetNormal(normals[1])
assert((mesh:GetNormal(normals[1]) - Vector3.new(0, 0, 1)).Magnitude < 1e-5)
assert(mesh:GetVertexFaceNormal(a, face) == normals[1])
assert(mesh:GetVertexNormals(b)[1] == normals[2])

-- Bounds and debug strings.
assert(mesh:GetSize() == Vector3.new(2, 3, 0), "bounds size")
assert(mesh:GetCenter() == Vector3.new(1, 1.5, 0), "bounds center")
assert(mesh:IdDebugString(a) == "v1")
assert(mesh:IdDebugString(face) == "f1")

-- Topology queries.
assert(#mesh:GetAdjacentVertices(a) == 2)
assert(#mesh:GetVertexFaces(a) == 1 and mesh:GetVertexFaces(a)[1] == face)
assert(mesh:FindClosestVertex(Vector3.new(10, -10, 0)) == b)
local inside = mesh:FindVerticesWithinSphere(Vector3.new(0, 0, 0), 1)
assert(#inside == 1 and inside[1] == a)
local closest_face, point, barycentric, triangle = mesh:FindClosestPointOnSurface(
    Vector3.new(0.5, 0.5, 4)
)
assert(closest_face == face)
assert(triangle[1] == a and triangle[2] == b and triangle[3] == c)
assert((point - Vector3.new(0.5, 0.5, 0)).Magnitude < 1e-5)
assert(math.abs(barycentric.X + barycentric.Y + barycentric.Z - 1) < 1e-5)
local hit_face, hit_point = mesh:RaycastLocal(Vector3.new(0.5, 0.5, 5), Vector3.new(0, 0, -1))
assert(hit_face == face)
assert((hit_point - Vector3.new(0.5, 0.5, 0)).Magnitude < 1e-5)
assert(mesh:RaycastLocal(Vector3.new(10, 10, 5), Vector3.new(0, 0, -1)) == nil)

-- Batch operations share the singular semantics.
local positions = mesh:BatchGetValues({a, b, c})
assert(#positions == 3 and positions[1] == Vector3.new(0, 0, 0))
local added = mesh:BatchAdd(Enum.MeshAttribute.Vertex, {
    Vector3.new(1, 1, 1),
    Vector3.new(2, 2, 2),
})
assert(#added == 2)
mesh:BatchSetValues(added, {Vector3.new(0, 1, 0), Vector3.new(0, 2, 0)})
assert(mesh:GetPosition(added[2]) == Vector3.new(0, 2, 0))
local batch_faces = mesh:BatchAdd(Enum.MeshAttribute.Face, {{a, b, added[1]}})
assert(#batch_faces == 1 and #mesh:GetFaceVertices(batch_faces[1]) == 3)
local batch_corners = mesh:BatchGetFaceAttributes(Enum.MeshAttribute.Vertex, {face})
assert(#batch_corners == 1 and #batch_corners[1] == 3)
local vertex_faces = mesh:BatchGetVertexAttributes(Enum.MeshAttribute.Face, {a})
assert(#vertex_faces[1] == 2, "a now touches two faces")
mesh:BatchRemove(batch_faces)
assert(#mesh:GetFaces() == 1, "batch removal")
assert(pcall(function() mesh:BatchRemove({face, face + 1}) end) == false, "invalid batch")

-- Bones, skinning and FACS poses.
local root = mesh:AddBone({Name = "Root", CFrame = CFrame.new(0, 1, 0)})
assert(mesh:GetBoneName(root) == "Root")
assert(mesh:GetBoneByName("Root") == root)
assert(mesh:GetBoneParent(root) == 0)
assert(mesh:GetBoneCFrame(root) == CFrame.new(0, 1, 0))
local child = mesh:AddBone({Name = "Child", ParentId = root})
assert(mesh:GetBoneParent(child) == root)
assert(#mesh:GetBones() == 2)
mesh:SetVertexBones(a, {root})
mesh:SetVertexBoneWeights(a, {1})
assert(#mesh:GetVertexBones(a) == 1 and mesh:GetVertexBones(a)[1] == root)
assert(mesh:GetVertexBoneWeights(a)[1] == 1)
mesh:SetBoneIsVirtual(child, true)
assert(mesh:GetBoneIsVirtual(child) == true)
mesh:SetFacsBonePose(Enum.FacsActionUnit.LeftEyeClosed, child, CFrame.new(0, 2, 0))
local facs_bones, facs_frames = mesh:GetFacsPose(Enum.FacsActionUnit.LeftEyeClosed)
assert(#facs_bones == 1 and facs_bones[1] == child)
assert(facs_frames[1] == CFrame.new(0, 2, 0))
assert(#mesh:GetFacsPoses() == 1)
local corrective = {
    Enum.FacsActionUnit.LeftEyeClosed,
    Enum.FacsActionUnit.LeftCheekPuff,
}
mesh:SetFacsCorrectivePose(corrective, {child}, {CFrame.new(0, 3, 0)})
assert(#mesh:GetFacsCorrectivePoses() == 1)
local corrective_bones, corrective_frames = mesh:GetFacsCorrectivePose(corrective)
assert(#corrective_bones == 1 and corrective_frames[1] == CFrame.new(0, 3, 0))
mesh:RemoveBone(child)
assert(#mesh:GetBones() == 1)
assert(#mesh:GetVertexBones(a) == 1)

-- A fixed-size copy accepts value edits and rejects topology changes.
local fixed = AssetService:CreateEditableMeshAsync(mesh)
assert(fixed.FixedSize == true, "async copies are fixed size by default")
assert(pcall(function() fixed:AddVertex(Vector3.new(1, 2, 3)) end) == false)
fixed:SetPosition(a, Vector3.new(1, 1, 1))
assert(fixed:GetPosition(a) == Vector3.new(1, 1, 1), "value edits work on fixed meshes")
assert(mesh:GetPosition(a) == Vector3.new(0, 0, 0), "the copy is independent")

-- Destroy releases the contents; the object and its IDs raise afterwards.
mesh:Destroy()
assert(pcall(function() return mesh:GetVertices() end) == false, "destroyed mesh raises")
assert(fixed:GetPosition(a) == Vector3.new(1, 1, 1), "the copy survives")

print("mesh-ok")
"#);
    assert_eq!(output, vec!["mesh-ok".to_owned()]);
}

#[test]
fn editable_mesh_converts_to_a_mesh_part_with_its_bounds() {
    let output = run(r#"
local AssetService = game:GetService("AssetService")
local workspace = game:GetService("Workspace")

local mesh = AssetService:CreateEditableMesh()
local a = mesh:AddVertex(Vector3.new(-1, -2, -3))
local b = mesh:AddVertex(Vector3.new(3, 4, 5))
local c = mesh:AddVertex(Vector3.new(1, 1, 1))
mesh:AddTriangle(a, b, c)

local part = AssetService:CreateMeshPartAsync(mesh)
assert(part.ClassName == "MeshPart")
assert(part.Size == Vector3.new(4, 6, 8), "the part takes the mesh bounds")
assert(part.MeshSize == Vector3.new(4, 6, 8))
part.Parent = workspace

-- Asset content still produces a part with the mesh id.
local url_part = AssetService:CreateMeshPartAsync("rbxassetid://12345")
assert(url_part.ClassName == "MeshPart")
assert(url_part.MeshId == "rbxassetid://12345")

-- An empty mesh produces a zero-size part rather than failing.
local empty = AssetService:CreateEditableMesh()
local empty_part = AssetService:CreateMeshPartAsync(empty)
assert(empty_part.Size == Vector3.new(0, 0, 0))

print("mashpart-ok")
"#);
    assert_eq!(output, vec!["mashpart-ok".to_owned()]);
}

#[test]
fn editable_image_pixels_round_trip_and_clamp() {
    let output = run(r#"
local AssetService = game:GetService("AssetService")

local image = AssetService:CreateEditableImage({Size = Vector2.new(8, 8)})
assert(typeof(image) == "EditableImage", "typeof reports the class")
assert(image.Size == Vector2.new(8, 8), "size follows the option")

-- A blank image is transparent black.
local blank = image:ReadPixelsBuffer(Vector2.new(0, 0), Vector2.new(8, 8))
assert(buffer.len(blank) == 8 * 8 * 4, "documented buffer length")
for index = 0, buffer.len(blank) - 1 do
    assert(buffer.readu8(blank, index) == 0, "blank pixel")
end

-- A 2x2 write at (1, 1) reads back byte for byte.
local payload = buffer.fromstring(string.char(
    10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160
))
image:WritePixelsBuffer(Vector2.new(1, 1), Vector2.new(2, 2), payload)
local read = image:ReadPixelsBuffer(Vector2.new(1, 1), Vector2.new(2, 2))
assert(buffer.len(read) == 16)
assert(buffer.readu8(read, 0) == 10 and buffer.readu8(read, 3) == 40)
assert(buffer.readu8(read, 12) == 130 and buffer.readu8(read, 15) == 160)
local whole = image:ReadPixelsBuffer(Vector2.new(0, 0), Vector2.new(8, 8))
assert(buffer.readu8(whole, (8 + 1) * 4) == 10, "the write landed at (1, 1)")

-- A region that leaves the canvas is clipped; no other pixel changes.
local white = buffer.fromstring(string.rep(string.char(255, 255, 255, 255), 16))
image:WritePixelsBuffer(Vector2.new(6, 6), Vector2.new(4, 4), white)
local corner = image:ReadPixelsBuffer(Vector2.new(6, 6), Vector2.new(1, 1))
assert(buffer.readu8(corner, 3) == 255, "the in-bounds pixel is written")
local untouched = image:ReadPixelsBuffer(Vector2.new(5, 5), Vector2.new(1, 1))
assert(buffer.readu8(untouched, 3) == 0, "the clipped pixel is untouched")

-- A rectangle draw with Overwrite, and transparency clamped to opaque.
image:DrawRectangle(Vector2.new(0, 0), Vector2.new(2, 2), Color3.new(0, 0, 1), 0)
local blue = image:ReadPixelsBuffer(Vector2.new(0, 0), Vector2.new(1, 1))
assert(buffer.readu8(blue, 2) == 255 and buffer.readu8(blue, 3) == 255)
image:DrawRectangle(Vector2.new(0, 0), Vector2.new(2, 2), Color3.new(0, 1, 0), 5)
local transparent = image:ReadPixelsBuffer(Vector2.new(0, 0), Vector2.new(1, 1))
assert(buffer.readu8(transparent, 3) == 0, "transparency clamps to fully transparent")
assert(pcall(function()
    image:DrawRectangle(Vector2.new(-1, 0), Vector2.new(1, 1), Color3.new(1, 1, 1), 0)
end) == false, "a rectangle outside the canvas is rejected")

-- DrawImage copies the source at the requested position.
local source = AssetService:CreateEditableImage({Size = Vector2.new(1, 1)})
source:WritePixelsBuffer(
    Vector2.new(0, 0),
    Vector2.new(1, 1),
    buffer.fromstring(string.char(1, 2, 3, 4))
)
image:DrawImage(Vector2.new(7, 7), source, Enum.ImageCombineType.Overwrite)
local copied = image:ReadPixelsBuffer(Vector2.new(7, 7), Vector2.new(1, 1))
assert(buffer.readu8(copied, 0) == 1 and buffer.readu8(copied, 3) == 4)

-- A transformed draw and the primitive rasterisers stay on the CPU.
image:DrawImageTransformed(
    Vector2.new(4, 4),
    Vector2.new(2, 2),
    0,
    source,
    {CombineType = Enum.ImageCombineType.Overwrite}
)
local scaled = image:ReadPixelsBuffer(Vector2.new(3, 3), Vector2.new(1, 1))
assert(buffer.readu8(scaled, 0) == 1)
image:DrawCircle(Vector2.new(4, 4), 2, Color3.new(1, 1, 1), 0, Enum.ImageCombineType.Overwrite)
local center = image:ReadPixelsBuffer(Vector2.new(4, 4), Vector2.new(1, 1))
assert(buffer.readu8(center, 0) == 255 and buffer.readu8(center, 3) == 255)
image:DrawLine(Vector2.new(0, 7), Vector2.new(7, 7), Color3.new(1, 1, 0), 0, Enum.ImageCombineType.Overwrite)
local line = image:ReadPixelsBuffer(Vector2.new(3, 7), Vector2.new(1, 1))
assert(buffer.readu8(line, 0) == 255 and buffer.readu8(line, 1) == 255 and buffer.readu8(line, 2) == 0)

-- A projection round trip: draw onto a textured quad, then sample it back.
local atlas = AssetService:CreateEditableImage({Size = Vector2.new(4, 4)})
local mesh = AssetService:CreateEditableMesh()
local v1 = mesh:AddVertex(Vector3.new(-1, -1, 0))
local v2 = mesh:AddVertex(Vector3.new(1, -1, 0))
local v3 = mesh:AddVertex(Vector3.new(1, 1, 0))
local v4 = mesh:AddVertex(Vector3.new(-1, 1, 0))
local face = mesh:AddFace(v1, v2, v3, v4)
mesh:SetFaceUVs(face, {
    mesh:AddUV(Vector2.new(0, 0)),
    mesh:AddUV(Vector2.new(1, 0)),
    mesh:AddUV(Vector2.new(1, 1)),
    mesh:AddUV(Vector2.new(0, 1)),
})
local projection = {
    Direction = Vector3.new(0, 0, -1),
    Position = Vector3.new(0, 0, 1),
    Size = Vector3.new(2, 2, 2),
    Up = Vector3.new(0, 1, 0),
}
local decal = AssetService:CreateEditableImage({Size = Vector2.new(2, 2)})
decal:DrawRectangle(Vector2.new(0, 0), Vector2.new(2, 2), Color3.new(1, 0, 0), 0)
atlas:DrawImageProjected(mesh, projection, {
    Decal = decal,
    ColorBlendType = Enum.ImageCombineType.Overwrite,
    FadeAngle = 90,
})
local projected = atlas:ReadPixelsBuffer(Vector2.new(0, 0), Vector2.new(1, 1))
assert(buffer.readu8(projected, 0) == 255 and buffer.readu8(projected, 1) == 0)
local sampled = AssetService:CreateEditableImage({Size = Vector2.new(4, 4)})
sampled:SampleImageProjected(mesh, atlas, projection, {FadeAngle = 180})
local sampled_pixel = sampled:ReadPixelsBuffer(Vector2.new(2, 2), Vector2.new(1, 1))
assert(buffer.readu8(sampled_pixel, 0) == 255, "projection sampling copies the atlas")

-- The documented size limit and the destroyed state.
local ok, message = pcall(function()
    return AssetService:CreateEditableImage({Size = Vector2.new(2000, 2000)})
end)
assert(not ok, "an image larger than the documented maximum is refused")
image:Destroy()
assert(pcall(function() return image:ReadPixelsBuffer(Vector2.new(0, 0), Vector2.new(1, 1)) end) == false)

print("image-ok")
"#);
    assert_eq!(output, vec!["image-ok".to_owned()]);
}

#[test]
fn editable_topology_helpers_and_copies() {
    let output = run(r#"
local AssetService = game:GetService("AssetService")

local mesh = AssetService:CreateEditableMesh()
local a = mesh:AddVertex(Vector3.new(0, 0, 0))
local b = mesh:AddVertex(Vector3.new(1, 0, 0))
local c = mesh:AddVertex(Vector3.new(1, 1, 0))
local d = mesh:AddVertex(Vector3.new(0, 1, 0))
local quad = mesh:AddFace(a, b, c, d)
assert(#mesh:GetFaceVertices(quad) == 4, "a quad face")
assert(#mesh:GetAdjacentVertices(a) == 2, "quad neighbours are edges only")
assert(#mesh:GetAdjacentFaces(quad) == 0)

-- Triangulate splits the quad, keeping the original face ID for one half.
mesh:Triangulate()
local faces = mesh:GetFaces()
assert(#faces == 2, "a quad becomes two triangles")
for _, face in ipairs(faces) do
    assert(#mesh:GetFaceVertices(face) == 3, "triangulated faces are triangles")
end
assert(#mesh:GetAdjacentFaces(faces[1]) == 1, "the halves share an edge")

-- Merging collapses coincident vertices and rewires the faces.
local duplicate = mesh:AddVertex(Vector3.new(0, 0, 0))
local extra = mesh:AddVertex(Vector3.new(-1, -1, 0))
local extra_face = mesh:AddFace(a, duplicate, extra)
local mapping = mesh:MergeVertices(0.001)
assert(mapping[duplicate] == a, "the duplicate merges into the first vertex")
assert(#mesh:GetVertices() == 5)
mesh:RemoveFace(extra_face)
local removed = mesh:RemoveUnused()
assert(#removed >= 1, "unused elements are reported")
assert(#mesh:GetVertices() == 4)
assert(pcall(function() return mesh:GetPosition(extra) end) == false, "removed IDs raise")
assert(mesh:GetPosition(a) == Vector3.new(0, 0, 0), "remaining IDs are stable")

-- Removing a face leaves its vertices until RemoveUnused runs.
mesh:RemoveFace(faces[1])
assert(#mesh:GetVertices() == 4, "vertices survive face removal")
local after = mesh:RemoveUnused()
assert(#after > 0)
assert(#mesh:GetVertices() < 4)

-- Clear drops every element.
mesh:Clear()
assert(#mesh:GetVertices() == 0 and #mesh:GetFaces() == 0, "clear empties the mesh")

-- A non-fixed copy accepts new topology.
local copy = AssetService:CreateEditableMeshAsync(mesh, {FixedSize = false})
assert(copy.FixedSize == false)
local fresh = copy:AddVertex(Vector3.new(5, 5, 5))
assert(copy:GetPosition(fresh) == Vector3.new(5, 5, 5))

-- Triangulate is documented for fixed-size meshes from CreateEditableMeshAsync.
local quads = AssetService:CreateEditableMesh()
local q1 = quads:AddVertex(Vector3.new(0, 0, 0))
local q2 = quads:AddVertex(Vector3.new(1, 0, 0))
local q3 = quads:AddVertex(Vector3.new(1, 1, 0))
local q4 = quads:AddVertex(Vector3.new(0, 1, 0))
quads:AddFace(q1, q2, q3, q4)
local fixed_quads = AssetService:CreateEditableMeshAsync(quads)
assert(fixed_quads.FixedSize == true)
fixed_quads:Triangulate()
assert(#fixed_quads:GetFaces() == 2, "fixed-size meshes can be triangulated")

-- An image copy is independent and keeps the source size.
local source = AssetService:CreateEditableImage({Size = Vector2.new(1, 1)})
source:WritePixelsBuffer(
    Vector2.new(0, 0),
    Vector2.new(1, 1),
    buffer.fromstring(string.char(9, 8, 7, 6))
)
local image_copy = AssetService:CreateEditableImageAsync(source)
assert(image_copy.Size == Vector2.new(1, 1))
local copied = image_copy:ReadPixelsBuffer(Vector2.new(0, 0), Vector2.new(1, 1))
assert(buffer.readu8(copied, 0) == 9 and buffer.readu8(copied, 3) == 6)
source:DrawRectangle(Vector2.new(0, 0), Vector2.new(1, 1), Color3.new(0, 0, 0), 0)
local untouched = image_copy:ReadPixelsBuffer(Vector2.new(0, 0), Vector2.new(1, 1))
assert(buffer.readu8(untouched, 0) == 9, "the copy is independent")
assert(pcall(function()
    return AssetService:CreateEditableImageAsync(source, {Size = Vector2.new(2, 2)})
end) == false, "async creation does not resize")

print("topology-ok")
"#);
    assert_eq!(output, vec!["topology-ok".to_owned()]);
}
