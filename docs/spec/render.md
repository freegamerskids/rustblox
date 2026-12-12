# Reference shader mapping

This document records how rustblox's renderer relates to the shader pack of the
pinned client (`0.750.0.7502041`) that the owner keeps as a git-ignored
rendering reference. It exists for two reasons:

- to say **which observable pass** each reference shader family corresponds to
  in our renderer, and where the two differ;
- to cite the reference pass behind every formula and constant we adopted.

Ground rules (from `AGENTS.md`, "Roblox shaders"):

- The pack is a reference only. No GLSL is copied, mechanically translated or
  committed, and no reference shader is loaded at runtime. Our WGSL under
  `crates/rbx-render/shaders/` is authored from `docs/spec/rendering.md` and
  this document.
- Only shader **names**, pass structure, visible formulas and numeric
  parameters are recorded here. The reference files themselves stay outside the
  repository.
- The reference is a translated/generated GLSL ES 3 extraction of the Web
  shader pack: 2390 variants over 927 distinct source bodies for 357 used
  names. Names ending in `_` are internal (`devShader`) permutations. A
  different platform build may order or name passes differently.

The rendering behaviour itself is specified in `docs/spec/rendering.md`; this
file maps it to the reference and lists the remaining gaps.

## 1. Pass inventory

| Reference shader family | Our pass | Status | Differences |
|:--|:--|:--|:--|
| `DefaultUnifiedPlasticFS`/`VS`, `DefaultUnifiedTiledFS`/`VS`, `DefaultUnifiedDetiledFS`, `DefaultUnifiedFlatOpaqueFS`, `DefaultUnifiedFlatPBROpaqueFS`, `DefaultUnifiedFlatTransparentFS`, `DefaultUnifiedFlatPBRTransparentFS` | `shaders/scene.wgsl` mesh pass (opaque and transparent draws) | Matched model | The reference computes the legacy light sum per vertex (`DefaultUnifiedPlasticVS`) and resumes PBR per fragment in the tiled variants; rustblox is per fragment throughout. Ambient cube, 3D lightmap/light-grid and prefiltered env cube are replaced by the snapshot's ambient colours and the procedural sky. The reference stores its lit output with a sqrt-encoded HDR convention; we render linear HDR targets and skip that output encode/decode round trip. |
| `DefaultUnifiedGridFS`, `DefaultUnifiedWangFS`, `DefaultUnifiedWangFallbackFS`, `DefaultUnifiedTiledDitheredFS`, `DefaultUnifiedDetiledDitheredFS`, `DefaultUnifiedTiledHideAllRepFS`, `DefaultUnifiedTiledHideDiffuseRepFS`, `DefaultUnifiedTiledEmissiveHideDiffuseRepFS`, `DefaultMaterialVariantDitheredDepthFS` | `shaders/scene.wgsl` material path, `MaterialTextures` atlases | Partial | rustblox samples the documented material maps with a single planar world-space projection per face and has no Wang-tile detiling, dithered LOD or procedural tiling permutation. The lighting model is shared with the unified shaders. |
| `DefaultModelLodFS`/`VS`, `DefaultUnifiedModelLodFS`/`VS`, `ModelLodDepthFS`/`VS`, `DefaultDepthFS`/`VS_`, `DefaultUnifiedModelLodVS`, `DefaultSurfaceAppearanceDitheredDepth*` | scene pass meshes, `shaders/shadow.wgsl` | Partial | rustblox draws each part's own mesh; there is no LOD selection or separate depth prepass, and the shadow pass uses the same geometry as the visible pass. |
| `DefaultUnifiedDetiledFS`, `DetileTransparentShadowFS_`, `ImageProcessAlphaFS` | decals in `scene.wgsl` | Partial | Decals sample their albedo through the scene shader; there is no detiling, alpha/decal post pass or transparent-shadow detiling. |
| `DefaultUnifiedSurfaceAppearanceFS`/`VS`, `DefaultUnifiedSurfaceAppearanceEditableImageFS` | `shaders/scene.wgsl` `SurfaceAppearance` path | Matched model | Same map roles; no editable-image or resample-mode permutation. |
| `DefaultUnifiedNeonFS`/`VS`, `DefaultUnifiedNeonInGuiFS`, `DefaultUnifiedNeonFFlagRenderMobileNeonHighlightFixFS` | `shaders/scene.wgsl` unlit emission path | Matched model | The reference blends the fog/environment colour by distance; we blend to `FogColor` by the same visibility and keep the emission unlit. The mobile highlight-fix permutation is not modelled. |
| `DefaultUnifiedGlassFS`, `DefaultUnifiedGlassTintFS`, `DefaultUnifiedGlassTransparentFS`, `DefaultUnifiedForcefieldFS` | `shaders/scene.wgsl` transparent and additive paths | Partial | Glass refraction and tint layers and the animated ForceField pattern are not implemented; both draw as blended surfaces. |
| `DefaultShadowFS`, `DefaultNewShadowFS_`, `DefaultShadowGeomVS_`, `DefaultShadowGeomWithUvOffsetVS_`, `ShadowEvsmClearFS`, `ShadowEvsmRemapFS`, `ShadowEvsmHBlurDFS_*`, `ShadowEvsmVBlurLFS_*`, `ShadowBlurFS`, `ShadowBlurMarkFS` | `shaders/shadow.wgsl`, `shaders/shadow_transmit.wgsl`, EVSM sampling in `scene.wgsl` and `terrain.wgsl` | Matched model | The reference stores and blurs four EVSM moments in separate passes; we accumulate positive moments over the 12-tap footprint in the shading pass. Transparent casters keep their separate transmittance target. Local-light shadow maps are not implemented. |
| `SmoothClusterFSUnified`/`VSUnified`, `SmoothClusterFS_TextureArrays`, `SmoothClusterShadowFS_`, `GrassFSUnified`, `GrassVSUnified`, `GrassHQVSWindDepth` | `shaders/terrain.wgsl` solid terrain | Partial | Each terrain vertex carries its dominant material; the shader samples the material atlas in world space and multiplies the palette colour. No 3D lightmap, grass blades or wind. The lighting, shadow and fog model match. |
| `SmoothWaterFSUnified`/`VSUnified`, `SmoothWaterFSClippedUnifiedFlow` | `shaders/terrain.wgsl` water path | Partial | Water samples two scrolling copies of the official water normal map, combines them with the analytic wave normal, and reflects the real skybox through the reference Fresnel response. Refraction and the flow-map permutation are still absent. |
| `SkyFS`/`VS`, `SkyLinearFS`, `SkyRGBEFS`, `AdvSkyFS`/`VS`, `AdvSkyLinearFS`, `AdvSkyEnvFS`, `AdvSkyRGBEFS` | `shaders/sky.wgsl`, `gpu/sky.rs`, `common.wgsl` `sky_gradient`/`procedural_sky` | Matched model | The six `Sky` faces become a `Rgba8Unorm` cubemap in WebGPU face order and are gamma-2 decoded per the reference's `(2 * colour)^2` decode. `SkyboxOrientation` rotates the sampled direction; the atmosphere adds a horizon veil and sun glare. The reference's top/bottom gradient tint is approximated by that veil, and the procedural gradient remains the fallback when faces are missing. |
| `AdvSunFS`/`VS`, `AdvStarsFS`/`VS` | `common.wgsl` sun/moon discs and star sheet, `shaders/sky.wgsl` textured sprites | Matched model | `SunTextureId`/`MoonTextureId` sprites are drawn in the tangent plane at `SunAngularSize`/`MoonAngularSize`; `StarCount` selects the density of the deterministic star sheet; `CelestialBodiesShown` hides all three. |
| `CloudsVS`, `CloudsCompFS`, `CloudsCompSingleTapFS`, `CloudsWindFS`, `CloudsWind2dFS`, `CloudsBsmFS`, `CloudsSunCoverFS`, `CloudsDistFS`, `CloudsClearToSkyColorFS` | — | Not implemented | No volumetric cloud model or cloud shadow map. |
| `ParticleCustomFS`/`VS`, `ParticleCustomVS_Soft`, `ParticleCurveFS`/`VS`, `ParticleCurveAddFS`, `ParticleCurveModulateFS`, `ParticleCurveCrazyFS`, `ParticleLightingFS`/`VS`, `TrailFS`, `TrailFSLight`, `TrailFSLightUnified`, `TrailVS`, `TrailVSLight`, `TrailVSLightUnified` | `shaders/effects.wgsl` | Partial | Our effects pass covers the billboard/ribbon geometry, layered textures, lighting influence and fog fade. The reference's `LightingAtlas` 3D grid, soft-particle depth fade and curve-driven blend modes are not modelled. |
| `ImageProcessFS`, `ImageProcessBloomFS`, `ImageProcessBlurBloomFS`, `ImageProcessAlphaFS`, `ImageProcessLQNeonFS` | `shaders/tonemap.wgsl`, `shaders/bloom.wgsl`, `post.rs` | Matched curve, partial chain | The reference applies its rational curve per channel, then a 3×3 colour matrix with per-channel offsets. We match the curve, exposure placement and sRGB encode; corrections use the display-referred formula in `rendering.md` §3.12.6 and bloom uses a bright pass plus Gaussian rather than the reference's `sqrt(Σ x²·4)` composite. |
| `FXCompositingFS`, `FXCompositingLinearFS`, `ImageProcessFXCompositionFS`, `ImageProcessBlurFXCompositionFS` | `shaders/fullscreen.wgsl`, post accumulation in `renderer.rs` | Partial | The reference composites three textures with `sqrt((4x² + 4y² + z²)·0.25)`. We add the bloom and sun-ray targets in linear radiance; no sqrt re-encoding is needed because our targets are `Rgba16Float`. |
| `Bloom1`/`Blur1FS`, `Blur3FS`, `Blur5FS`, `Blur7FS`, `DownSample4x4AvgFS`, `DownSample4x4MaxFS`, `DownSampleGjoelFS`, `DownSampleGlowTemporal8x8FS`, `FastConvolutionPS`, `FastConvDownsamplePS` | `shaders/bloom.wgsl`, `shaders/blur.wgsl` | Partial | Same separable Gaussian structure; our sigmas and tap caps are our own and no temporal glow accumulation or detiling exists. |
| `SunRays6FS`, `SunRays9FS`, `SunRays12FS`, `RadialBlur3FS`, `RadialBlur6FS`, `RadialBlur9FS`, `RadialBlur12FS` | `shaders/sun_rays.wgsl` | Partial | Radial march with depth occlusion; direction count and decay are our choices. |
| `DOFDownSample*`, `DOFResolveNearFS`, `DOFResolveFarFS`, `DOFFullscreen*CoC*`, `BokehNearCoCFS`, `BokehFarCoCFS`, `CheapBokehFS` | `shaders/blur.wgsl` depth-of-field mode | Partial | We blur by the per-pixel CoC with a separable Gaussian; no bokeh disc or near/far CoC dilation. |
| `SSAOFS`, `SSAOVS`, `SSAOCompositFS`/`VS`, `SSAOBlurXFS`, `SSAOBlurYFS`, `SSAODepthDownFS` | — | Not implemented | Ambient occlusion is fixed to `occ = 0`, `ao = 1`, so the outdoor ambient is always selected. |
| `HighlightIdsFS_`, `HighlightDispatchIdsFS_`, `HighlightPostprocessFS_`, `HighlightInPlaceFS_`, `HighlightMarkDepthFS_`, `SelectionOutlineFS`, `SelectionOutlineHoverFS`, `SelectionOutlineNegatedFS_New`, `AdornOutlineFS`, `AdornFS` | `shaders/highlight_mask.wgsl`, `highlight_dilate.wgsl`, `highlight_composite.wgsl` | Partial | Our silhouette mask, separable maximum dilation and fill/outline composite produce the documented `Highlight` behaviour. The reference's id-mask dispatch and four-tap outline shape are not reproduced; our `LineThickness` dilation is spec-defined. |
| `LightGridPointSplatFS`/`VS`, `LightGridAvgLightCountCS`, `SmoothClusterTileGenVS_`, `SmoothClusterTileGenFS_`, `SmoothClusterDepthVS`, `SmoothClusterVTFSUnified`, froxel upload passes | local lights in `scene.wgsl` | Not implemented | We loop over at most 32 snapshot lights per fragment; no light grid, froxel or tile culling. |
| `UIFS`, `UIFSAdvSDBox`, `UIFSMdrSDBox`, `UIFSRRectClip`, `ImGuiFS`, `ImGui2DFS`, `ImGui3DFS`, `UIFog*FS`, `UILitFog*` | `shaders/overlay.wgsl` (our chrome) | Not matched | The 2D overlay is rustblox's own renderer for its own UI design system; reference UI shading is out of scope. |
| World-space GUI canvases (no single reference family; reference composites UI after the scene) | `shaders/overlay.wgsl` into per-layer textures, `shaders/world_gui.wgsl` quad composite | Partial | Canvases are display-referred and depth-tested against the scene; the reference's exact world-UI depth bias and spatial lightmap are not modelled. See `docs/spec/world-gui.md`. |
| `DepthCaptureFS`, `OutputDepthFS`, `LinearizeDepthFS`, `SmoothClusterDepthFS`, `PassThroughFS`, `PassThroughClampedFS`, `PassThroughLodFS`, `SRGBToLinearFS`, `Lanczos*FS`, `TexComp*`, `ProfilerFS`/`VS`, `PerformanceOverlay*` | render targets, `fullscreen.wgsl`, mip and blit helpers | Not modelled | Utility passes; we use wgpu's blit/mip machinery and our own debug output. |

## 2. Matched passes and their evidence

Each item names the reference family, the formula we implemented and where it
lives. Numbers are the reference's parameters unless stated otherwise.

### 2.1 Display transform — `ImageProcessFS`

The reference maps each exposed linear channel with

```text
y = x * (a*x + b) / (x * (a*x + c) + d) * scale,  clamp to [0, 1]
```

with `a, b, c, d, scale` uploaded as runtime constants, then applies a 3×3
colour matrix and offsets. The curve is evaluated **per channel**, so an
overbright saturated colour desaturates towards white.

The reference applies the frame exposure in the lighting passes, where the
output is written with the inverse `sqrt` convention, so bloom and sun rays
accumulate exposed values. rustblox packs `2^ExposureCompensation` into
`FrameUniforms.camera_position.w` and multiplies it into the scene, terrain,
sky and effects radiance; the display pass then applies only the curve.

rustblox implementation: `common.wgsl` `reference_tonemap`, used by
`tonemap.wgsl` for `TonemapperPreset::Default`; `post.rs` mirrors the
whole operator (including exposure, for CPU callers) for tests. Our coefficients are `a = 2.51`, `b = 0.03`, `c = 0.59`,
`d = 0.14`, `scale = 1`, which keep the curve within a few percent of the
previous ACES approximation while staying inside the reference family.

Evidence: `post::tests::tonemap_matches_the_reference_curve_per_channel` checks
the per-channel curve at five exposures and the desaturation of an overbright
colour; `gpu::tests::neon_outshines_diffuse_and_follows_the_reference_tonemap`
renders `Neon` and checks the display pixels against the same curve at three
exposures.

Differs by: the reference's 3×3 matrix is replaced by the documented
`ColorCorrectionEffect` chain, applied to the sRGB-encoded image.

### 2.2 Fog — the `CB0[18]`/`FogParams` path of every lighting shader

All opaque, transparent, particle and water reference shaders compute

```text
visibility = clamp(exp2(scale * distance + start) - tail, 0, 1)
shaded = mix(FogColor, shaded, visibility)
```

`visibility` is 1 near the camera and 0 beyond `FogEnd`; the reference's
`tail` is one of the uploaded plane coefficients. rustblox packs the two
coefficients in `Fog::exponential_terms` (CPU) and
`FrameUniforms.fog_color.w`/`fog_params.x` (GPU). With
`scale = -4/(FogEnd - FogStart)`, `start = -scale*FogStart` and `tail = 1/16`,
the curve is exactly 1 at `FogStart` and exactly 0 at `FogEnd` after the
`1/(1 - tail)` normalisation.

Evidence: `lighting::Fog::factor` (CPU) and `common.wgsl` `fog_visibility`
(GPU) are the same formula; spec vector V7 pins the curve
(`(100, 500)` gives fog `0.533` at 200 and `0.8` at 300) and the drift test
in `spec_vectors.rs` runs it.

Differs by: nothing structural. The reference's fog is per material and
tints towards `FogColor`; particles use the same visibility to fade out rather
than tint, which we match in `effects.wgsl`.

### 2.3 Ambient and sky lighting — `AmbientColorNoIBL`, `SkyAmbientNoIBL`

The reference builds its ambient from `AmbientColorNoIBL + SkyAmbientNoIBL *
skylight` (plus an ambient cube and a lightmap on the higher tiers) and clamps
the sum to a runtime `LightConfig0.w` before multiplying by the albedo.

rustblox implementation: `scene.wgsl` and `terrain.wgsl`
`ambient_irradiance` keep the spec's indoor/outdoor split, add
`sky_irradiance(normal) * EnvironmentDiffuseScale`, and clamp at
`lighting::AMBIENT_MAXIMUM = 1`. The colour shifts are added separately.
`effects.wgsl` uses the same composition for particle lighting.

Evidence: `renders_a_lit_cube_offscreen` (ambient-only frame), the terrain and
normal-map tests, and the reference comparison screenshots in §4 (the grass
surface's ambient contribution rises with the new model).

Differs by: no ambient cube or 3D lightmap; `occ` is always 0 and `ao` always
1.

### 2.4 Diffuse and specular — `DefaultUnified*FS`

The reference's outgoing radiance is

```text
albedo * (1 - metalness) * (sum(light_radiance * n_dot_l * shadow) + ambient)
+ specular_response * sun_radiance * n_dot_l * shadow
```

with no `1/pi` on the diffuse term. The specular response is a GGX
distribution with the mobile visibility approximation:

```text
alpha = roughness^2
D = alpha^2 / (pi * (n_dot_h^2*(alpha^2 - 1) + 1)^2)
response = F * (alpha^2 + alpha^4)
         / ((n_dot_h^2*(alpha^2 - 1) + 1)^2
            * (l_dot_h*3 + 0.5) * (n_dot_v*0.75 + 0.25))
```

with `F0 = lerp(0.04, albedo, metalness)` and Schlick with `l_dot_h`.

rustblox implementation: `scene.wgsl` diffuse/ambient/specular block and
`common.wgsl` `reference_specular`, `fresnel_schlick`. Local lights and the
moon use the same response.

Evidence: `renders_a_lit_cube_offscreen`, `renders_a_normal_mapped_surface`,
`glass_and_force_field_still_render_sanely`, and the comparison screenshots.

Differs by: no per-material shininess encoded in instance colour; the
material table's roughness drives the lobe instead. The reference's Legacy
tier wraps the sun term, which we keep.

### 2.5 Environment response — `DefaultUnifiedFlatPBROpaqueFS`

The reference applies the Karis analytic environment BRDF before adding the
prefiltered probe:

```text
c = (-1, -0.0275, -0.572, 0.022)*roughness + (1, 0.0425, 1.04, -0.04)
r = min(c.x^2, exp2(-9.28 * n_dot_v)) * c.x + c.y
ab = (-1.04, 1.04)*r + (c.z, c.w)
env_brdf = (F0*ab.x + ab.y) / (ab.x + ab.y)
```

rustblox implementation: `common.wgsl` `environment_brdf`, used for
`EnvironmentSpecularScale` and the legacy `Reflectance` mix in `scene.wgsl`.
The probe is the procedural sky.

Differs by: no separate indoor/outdoor probes and no distance-driven mip
selection (the procedural sky has no mip chain).

### 2.6 Roughness map range — `DefaultUnifiedSurfaceAppearanceFS`

The reference remaps the roughness map's green channel with
`roughness = 0.089 + 0.911 * g`, so a black texel is not a perfect mirror.
`scene.wgsl` applies exactly that when the roughness map is present.

### 2.7 Shadows — `DefaultNewShadowFS_`, `ShadowEvsm*`, `ShadowBlurFS`

The reference stores exponential moments of the light-space depth, blurs them
horizontally and vertically, and reconstructs visibility with a Chebyshev
bound. rustblox's `scene.wgsl`/`terrain.wgsl` `shadow_factor` accumulates
`m = exp2(8 * depth)` and `m²` over the 12-tap footprint centred on the
fragment's shadow coordinate, then evaluates
`variance / (variance + (depth - mean)^2)` for receivers behind the mean
blocker, scaled by the transparent caster's transmittance. The exponent stands
in for the reference's `evsmPosExp` runtime global; the footprint width comes
from `ShadowSoftness` (`radius = 1 + 7*s` texels).

Evidence: `renders_a_terrain_shadow` renders a terrain plane with and without
a caster and requires the shadowed frame's total luminance to drop; the
`DefaultShadowFS`-style depth writer and the moment reconstruction are
exercised there. The demo place uses the default `Compatibility` tier, which
has no shadow maps, so its screenshots do not show shadows.

Differs by: no separate blur passes or negative moments; the reference's
per-depth bias term is simplified to a constant bias plus the normal offset.

### 2.8 Colour encoding — `DefaultUnified*FS`

The reference material shaders decode an authored colour and its colour map
with `(2 * colour)^2` (after the instance colour multiplier) and encode their
output with the inverse `sqrt` convention; the display pass then squares it
again. The net effect is that authored colours and colour maps are **gamma-2
encoded**, not linear.

rustblox implementation: `scene.wgsl` squares `draw.albedo.rgb * sampled.rgb`
before lighting, `terrain.wgsl` squares the palette colour, `effects.wgsl`
squares the particle colour and texture, and `gpu::uniforms` derives `Neon`,
`ForceField` and `CrackedLava` emission from the squared albedo. Light
colours, ambient colours and the procedural sky stay linear.

Evidence: the comparison screenshots (§4) change from a washed-out pastel
frame to saturated Neon and a deep green base; the Neon fidelity test checks
the displayed radiance against `reference_tonemap(2 * colour^2)`.

Differs by: the reference's exact encoding also divides by two inside the
stream (`(2c)^2` with `c` stored in `[0, 0.5]`). rustblox keeps `Color3` in
`[0, 1]` and decodes with `c^2`, which is the same curve on the authored
range.

### 2.9 Water — `SmoothWaterFSUnified`

The reference water reflection uses
`(clamp(0.78 - 2.5*|n_dot_v|, 0, 1) + 0.3) * WaterReflectance` and the fog
mix. `terrain.wgsl` implements that Fresnel response; the wave field remains
our analytic wave.

### 2.10 Particles — `ParticleCustomFS`, `ParticleLightingFS`

The reference multiplies particle colour and alpha by the fog visibility
(`_502`), fading out with distance instead of tinting towards the fog colour.
`effects.wgsl` does the same, and its ambient composition follows §2.3.

### 2.11 Sky and atmosphere — `SkyFS`/`SkyVS`, `AdvSkyFS`

`gpu/sky.rs` uploads the six `Sky` face images as one `Rgba8Unorm`
cubemap in WebGPU layer order (`+X, -X, +Y, -Y, +Z, -Z`). The shader
reconstructs the view direction from `inv_view_proj`, applies
`SkyboxOrientation` (degrees, `XYZ` Euler) as the inverse rotation, samples the
cube and squares the texel:

```text
sampled = texture(cube, inverse(orientation) * direction)
sky = sampled.rgb^2
```

The square is the same gamma-2 decode the reference sky fragment shader
performs before its exposure scale. `SunTextureId`/`MoonTextureId` are drawn
as tangent-plane sprites at `SunAngularSize`/`MoonAngularSize`; the tangent
basis is built from the celestial direction. Stars use the deterministic
`star_sheet` and a density threshold `1 - StarCount/45000`. When faces are
missing the procedural gradient from `rendering.md` §3.13 stands in, with the
same celestial rules. The default face references and sun/moon images are the
reflection defaults (`rbxasset://textures/sky/sky512_*.tex`,
`rbxasset://sky/sun.jpg`, `rbxasset://sky/moon.jpg`), loaded at runtime from the
content packages and never committed.

An `Atmosphere` veils the horizon by `Haze` (hardness from `Offset`) and adds
`Glare * cos(sun)^32`; the fog path is unchanged. Evidence:
`sky_cubemap_samples_the_face_for_the_view_direction` renders six solid face
colours and checks the +Z, -Z and 180°-rotated samples, and
`target/headless/materials/materials-after.png` shows the default skybox.

Differs by: no top/bottom gradient tint pass and no cloud model; the procedural
fallback's exact colours remain rustblox choices.

### 2.12 Material maps and `MaterialVariant`

Every material owns one 128×128 tile in three atlases (`material_texture.rs`):
diffuse, tangent-space normal and ORM (`R` specular tint, `G` roughness, `B`
metalness). `Material::atlas_index` selects the tile. The host builds the
512×512 atlases as before; the GPU uploads each as a 64-layer 128×128
`texture_2d_array` with per-layer mip chains, so mips cannot blend into a
neighbouring material (a packed 2D atlas bands on terrain at distance). The
shader samples the layer with the gradient of the unwrapped planar UV; a
1×1×64 white array is the pre-first-atlas stand-in. Three sources fill a tile,
in order:

1. A deterministic generated pattern, so a stock install is always textured.
2. Official `PlatformContent/pc/textures/<family>/{diffuse,normal,specular}.dds`
   maps from the user's content directory or the unpacked client packages.
3. Official asset-delivery `TexturePack` maps. The pinned client's
   `PartMaterialInfos2022` table references texture-pack assets; the binary
   strings and their `texturepack_version 2` XML payloads identify the
   colour/normal/roughness/metalness image ids. The public
   `MaximumADHD/Roblox-Materials` snapshot pairs the packs with material names
   for the classic 2022 set, and the pinned client's newer re-uploads were
   matched image-for-image. `player` requests those image assets through its
   content provider on first use and replaces each role as it loads; the
   git-ignored asset cache holds the bytes, so nothing is committed.

`MaterialService` `<Material>Name` overrides and a part's `MaterialVariant`
select a `MaterialVariant` whose `BaseMaterial` matches; its `ColorMap`,
`NormalMap`, `RoughnessMap`, `MetalnessMap`, `EmissiveMask`, `EmissiveTint`,
`EmissiveStrength` and `StudsPerTile` replace the generated tile for that part.
`Texture`/`Decal` children keep their own face UVs and are drawn after the
base surface.

Surface maps use a planar projection chosen by the dominant world normal:

```text
uv = (world.xz | world.zy | world.xy) / StudsPerTile
albedo = (Color * map.rgb)^2
```

The normal map's decoded `(x, y, z)` is rotated into world space by the same
projection basis. The ORM tile scales the sun/moon and environment specular response by
`mix(0.5, 1.5, mask.r)`, replaces the material roughness with
`clamp(0.089 + 0.911 * mask.g, 0.02, 1)` and the metalness with `mask.b`.
Gamma-2 decoding is manual for all colour maps; the GPU texture formats are
UNORM. The official roughness and metalness images are folded into the ORM
channels when they load; a missing role keeps the material baseline encoded in
the generated tile.

Evidence: `material_texture` tests check determinism, per-material coverage,
non-flat patterns and one-tile override; the ignored
`gpu_screenshots_material_terrain_and_water` checks textured grass, brick and a
reflecting water surface and writes `target/headless/materials/terrain-after.png`.

Differs by: the reference's Wang tiling, detiling and dithered LOD. The
official texture-pack set covers 35 of the 45 part materials; the remaining
materials (SmoothPlastic, Neon, ForceField, Air, Water and the newest
decorative families) keep the generated tile until their pack ids are pinned.
Terrain top faces sample the part material layer for their material index (the
documented Current Terrain grass top id is the same map); the documented
side/bottom terrain maps and the reference's height-blended top/side
projection are not loaded yet.

### 2.13 Terrain materials and water normals — `SmoothClusterFSUnified`, `SmoothWaterFSUnified`

`TerrainVertex` carries the dominant material; chunk meshing fills it from the
surface-nets vertex weights, so an edit updates the atlas tile without a
per-chunk colour table. `terrain.wgsl` samples the material diffuse and normal
tiles in world space, multiplies the gamma-2 palette colour, and applies the
same specular mask as parts. Water uses the `Water` tile as a normal map:
two copies scroll at different rates and scales, combine with the analytic
wave normal, and reflect the real skybox through the reference Fresnel term.

Evidence: `gpu_screenshots_material_terrain_and_water` writes
`target/headless/materials/terrain-after.png` and checks a green textured
grass surface, a varied brick wall and a reflecting water region;
`renders_a_terrain_shadow` keeps the shadow path green.

Differs by: no terrain texture arrays, top/side/bottom atlas slices, grass
blades, wind or screen-space water refraction.

## 3. Reference parameters adopted

| Parameter | Value | Where |
|:--|:--|:--|
| Tonemap curve | `a = 2.51`, `b = 0.03`, `c = 0.59`, `d = 0.14`, scale `1` | `common.wgsl`, `post.rs` |
| Fog tail | `1/16` of the curve range, exp2 falloff | `lighting.rs`, `common.wgsl` |
| Ambient maximum | `1.0` per channel | `lighting::AMBIENT_MAXIMUM` |
| Diffuse normalisation | none (`1 - metalness` only) | `scene.wgsl`, `terrain.wgsl` |
| Specular `F0` | `0.04` mixed to albedo by metalness | `common.wgsl` |
| Specular visibility | mobile GGX approximation | `common.wgsl` |
| Environment BRDF | Karis split-sum fit, `-9.28` exponent | `common.wgsl` |
| Roughness map remap | `0.089 + 0.911 * g` | `scene.wgsl` |
| Authored colour decode | `albedo = colour^2` (gamma-2 encoded) | `scene.wgsl`, `terrain.wgsl`, `effects.wgsl` |
| EVSM moment exponent | `8.0` | `common.wgsl` |
| Water Fresnel | `0.78 - 2.5*|n_dot_v| + 0.3`, scaled by reflectance | `terrain.wgsl` |
| Material atlas | 128-pixel tiles, 8×8 grid, half-texel inset; ORM channels | `material_texture.rs`, `common.wgsl` |
| Star sheet density | 45000 cells; threshold `1 - StarCount/45000` | `common.wgsl` |
| Sky face order | `+X, -X, +Y, -Y, +Z, -Z` | `gpu/sky.rs`, `scene.rs` `SkyFace` |
| Default sky faces | `rbxasset://textures/sky/sky512_{rt,lf,up,dn,ft,bk}.tex` | reflection defaults, loaded at runtime |

## 4. Before/after evidence

The place `target/headless/materials/materials-demo.rbxlx` is a 220×220 grass
terrain block with a slate outcrop and pond (serialised into the `Terrain`
instance), an 28×16 Brick wall and a 5×20 Slate pillar, rendered at 1280×720
with the default skybox. `materials-before.png` is the parent revision's
renderer (flat material colours, procedural sky); `materials-after.png` is the
current renderer with the generated material atlas and the default skybox.
The ignored `headless_materials_and_sky_capture` test rebuilds the after image.
The GPU test `gpu_screenshots_material_terrain_and_water` renders the terrain
and water variant to `target/headless/materials/terrain-after.png`.

Both captures and the place are build outputs under the git-ignored `target/`
directory and are never committed.

Observed differences (mean of sampled regions, sRGB bytes):

| Region | Before | After | Cause |
|:--|--:|--:|:--|
| Sky (horizon band, 600..900 × 250..320) | 210, 217, 226 | 163, 211, 220 | real `sky512` cubemap, gamma-2 decode |
| Brick wall (100..700 × 430..520) | 119, 67, 42 | 84, 47, 30 | generated brick map multiplied into the gamma-2 albedo |
| Slate pillar (1030..1180 × 320..480) | 71, 93, 104 | 54, 72, 82 | generated slate map and normal |
| Terrain (GPU capture) | flat palette colour | textured grass, brick and water | material atlas, planar world mapping, water normal flow |

The play-session capture does not show the terrain because the in-process
session's initial replication snapshot does not yet carry the `Terrain`
property blobs; the terrain path is verified through the GPU capture above and
the engine's terrain tests. That replication gap is tracked with the
session/network slice, not with the renderer.

## 5. Gaps and open questions

1. **Sky tint and clouds.** The reference's `SkyFS` also tints the faces by a
   top/bottom gradient; rustblox approximates that with the atmosphere veil.
   The reference's volumetric cloud model (`CloudsVS`/`CloudsCompFS`) is still
   unimplemented, although the default skybox face images themselves already
   contain the stock cloud layer.
2. **Colour matrix.** `ImageProcessFS` applies a 3×3 matrix plus offsets after
   the curve. We apply the public `ColorCorrectionEffect` formula in display
   space instead; the two differ for extreme saturation/contrast values.
3. **Bloom composition.** The reference composites `sqrt(Σ 4x²)` layers with
   `FXCompositingFS`; we add linear targets. Our bright pass and Gaussian
   sigmas are our own.
4. **Local-light shadows.** `ShadowEvsm*` is used for sun/moon only; local
   light shadow maps remain unimplemented.
5. **Light grid.** The reference's 3D lightmap, skylight volume, ambient cube
   and froxel/cluster culling have no counterpart yet; our ambient is a flat
   colour plus the procedural sky, and local lights are a capped list.
6. **SSAO.** The reference has an SSAO chain; we hard-code `occ = 0`.
7. **Glass, ForceField, decals and terrain detail.** Refraction, the
   ForceField pattern, detiling, terrain texture arrays and grass/wind remain
   our approximations. Official texture-pack maps load for 35 part materials;
   the rest keep the generated tile.
8. **Colour-map encoding.** We now assume colour maps are gamma-2 encoded,
   as the reference's decode implies. A place that ships linear colour maps
   would look darker than authored; the reference has the same assumption.
9. **UI.** Reference `UIFS`/`ImGui` shading is not part of our chrome by
   design; `overlay.wgsl` implements the rustblox design system.
10. **World-space GUI.** `SurfaceGui` and `BillboardGui` canvases are authored
   from `docs/spec/world-gui.md`. They rasterise through the 2D overlay into
   display-referred textures and composite after the tone curve, with a manual
   scene-depth test for non-`AlwaysOnTop` quads. The reference's world-UI pass
   has no separate named shader family we can match; its exact depth bias and
   lightmap sampling are open questions there.
11. **Session terrain replication.** The in-process join snapshot now carries
    `Terrain.SmoothGrid`, `PhysicsGrid` and `MaterialColors` directly because
    they are `NotReplicated` and the session has no specialised terrain
    channel yet. Live terrain edits after the join still need a channel.
