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
| `DefaultUnifiedGridFS`, `DefaultUnifiedWangFS`, `DefaultUnifiedWangFallbackFS`, `DefaultUnifiedTiledDitheredFS`, `DefaultUnifiedDetiledDitheredFS`, `DefaultUnifiedTiledHideAllRepFS`, `DefaultUnifiedTiledHideDiffuseRepFS`, `DefaultUnifiedTiledEmissiveHideDiffuseRepFS`, `DefaultMaterialVariantDitheredDepthFS` | `shaders/scene.wgsl` material path, `MaterialTextures` atlases | Partial | rustblox samples the documented material maps with a single planar world-space projection per face and detiles them with the reference's eight-level cell blend (§2.21). Wang-tile detiling, dithered LOD, the far-tiling cross-fade and the procedural tiling permutations are not modelled. The lighting model is shared with the unified shaders. |
| `DefaultModelLodFS`/`VS`, `DefaultUnifiedModelLodFS`/`VS`, `ModelLodDepthFS`/`VS`, `DefaultDepthFS`/`VS_`, `DefaultUnifiedModelLodVS`, `DefaultSurfaceAppearanceDitheredDepth*` | scene pass meshes, `shaders/shadow.wgsl` | Partial | rustblox draws each part's own mesh; there is no LOD selection or separate depth prepass, and the shadow pass uses the same geometry as the visible pass. |
| `DefaultUnifiedDetiledFS`, `DetileTransparentShadowFS_`, `ImageProcessAlphaFS` | decals in `scene.wgsl` | Partial | Decals sample their albedo through the scene shader. A `Texture` overlay whose `StudsPerTileU/V` make its face UVs tile detiles like the reference's detiled family (§2.21); a stretched `Decal` keeps its authored UVs. There is no alpha/decal post pass or transparent-shadow detiling. |
| `DefaultUnifiedSurfaceAppearanceFS`/`VS`, `DefaultUnifiedSurfaceAppearanceEditableImageFS` | `shaders/scene.wgsl` `SurfaceAppearance` path | Matched model | Same map roles; no editable-image or resample-mode permutation. |
| `DefaultUnifiedNeonFS`/`VS`, `DefaultUnifiedNeonInGuiFS`, `DefaultUnifiedNeonFFlagRenderMobileNeonHighlightFixFS` | `shaders/scene.wgsl` unlit emission path | Matched model | The reference blends the fog/environment colour by distance; we blend to `FogColor` by the same visibility and keep the emission unlit. The mobile highlight-fix permutation is not modelled. |
| `DefaultShadowFS`, `DefaultNewShadowFS_`, `DefaultShadowGeomVS_`, `DefaultShadowGeomWithUvOffsetVS_`, `ShadowEvsmClearFS`, `ShadowEvsmRemapFS`, `ShadowEvsmHBlurDFS_*`, `ShadowEvsmVBlurLFS_*`, `ShadowEvsmCopyFS`, `ShadowEvsmPassThrough*VS`, `ShadowBlurFS`, `ShadowBlurMark*` | `shaders/shadow.wgsl`, `shaders/shadow_transmit.wgsl`, `shaders/local_shadow_blur.wgsl`, `gpu/local_shadow.rs`, EVSM sampling in `scene.wgsl` and `terrain.wgsl` | Matched model | The reference stores and blurs four EVSM moments in an atlas; the sun keeps our in-shader 12-tap positive moments and the local lights use a dedicated two-pass `Rg16Float` moment pair. Transparent casters keep their separate sun transmittance target. Local shadow maps cover the nearest two shadow-casting point/spot lights. |
| `DefaultUnifiedGlassFS`, `DefaultUnifiedGlassTintFS`, `DefaultUnifiedGlassTransparentFS`, `DefaultUnifiedForcefieldFS` | `shaders/glass.wgsl` refraction pass, `shaders/forcefield.wgsl` additive shell | Partial | Glass refracts a copy of the resolved scene with depth-rejection probes, tint and absorption, and ForceField draws an animated hexagon pattern (§2.21). The reference reads a G-buffer instead of a resolved copy and lets the offset through when nothing is behind the surface; its hexagons and band come from the material texture, which rustblox generates. |
| `SmoothClusterFSUnified`/`VSUnified`, `SmoothClusterFS_TextureArrays`, `SmoothClusterShadowFS_` | `shaders/terrain.wgsl` solid terrain | Partial | Each terrain vertex carries its dominant material; the shader projects the material's top/side/bottom maps by the surface normal and multiplies the palette colour. No 3D lightmap, texture arrays or Wang detiling. The lighting, shadow and fog model match. |
| `GrassVSUnified`, `GrassFSUnified`, `GrassHQVSWindDepth`, `GrassVSDepth`, `GrassShadowVS_`, `GrassShadowPS_` | `grass.rs`, `shaders/grass.wgsl`, `shaders/grass_shadow.wgsl` | Partial | Blades are generated over the existing solid terrain mesh in a bounded radius, sway with the reference wind model and cast into the sun and local shadow maps. No per-cluster grass streaming, occlusion-cull test or frame-rate density scaling. See section 2.15. |
| `SmoothWaterFSUnified`/`VSUnified`, `SmoothWaterFSClippedUnifiedFlow` | `shaders/terrain.wgsl` water path | Partial | Water samples two scrolling copies of the official water normal map, combines them with the analytic wave normal, and reflects the real skybox through the reference Fresnel response. Refraction and the flow-map permutation are still absent. |
| `SkyFS`/`VS`, `SkyLinearFS`, `SkyRGBEFS`, `AdvSkyFS`/`VS`, `AdvSkyLinearFS`, `AdvSkyEnvFS`, `AdvSkyRGBEFS` | `shaders/sky.wgsl`, `gpu/sky.rs`, `gpu/uniforms.rs`, `sky_tint.rs` | Matched model | The six `Sky` faces become a `Rgba8Unorm` cubemap in WebGPU face order, are multiplied by the reference's top/bottom tint gradient, then gamma-2 decoded per the reference's `(2 * colour)^2` decode. `SkyboxOrientation` rotates both the sampled direction and the tint's height gradient; the atmosphere adds a horizon veil and sun glare. The procedural gradient remains the fallback when faces are missing. |
| `AdvSunFS`/`VS`, `AdvStarsFS`/`VS`, `StarsFS`/`VS` | `shaders/sky.wgsl` camera-facing sprites and procedural star field | Matched model | `SunTextureId`/`MoonTextureId` sprites are camera-facing tangent-plane quads at `SunAngularSize`/`MoonAngularSize` (procedural discs when no image is loaded). `StarCount` sets the expected density of a deterministic 2-pixel star field; `CelestialBodiesShown` hides all three. |
| `CloudsVS`, `CloudsCompFS`, `CloudsCompSingleTapFS`, `CloudsWindFS`, `CloudsWind2dFS`, `CloudsBsmFS`, `CloudsSunCoverFS`, `CloudsDistFS`, `CloudsClearToSkyColorFS`, `CloudsReprojectFilterFS`, `CloudsUpsampleNoHistoryFS`, `CloudsWindGenReflectionMapFS` | `shaders/clouds.wgsl`, `shaders/cloud_composite.wgsl`, `gpu/clouds.rs` | Partial | A procedural volumetric layer driven by the reflected `Clouds` properties. The reference's baked distance-field/detail/advection textures are replaced by our own noise volume; the Beer shadow map, ground sun-cover map, reflection map and temporal reprojection are not implemented. |
| `ParticleCustomFS`/`VS`, `ParticleCustomVS_Soft`, `ParticleCurveFS`/`VS`, `ParticleCurveAddFS`, `ParticleCurveModulateFS`, `ParticleCurveCrazyFS`, `ParticleLightingFS`/`VS`, `TrailFS`, `TrailFSLight`, `TrailFSLightUnified`, `TrailVS`, `TrailVSLight`, `TrailVSLightUnified` | `shaders/effects.wgsl` | Partial | Our effects pass covers the billboard/ribbon geometry, layered textures, lighting influence and fog fade. The reference's `LightingAtlas` 3D grid, soft-particle depth fade and curve-driven blend modes are not modelled. |
| `ImageProcessFS`, `ImageProcessBloomFS`, `ImageProcessBlurBloomFS`, `ImageProcessAlphaFS`, `ImageProcessLQNeonFS` | `shaders/tonemap.wgsl`, `shaders/bloom.wgsl`, `post.rs` | Matched display model | The reference applies its rational curve per channel, then one 3×3 colour matrix with per-channel offsets and a single clamp. We match the curve, exposure placement, the matrix position and the sRGB encode (section 2.14.5); `ColorCorrectionEffect` maps onto that matrix. The `ImageProcessAlphaFS` and `ImageProcessLQNeonFS` permutations are still not modelled. |
| `FXCompositingFS`, `FXCompositingLinearFS`, `ImageProcessFXCompositionFS`, `ImageProcessBlurFXCompositionFS` | `shaders/tonemap.wgsl`, `shaders/bloom.wgsl` | Matched model | The reference stores each layer as `sqrt(clamp(x·0.25))`, adds the decoded layer values, then curves. We store the bloom layer in the same encoding and decode it once in the display pass; scene and sun-ray targets stay linear `Rgba16Float`, so their 4.0 storage ceiling is not imposed (section 2.14.4). |
| `Bloom1`/`Blur1FS`, `Blur3FS`, `Blur5FS`, `Blur7FS`, `DownSample4x4AvgFS`, `DownSample4x4MaxFS`, `DownSampleGjoelFS`, `DownSampleGjoelMipFS`, `UpSampleTentFS`, `DownSampleGlowTemporal8x8FS`, `FastConvolutionPS`, `FastConvDownsamplePS` | `shaders/bloom.wgsl` | Matched bloom model | The bright pass, mip pyramid, Gaussian taps, tent upsample and stored-domain composition follow the reference (section 2.14); our four-level pyramid, per-level weight `0.5` and `Size / 3` sigma mapping are documented choices. `DownSample4x4*`, temporal glow accumulation, `FastConvolution*` and detiling are not modelled. |
| `SunRays6FS`, `SunRays9FS`, `SunRays12FS`, `RadialBlur3FS`, `RadialBlur6FS`, `RadialBlur9FS`, `RadialBlur12FS` | `shaders/sun_rays.wgsl` | Partial | Radial march with depth occlusion; direction count and decay are our choices. |
| `DOFDownSample*`, `DOFResolveNearFS`, `DOFResolveFarFS`, `DOFFullscreen*CoC*`, `BokehNearCoCFS`, `BokehFarCoCFS`, `CheapBokehFS` | `shaders/blur.wgsl` depth-of-field mode | Partial | We blur by the per-pixel CoC with a separable Gaussian; no bokeh disc or near/far CoC dilation. |
| `SSAOFS`, `SSAOVS`, `SSAOCompositFS`/`VS`, `SSAOBlurXFS`, `SSAOBlurYFS`, `SSAODepthDownFS` | `shaders/ssao_*.wgsl`, `gpu/ssao.rs` | Partial | The half-resolution minimum-depth pyramid, eight-direction pairwise kernel, separable depth-aware blur and depth-aware composite are implemented and multiply the ambient term (`§2.17`). The occlusion depth test is rustblox's plane-invariant pair mean because we have no packed geometry map; alpha-tested parts do not cast SSAO and the indoor/outdoor `occ` split is still `0`. |
| `HighlightIdsFS_`, `HighlightDispatchIdsFS_`, `HighlightPostprocessFS_`, `HighlightInPlaceFS_`, `HighlightMarkDepthFS_`, `SelectionOutlineFS`, `SelectionOutlineHoverFS`, `SelectionOutlineNegatedFS_New`, `AdornOutlineFS`, `AdornFS` | `shaders/highlight_mask.wgsl`, `highlight_dilate.wgsl`, `highlight_composite.wgsl` | Partial | Our silhouette mask, separable maximum dilation and fill/outline composite produce the documented `Highlight` behaviour. The reference's id-mask dispatch and four-tap outline shape are not reproduced; our `LineThickness` dilation is spec-defined. |
| `LightGridPointSplatFS`/`VS`, `LightGridAvgLightCountCS`, `SmoothClusterTileGenVS_`, `SmoothClusterTileGenFS_`, `SmoothClusterDepthVS`, `SmoothClusterVTFSUnified`, froxel upload passes | `light_grid.rs`, the 3D sampling in `scene.wgsl` and `terrain.wgsl`, `gpu/volumes.rs` | Partial | A CPU 4-stud light grid stores local-light fill and skylight per voxel; the shaders sample one packed RGBA16F volume at `world + normal*6`. A 16×16×16 froxel partition lists up to 256 local lights instead of the 32-light fallback cap. No GPU splat, tile-generation compute or ambient cube; the fallback path (grid disabled) is unchanged. |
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

Differs by: the reference's 3×3 matrix is the `ColorCorrectionEffect` chain,
applied after the curve and before the sRGB encode, with one clamp
(section 2.14.5); its recovered constants are rustblox's mapping of the public
formula, not the reference's own coefficients.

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

Differs by: no ambient cube or 3D lightmap; `occ` (the voxel sky-occlusion
split) is still 0, while `ao` now comes from the screen-space chain of §2.17.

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

The reference family has three stages. A depth pass (`DefaultNewShadowFS_`,
`DefaultNewShadowVS_`, `DefaultShadowGeomVS_`) writes light-space depth.
`ShadowEvsmClearFS` clears a four-channel moment target to the warp endpoints
`(exp(p), exp(2p), -exp(-n), -exp(-2n))` for the `evsmPosExp`/`evsmNegExp`
runtime globals. `ShadowEvsmHBlurDFS_*` and `ShadowEvsmVBlurLFS_*` are
separable blur variants with 1, 3, ..., 17 taps (`_1` to `_17`); the
horizontal source is the depth map and the vertical source is the moments. A
depth tap is remapped to `[-1, 1]` and warped to
`(exp(e * d), exp(e * d)^2, -exp(-e' * d), -exp(-e' * d)^2)`, weighted by the
variant's Gaussian coefficients. `ShadowEvsmRemapFS` clamps the four moments
into the range the blur accepts. `ShadowEvsmCopyFS`, the
`ShadowEvsmPassThrough*VS` pair, `ShadowBlurMarkVS/FS` and `ShadowBlurFS` pack,
copy and mark the atlas; `SmoothClusterFS_TextureArrays_HQ` reconstructs
visibility from the first two channels with a receiver-relative variance
floor and the `(p - 0.2) * 1.25` Chebyshev remap.

**Sun/moon (unchanged).** `scene.wgsl`/`terrain.wgsl` `shadow_factor`
accumulates `m = exp2(8 * depth)` and `m²` over the 12-tap footprint centred
on the fragment's shadow coordinate, then evaluates
`variance / (variance + (depth - mean)^2)` for receivers behind the mean
blocker, scaled by the transparent caster's transmittance. The exponent stands
in for the reference's `evsmPosExp` runtime global; the footprint width comes
from `ShadowSoftness` (`radius = 1 + 7*s` texels).

**Local lights.** `gpu/local_shadow.rs` allocates one texture array for up to
`MAX_LOCAL_SHADOW_LIGHTS = 2` slots, six layers per point light and one per
spot light, plus two ping-pong `Rg16Float` moment arrays. The depth pass reuses
`shadow.wgsl` with a two-sided pipeline (`local_shadow_depth`,
`local_shadow_depth_terrain`): a closed mesh's silhouette seen from an overhead
local light is a front face, so the sun pass's front-face culling would lose
the caster. `local_shadow_blur.wgsl` performs the reference chain's two
functional steps in one module: the horizontal pass reads a depth layer and
writes `(m, m²)` with `m = exp2(7 * (2d - 1))`, and the vertical pass
separates a Gaussian over the moment pair. The Gaussian radius is
`clamp(round(1 + 7 * ShadowSoftness), 1, 4)` texels. `scene.wgsl` and
`terrain.wgsl` sample the pair with `textureSampleLevel`, apply the variance
floor `(7 * 0.006 * m_receiver)^2`, the `(p - 0.2) * 1.25` remap and a
`0.02`-stud normal offset plus `0.0015` NDC depth bias, and multiply only that
light's diffuse and specular terms. Spot lights use the first layer of their
slot; point lights use all six, selected by the dominant receiver axis in the
order `+X, -X, +Y, -Y, +Z, -Z`. The reference exposes one 2D light-space
matrix per shadow pass and reconstructs one 2D projection per slot, which is
the spot layout; a point light needs all six axis directions, so each face is
an instance of that same single-matrix pass.

The local-light surface term now uses the direction from the fragment towards
the light for `n·L` and for the specular half-vector. `local_light_direction`
returns the emitter-to-receiver direction, which is what the spot cone needs;
the lighting loop negates it (and `terrain.wgsl` subtracts in the other order).
The previous shader used the emitter-to-receiver vector for `n·L`, which left
upward-facing receivers dark under an overhead light.

The SSAO openness factor scales only the flat ambient term (section 2.17);
the local and sun shadow factors scale only their own direct light. A frame
with zero ambient therefore renders identically with SSAO on or off even when
a local light casts a shadow; see
`ambient_occlusion_composes_without_touching_direct_light`.

The frame's light list carries each light's slot in `LocalLight.padding.x`;
`-1` means no slot. A light without a slot multiplies by `1.0` exactly, so a
frame with `Shadows = false`, an ineligible tier or no eligible light is
bit-identical to the pre-feature path (`local_shadows_off_is_bit_identical`,
`spot_light_without_shadows_is_bit_identical`). With local shadows on, the
sun shadow is an independent pass and still applies
(`sun_shadow_still_works_with_local_shadows_on`).

Evidence: `point_light_above_a_pole_casts_a_soft_shadow` renders a floor with
and without a shadow-casting point light above a pole and requires darkened
pixels, a strong maximum drop and partial (soft-edge) pixels;
`local_shadow_screenshots` writes `target/headless/local-shadows/point-lit.png`
and `point-shadowed.png`; `renders_a_terrain_shadow` keeps the sun path green. The
reference example reconstructs only the positive pair (`x`, `y`), which is why
the local targets are `Rg16Float`; the negative moments remain a documented
reference feature we do not need.

Differs by: no moment atlas, and therefore none of the `ShadowEvsmClearFS`,
`ShadowEvsmRemapFS`, `ShadowEvsmCopyFS` or `ShadowBlurMark*` helpers; the
horizontal blur generates moments directly from a dedicated depth layer
instead of sampling an atlas; the sun keeps its single in-shader 12-tap
approximation with no negative moments. Transparent local casters contribute an
opaque depth and there is no local transmittance target. The reference's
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
`SkyboxOrientation` (degrees, `XYZ` Euler) as the inverse rotation, enables
the top/bottom tint and samples the cube:

```text
sky_dir = inverse(orientation) * direction
tint    = mix(bottom, top, clamp(sky_dir.y, 0, 1))
sampled = texture(cube, sky_dir) * tint
sky     = sampled.rgb^2
```

`SkyVS`/`AdvSkyVS` multiply each face by
`mix(color2, color1, clamp(world_y / 1700, 0, 1))` before `SkyFS`/`AdvSkyFS`
square the texel, so the tint is applied in gamma space and the square is the
same gamma-2 decode the reference performs before its exposure scale. The
tint's height gradient uses the rotated (skybox-space) direction, so
`SkyboxOrientation` turns the gradient with the sky. The procedural gradient
from `rendering.md` §3.13 multiplies by `tint^2` and remains the fallback when
faces are missing.

The two tint colours come from the pinned client's two time-of-day colour
sequences (recovered from the `0.750.0.7502041` binary's sky-colour compute;
the sequences are keyframes in seconds). Every keyframe is interpolated
linearly; the entries marked with `B` are multiplied by `Lighting.Brightness`
(the client scales its night-ambient entries by that value), the others are
fixed:

| Clock | Top (upper sequence) | Bottom (lower sequence) |
|:--|:--|:--|
| 00:00 | `(0.20, 0.20, 0.20) B` | `(0.10, 0.10, 0.10) B` |
| 03:00 | — | `(0.20, 0.20, 0.20) B` |
| 04:00 | `(0.10, 0.10, 0.10) B` | `(0.20, 0.15, 0.28)` |
| 05:00 | `(0.07, 0.07, 0.10) + (0.10) B` | — |
| 05:30 | `(0.20, 0.15, 0.01) + (0.10) B` | `(0.40, 0.30, 0.30)` |
| 06:00 | `(0.20, 0.15, 0.01) + (0.10) B` | `(0.30, 0.20, 0.30)` |
| 06:30 | `(1, 1, 1)` | `(1, 1, 1)` |
| 17:30 | `(1, 1, 0.40) + (0.10 blue) B` | `(1, 1, 1)` |
| 18:00 | `(0.20, 0.05, 0.00) + (0.10) B` | `(0.40, 0.30, 0.20)` |
| 18:20 | `(0.10, 0.10, 0.10) B` | `(0.30, 0.20, 0.30)` |
| 20:00 | — | `(0.30, 0.20, 0.30)` |
| 21:00 | — | `(0.20, 0.20, 0.20) B` |
| 24:00 | `(0.20, 0.20, 0.20) B` | `(0.10, 0.10, 0.10) B` |

`(0.10) B` in the top column scales all three channels; the 17:30 entry
scales only blue. `sky_tint.rs` evaluates the sequences and
`gpu/uniforms.rs` packs the resulting top/bottom colours into unread `.w`
components of the frame uniforms, so the uniform layout is unchanged.

`SunTextureId`/`MoonTextureId` are drawn as camera-facing tangent-plane
sprites at `SunAngularSize`/`MoonAngularSize`; the tangent basis is built from
the camera's world right/up axes, matching the host-built billboards the
reference transforms in `AdvSunVS`. When no image is loaded the sprite is a
procedural disc, so the sun and moon appear without a content package. Stars
follow `AdvStarsFS`/`AdvStarsVS`: the reference draws two-pixel camera-facing
sprites with a per-star colour; `sky.wgsl` derives one candidate per
equal-area sphere cell, thresholds presence at
`StarCount / 512^2`, draws a one-pixel-radius disc from the direction's
screen-space derivative, and modulates it with a per-star hash brightness and
a slow twinkle. Stars fade in by `clamp(-sun.y / 0.1, 0, 1)` and rotate with
`SkyboxOrientation` because the field lives in skybox space. The reference's
star opacity is carried by its per-star vertex colour, so the twinkle has no
shader time term; our visual clock comes from the renderer's accumulated
water animation time. The default face references and sun/moon images are the
reflection defaults (`rbxasset://textures/sky/sky512_*.tex`,
`rbxasset://sky/sun.jpg`, `rbxasset://sky/moon.jpg`), loaded at runtime from
the content packages and never committed.

An `Atmosphere` veils the horizon by `Haze` (hardness from `Offset`) and adds
`Glare * cos(sun)^32`; the fog path is unchanged. Evidence:
`sky_cubemap_samples_the_face_for_the_view_direction` renders six solid face
colours and checks the +Z, -Z and 180°-rotated samples;
`gpu_sky_tint_stars_and_celestial_capture` writes
`target/headless/sky/{default,tint-*,night-star-0,night-star-3000,sun,sun-fallback,moon}.png`
and checks the three-elevation tint against `tonemap_channel(tint^2)`, the
`StarCount` 0/3000 difference, the red/blue halves of a camera-aligned sun
texture, and the procedural sun. `material-after.png` shows the default
skybox. At 05:30 the white-cubemap capture's centre pixel is
`(132, 92, 92)`, `(113, 82, 52)` and `(92, 71, 15)` at elevations 0°, 30°
and 90°; those are `tonemap(tint^2)` within two bytes per channel. The
environment-reflection path (`scene.wgsl`/`terrain.wgsl`) still samples the
untinted cube; only the visible sky pass applies the tint.

Cost at 1280x720 release: the ignored `gpu_sky_star_field_cost` benchmark
renders the full night-sky frame 60 times for `StarCount` 0 and 3000. The
measured difference is within the ±0.7 ms run-to-run variance (several runs:
-0.22 ms, -0.67 ms, +0.10 ms); the nine cell probes and the tint arithmetic
stay well inside the frame budget. The renderer's per-frame profile in the
same build keeps the steady-state render phase around 0.4-2.5 ms.

Differs by: no volumetric cloud model; the procedural fallback's exact
gradient colours remain rustblox choices.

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
The renderer binds those maps per channel: the variant's colour map replaces
the part's own `Texture`, its normal, roughness, metalness and emissive maps
fill those roles, and a role the variant leaves empty stays empty (the colour
role alone falls back to the part texture). A `SurfaceAppearance` on the same
part keeps its own maps and wins over the variant. `Texture`/`Decal` children
keep their own face UVs and are drawn after the base surface.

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
The ignored `material_variant_maps_override_the_part_texture` renders a part
that carries a neutral grey stripe texture and a red/green variant colour map:
the frame is red/green (7658 and 7408 pixels) and falls back to the grey
stripes with no variant colour map, writing
`target/headless/glass/variant-override-after.png`.

Differs by: the reference's Wang tiling, dithered LOD and far-tiling
cross-fade; detiling is implemented with the reference's eight-level cell
blend (section 2.21). The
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

Differs by: no terrain texture arrays, Wang detiling or screen-space water
refraction. The top/side/bottom projection is implemented; see section 2.16.

### 2.14 Post chain — bloom layers and the post-curve colour matrix

The reference's bloom is a fixed pyramid rather than one blur, and its display
pass ends with a colour matrix. Both were reconstructed from the pinned pack.

#### 2.14.1 Bright pass — `DownSampleGjoelFS`, `DownSampleGjoel8UVVS`

The bright pass runs at half resolution and takes nine taps of the scene on
the 2x2 downsample grid the vertex shader builds: UV offsets of
`±0.75` texels on the axes and `±0.7051227` texels on the diagonals, plus the
centre. Each tap is decoded from the sqrt encoding (`4 * x^2`), the nine are
averaged, and the **maximum channel** of the average drives the knee:

```text
peak   = max(r, g, b)
weight = max(peak - Threshold, 0) / (peak + 0.001)
bright = average * weight * Intensity
stored = sqrt(clamp(bright * 0.25, 0, 1))
```

`Threshold` is compared against the maximum channel, not a luminance: a
saturated emissive whose luminance is below `Threshold` still blooms when one
channel is above it. `0.001` is the reference's division tail, so a black
pixel produces zero rather than a NaN. The stored radiance is capped at `4`,
the value its encoded `1` decodes to.

#### 2.14.2 Mip pyramid — `DownSampleGjoelMipFS`, `UpSampleTentFS`

rustblox builds four levels: half, quarter, eighth and sixteenth resolution.
The coarser levels are the same nine-tap average with no knee, and they
average the *stored* sqrt-encoded values of the previous level
(`DownSampleGjoelMipFS` does not decode). The tent upsample (`UpSampleTentFS`)
is the separable `(1, 2, 1)^2 / 16` kernel drawn with additive blending into
the next-higher level, scaled by one runtime weight; we use `0.5` per level
and divide the bright pass by `1 + 0.5 + 0.25 + 0.125 = 1.875`, so
`Intensity` keeps its meaning as the layer's average strength.

#### 2.14.3 Blur — `Blur1FS`, `Blur3FS`, `Blur5FS`, `Blur7FS`

`BlurNFS` is an `N`-pair separable Gaussian along one axis with taps at
`1.5, 3.5, ..., 2N - 0.5` texels and weights `exp(-d^2 / (2 sigma^2))`,
normalised by `1 + 2 * sum(w)`. rustblox blurs the half-resolution bright
level with `sigma = Size / 6` (the public `Size / 3` in full-resolution
pixels) and selects `clamp(ceil(1.5 * sigma), 1, 7)` pairs, so the kernel
never exceeds `Blur7FS`.

#### 2.14.4 Composition — `FXCompositingFS`, `FXCompositingLinearFS`, `ImageProcessFXCompositionFS`, `ImageProcessBloomFS`, `ImageProcessBloomLinearFS`

`FXCompositingFS` combines three stored layers as

```text
out = sqrt(clamp((4a^2 + 4b^2 + c^2 * w^2) * 0.25, 0, 1))
```

where `a` is the scene, `b` the bloom and `c` the third layer scaled by a
runtime weight. `ImageProcessBloomFS` instead decodes the scene and bloom
layers and adds them before the curve (`4a^2 + 4b^2`), so the square root is
the storage encoding, not an extra compositing operation.

rustblox stores the scene in linear `Rgba16Float`, which makes the decode the
identity. The bloom layer is stored in the reference's sqrt encoding and
decoded once in the display pass, and the sun-ray target keeps the third
layer's linear role. The bloom layer is capped at `4.0` (its encoded `1`); the
scene and ray layers are not, because they never pass through the reference's
8-bit storage.

#### 2.14.5 Colour matrix — `ImageProcessFS`

`ImageProcessFS` decodes its input, applies the rational curve per channel,
then one 3x3 matrix with per-channel offsets, and clamps:

```text
display_linear = clamp(matrix * curve(exposed_radiance) + offset, 0, 1)
```

The matrix sees the curve's output, before the display's sRGB encode; the
dithered variants clamp explicitly after the matrix, the plain variants rely
on the render target's `[0, 1]` range. rustblox folds the whole
`ColorCorrectionEffect` chain into that matrix: the public formula's
saturation, contrast, tint and brightness phases are affine, so
`post::DisplayMatrix` composes them into three rows plus offsets and the
display pass applies them after the curve. The clamp happens once, after the
whole chain, as in the reference. A default `ColorCorrectionEffect` is exactly
the identity matrix.

**Behaviour change.** The public formula is documented on display-referred
sRGB bytes, and `ColorCorrection::apply` still mirrors that. The display pass
now applies the same affine map to the curve's *display-linear* output,
before the sRGB encode, which is where the reference puts it. `Brightness` and
`Contrast` are therefore linear-display shifts rather than sRGB-byte shifts;
for the extreme `Contrast = 0.8` capture below, a mid-tone sky pixel reads
`(0, 239, 255)` in the old position and `(0, 194, 255)` in the reference
position. Multiple corrections fold into one matrix, so intermediate clamps
between effects no longer occur.

**NaN handling.** The reference pass has no NaN guard: a non-finite tap would
propagate through the pyramid. rustblox sanitises non-finite bloom taps to
zero so one bad radiance value cannot spread, keeps the `0.001` tail, and
clamps the encoded layer to `[0, 1]` before decoding.

Evidence: `post::tests::display_matrix_reproduces_the_public_correction_formula`,
`post::tests::display_matrix_composes_in_chain_order`,
`post::tests::bloom_bright_knee_matches_the_reference_curve`,
`post::tests::tonemap_applies_the_matrix_after_the_curve`, the updated spec
vector V11 (`spec_vectors::v11_bloom_threshold`), and the GPU tests
`gpu::tests::bloom_layer_model_uses_the_reference_bright_pass` and
`gpu::tests::color_correction_matrix_matches_the_reference_position`.

### 2.15 Terrain grass and wind — `GrassVSUnified`, `GrassFSUnified`, `GrassHQVSWindDepth`, `GrassVSDepth`, `GrassShadowVS_`, `GrassShadowPS_`

The reference builds a grass blade mesh per smooth-cluster chunk (the client's
`SmoothClusterGrassEntity`/`SmoothClusterGrassTask` and its `SC Grass Geometry`/
`SC Grass Indices` buffers) and draws it in the scene, depth, sun-shadow and
local-light shadow passes. The shaders and the client strings give these observable rules:

* **Blade geometry.** The mesh is a list of blade cards, one triangle per
  blade (`gl_VertexID / 3` is the blade index in every grass vertex shader).
  `POSITION` carries the camera-relative position and `POSITION.w` the
  vertex's height on the blade; `NORMAL` packs the card normal and a
  height/AO byte. The per-draw uniform `CB1[0].w` scales the blades (the
  `GrassLength` factor) and `CB1[0].xyz` offsets the chunk.
* **Placement.** A one-stud world-XZ lattice: the shader hashes
  `floor(world.xz + 2*(wind.zw + 0.5*margin))` and interpolates the four cell
  hashes with a smoothstep. The hash displaces the blade's base along the wind
  direction by `0.4 * lengthFactor * (hash + push)`. Blades on vertical faces
  (the high bit of the packed normal, unpacked in the newer variant) get no
  lattice jitter.
* **Density and distance.** `CB1[1].w` is a per-draw hash threshold that culls
  whole blades, so the host can thin the grass for a distance band. `CB1[1].xy`
  are the fade radius and slope: the vertex shader subtracts
  `smoothstep(0, 1, 1 - (radius - |camera - vertex|) * slope) * POSITION.w`
  from the vertex height, which sinks a blade fully into the ground at the
  radius. The client's flags name the same knobs: `GrassDistanceMin`,
  `GrassDistanceMax`, `FRMMinGrassDistance`, `FRMMaxGrassDistance`,
  `RenderGrassDensityMin`, `RenderGrassDensityMax`,
  `GrassLengthLerpLowerBound`/`UpperBound` and
  `GrassMovementReducedMotionFactor`.
* **Wind.** `GrassPerFrameParams` holds `grassColor0`, `data`, `wind` and
  `height`. `wind.xy` is the horizontal wind direction and `wind.zw` an
  advancing world offset that the host integrates; `data.z` is the cell margin
  and `data.w` a constant push along the wind. There is no per-vertex bending
  in the reference: the whole blade is displaced, and the moving offset makes
  the field appear to travel.
* **Lighting.** `GrassFSUnified` multiplies the map by `grassColor0`, lights it
  with the sun, moon, ambient (including a fake AO term from the packed height
  byte) and specular `VARYING3`, then applies the shared fog. The sun term is
  `clamp((|dot(card normal, sun)| + 0.9) * 0.526, 0, 1)`: grass cards are lit
  from both sides.
* **Shadows.** `GrassShadowVS_` draws the same blade mesh into the sun map,
  applies the camera-relative offset when `shadowCameraRelative` is set and
  writes the light-space depth from `GrassShadowPS_`.

rustblox renders the blades from a CPU mesh built over the solid terrain
meshes the renderer already receives (`crates/rbx-render/src/grass.rs`), so no
terrain pass or second surface extraction is added. Observable behaviour:

| Property | Value | Note |
|:--|:--|:--|
| Blade lattice | 1-stud cells, two sub-cell positions, hashed jitter of ±0.16 studs | The reference's one-stud hash lattice |
| Blades | one triangle per blade, base width `0.18 × height`, height `GrassLength × 1 stud × 0.75..1.25` | |
| Material gate | only upward-facing (`normal.y >= 0.5`) triangles whose majority vertex material is `Grass` or `LeafyGrass` | |
| Water gate | no blade within 0.05 studs of a water surface above its base | |
| Fade radius | 40 studs horizontally, blades sink over the last 6 studs | `GRASS_RADIUS`, `GRASS_FADE_STUDS` |
| Generated radius | 48 studs horizontally, rebuilt after 4 studs of camera travel | `GRASS_GENERATION_MARGIN` |
| Density | full within 20 studs, hash-thinned to 25% at the generation radius | `GRASS_FULL_DENSITY_STUDS`, `GRASS_MIN_DENSITY` |
| Wind | `Workspace.GlobalWind` direction and speed, or the default breeze (1.2 studs/s) | `GrassWind` |
| Gust | `0.6 studs × sin(0.35 Hz × t)` added to the lattice travel | |
| Sway | `(hash field + flutter) × 0.55 studs × height × tip²` along the wind, plus a 0.18-stud lean | Bases stay planted; the reference moves whole blades |
| Shadow | blades cast into the existing sun shadow map with the same bend | |

The reference expresses the wind as a host-integrated offset; our shader
evaluates the same advancing, gusting lattice field from `time`, so a frame
that changes only the clock moves the blades. Pressing matter: the reference's
whole-blade displacement is replaced by a height-weighted bend so blades stay
attached to sloped ground.

Evidence: `grass_blades_sway_with_time_and_stay_off_other_materials` renders a
grass terrain quad at 640×360 with the wind fixed and two clock times, writes
`target/headless/grass/{blades-a,blades-b,blades-off}.png`, and checks that the
blades are visible, that the two frames differ, and that a Brick quad is
pixel-identical across the same two frames.

Differs by: no per-cluster grass streaming, no occlusion-cull test, no
frame-rate density scaling, and no `GrassMovementReducedMotionFactor` input.

### 2.16 Terrain top/side/bottom projection — `SmoothClusterFSUnified`, `SmoothClusterFS_TextureArrays`

The reference's terrain shader samples its albedo and specular atlases three
times per fragment. The per-vertex projection axis is one-hot encoded in a
packed coordinate (`|value| mod 4` selects top, side or bottom) and blends
across a triangle, each material has its own UV basis (`CB2`) and atlas page,
and the map is sampled as `(fract(uv) * tile + page)`. The vertex data also
carries up to three materials per vertex. The pinned client's
`PlatformContent/pc/terrain/materials.json` describes every terrain material:

| Material | Top `tiling` | Side `tiling` | Bottom `tiling` | Top `blend` | Side `blend` | Bottom `blend` |
|:--|--:|--:|--:|:--|:--|:--|
| Grass | 0.25 | 0.2 | 0.45 | 0.0829, 1, 0.435 | 0.067, 0.933, 0.1998 | 0.05, 1.3329, 0.5399 |
| LeafyGrass | 0.25 | 0.25 | — | 0.017, 0.767, 0.2898 | 0.133, 0.75, 0.1902 | — |
| Sand | 0.25 | 0.25 | — | 0.017, 1.0499, 0.3552 | 0.1668, 0.9829, 0.3947 | — |
| Concrete | 0.5 | 0.4 | — | -0.05, 1, 0.0552 | -0.05, 0.9498, 0.1602 | — |
| Sandstone | 0.5 | 0.2998 | 0.45 | 0.067, 1.2, 0.2849 | 0.05, 0.6169, 0.225 | -0.0829, 1.1, 0.4199 |
| Glacier | 0.23 | 0.2 | 0.23 | 0.2669, 0.967, 0.3552 | 0.1168, 0.833, 0.165 | 0.4499, 1.1, 0.3197 |
| Asphalt | 0.25 | 0.2 | — | 0.3, 1.0326, 0.24 | -0.017, 0.967, 0.1096 | — |
| Cobblestone | 0.23 | 0.2 | — | 0.133, 1.167, 0.2597 | -0.1, 0.5669, 0.1998 | — |
| Ice | 0.25 | 0.25 | — | — | — | — |
| Salt | 0.23 | 0.2 | — | 0.1668, 1, 0.3251 | -0.067, 0.9168, 0.2597 | — |
| Limestone | 0.25 | 0.25 | — | 0.1668, 0.9168, 0.3498 | 0, 0.967, 0.135 | — |
| Pavement | 0.46 | 0.46 | — | 0.2169, 0.9829, 0.12 | -0.133, 1.067, 0.1152 | — |

(`tiling` is UV units per stud; `blend` is `min, max, scale`. The remaining
terrain materials use a single `texture` entry with cube mapping.)

rustblox keeps one diffuse atlas and adds optional side and bottom atlases
with the same 8×8 tile grid (`TerrainDetailMaps`). A side or bottom atlas that
has not loaded is replaced by the diffuse atlas at binding time, so a stock
install projects the same tile three ways and the projection is still visible
on slopes. The shader:

```text
weights = normalize( (max(n.y, 0), 1 - |n.y|, max(-n.y, 0))
                     * mix(1, luminance(axis sample), 0.35) )
uv_top   = world.xz / studs
uv_side  = (world.zy | world.xy) / (studs * 1.25)
uv_bottom = world.xz / (studs * 0.556)
```

The side plane is the dominant vertical plane. The top map is the material's
diffuse tile; side and bottom maps load from the content directory as
`textures/terrain/<material>_<top|side|bottom>.dds` when present. `1.25` and
`0.556` are the manifest's common side/top and bottom/top `tiling` ratios
(Grass, Concrete, Asphalt, Cobblestone and Salt use exactly them; Sand,
LeafyGrass, Limestone, Pavement and Ice use 1.0). The height bias uses each
projection's luminance at 0.35 strength; how the reference uses `blend.min`,
`max` and `scale` is an open question (section 5), and the per-material tiling
ratios are aggregated to two constants.

Evidence: `terrain_side_map_colours_a_slope` renders a 45° Grass slope with
the procedural atlases, then again with a red side map installed through
`MaterialTextures::set_terrain_tile`, and checks that the slope's red channel
rises while green falls (more than 500 pixels change). It writes
`target/headless/terrain-detail/{plain,side}.png`.

Differs by: no texture arrays, per-vertex material blending, Wang detiling or
per-material tiling ratios.

### 2.17 Ambient occlusion — `SSAOFS`, `SSAOVS`, `SSAODepthDownFS`, `SSAOBlurXFS`, `SSAOBlurYFS`, `SSAOCompositFS`/`VS`

The reference builds a depth/geometry map for the visible opaque scene, runs
a half-resolution occlusion chain over a downsampled depth pyramid, blurs it
separably and composites it back at full resolution; the lighting pass
multiplies its ambient term by the result. The pack defines no `SASSAO`,
`ThinSSAO` or `HBSSAO` names; these seven shaders are the whole family.
rustblox reproduces that structure (`gpu/ssao.rs`, `shaders/ssao_*.wgsl`): a
depth-only prepass of the opaque parts and solid terrain, a
half-resolution minimum-depth downsample plus two minimum mip levels, the
occlusion kernel, a horizontal and vertical blur, and a full-resolution
composite. The chain runs only when the resolved tier is `Future`
(`AmbientOcclusion::enabled` in `quality.rs`); a host can override the public
`ResolvedQuality::ambient_occlusion` fields, and an `AmbientOcclusionIntensity`
of zero skips it.

Parameters adopted from the reference, in its normalised depth units
(`view_depth / 500`, sky `1.0`, geometry clamped to `0.998`):

| Reference | Adopted |
|:--|:--|
| `SSAODepthDownFS`: minimum of four depth taps around the destination texel | minimum of the 2×2 full-resolution footprint into the half-resolution level |
| `SSAOFS`: eight directions at 45° steps, two opposite taps per ring, rings at `0.1..0.8` of the radius, per-pixel rotation | same directions, ring fractions and pair structure; the rotation comes from a deterministic 4×4-pixel hash instead of a random map |
| `SSAOFS`: radius `SSAOParams.xy * (0.004 / depth)`, clamped to `10..100` texels | `radius_studs / (2 * tan_half_fov * 500 * depth)` per axis (orthographic: `radius / (2 * half_extent)`), clamped to `10..100` texels; default `radius_studs = 2.0` |
| `SSAOFS`: depth LOD `log2(0.1 * radius_texels) - 2` on the depth texture | same formula on the three-level pyramid, clamped to the available levels |
| `SSAOFS`: depth score `125 / sqrt(1 - r²)` (saturating at `0.004 * sqrt(1 - r²)`, i.e. `2 * sqrt(1 - r²)` studs) | same tolerance; the pair's mean depth is compared with the centre instead of the reference's per-tap score |
| `SSAOFS`: sky when `depth > 0.99` | same |
| `SSAOBlurXFS`/`YFS`: seven taps, weight `exp(-2 i² / 9)`, depth gate `clamp(depth * 0.064, 0.00008, 0.008)` | same |
| `SSAOCompositFS`: centre plus four neighbours two half-resolution texels out, match `0.0008`, centre disagreement `0.00004`, sky open | same, with the geometry depth read from the prepass |
| `AmbientOcclusionIntensity` scales the ambient | `ambient_colour * intensity * openness`, applied before the sky-irradiance add and the `1` clamp of `rendering.md` §3.8.2 |

The reference's depth score also gates each ring by the nearer tap, which
relies on its packed geometry map carrying a mask (`geom.y` in
`SSAOCompositFS`) to suppress grazing-angle darkening. rustblox has no packed
G-buffer, so the depth test uses the mean of the two opposite taps: on any
plane the pair averages back to the centre depth (linear view depth is convex
away from the camera, so the mean is never nearer), and only a pair whose
mean lies in front of the centre counts. This keeps the reference's kernel,
radius projection, depth tolerance, blur and composite while leaving a flat
plane exactly open. Direct lighting is untouched; only the ambient term is
attenuated.

Evidence: `ssao_darkens_contacts_and_disabled_is_bit_identical` renders two
boxes on a floor block at 640×360 and 1280×720. The floor darkens at the box
contact (mean sRGB luminance `148.2 → 102.6` at 640×360), the flat floor away
from the boxes keeps its exact luminance, and a camera-facing box face is
unchanged within one byte. With `enabled = false` the frame's FNV-1a hash
equals the renderer's without the chain (`0x2455_cbe1_9425_ad74` at 640×360,
`0x4fff_498b_2f9c_8907` at 1280×720): a disabled frame binds a 1×1 white
texture, so the shader's ambient multiply is exactly `ambient * 1.0`, and no
SSAO pass runs. Those hashes are the pre-SSAO image including the material
detiling of section 2.21, which changed the acceptance scene's material
tiles.

Differs by: no packed geometry/normal map, so the grazing-angle mask is
replaced by the pair-mean test; alpha-tested parts are excluded from the
depth prepass and cast no SSAO; `occ` (the voxel sky-occlusion split) remains
`0`.

### 2.18 Volumetric clouds — the `Clouds*` family

A `Clouds` instance describes a cloud layer above the sky. **It renders only
when parented under `Terrain`** ("while you can place this object anywhere for
organization or replication purposes, clouds only render if you parent the
object under the `Terrain` class", Dynamic Clouds guide, read 2026-12-12); a
`Clouds` elsewhere in the tree is inert and we draw nothing for it. The pinned
reflection dump (`Full-API-Dump.json`, tracker commit `4b5c98b9`) declares four
members:

| Member | Type | Default | Meaning |
|:--|:--|:--|:--|
| `Color` | `Color3` | `1, 1, 1` | cloud tint |
| `Cover` | `float` | `0.5` | coverage threshold, documented range `[0, 1]` |
| `Density` | `float` | `0.7` | extinction scale, documented range `[0, 1]` |
| `Enabled` | `bool` | `true` | whether the layer draws |

Public documentation and some API revisions call the second member `Coverage`; the
pinned dump calls it `Cover`, and the integration accepts both spellings.
Newer clients also expose a wind/offset control; `Workspace.GlobalWind`
(already replicated for particles) advects the layer, and a `Clouds.Offset`
is read when the reflection database has one.

**Reference pass chain.** The layer is a sky-dome effect, not world geometry:

1. `CloudsDistFS` / `CloudsDist2dFS` intersect each view ray with two
   concentric spheres. The camera position is scaled by `0.00028` (`1/3571.43`)
   before the intersection, and the spheres are centred `971` scaled units
   above the camera with radii `sqrt(946729) = 973` and
   `sqrt(951600.25) = 975.5`. The output stores the entry distance in one
   channel (scaled by `0.002`) and `1/7` in the other; `CloudsDist2dFS` uses
   the wider radii `sqrt(948676) = 974` and `sqrt(953552.25) = 976.5` and
   bends the ray's `y` component. The 2D variant is the low-quality path.
2. `CloudsBsmFS` bakes a Beer shadow map from the sun: 13 steps up and 13
   down through the layer, sampling the same distance field, and writes
   `(1 - 0.5·depthFirst, averageDensity, 1 - 0.5·depthLast, lastHitDepth)`.
   Its coverage threshold is `1.04 · Cover`.
3. `CloudsWindFS` ray-marches the layer. The step count is the quality
   uniform (`CB5[2].z`, 10 to 46 in the variants we inspected). Every step
   samples a 3D distance-field texture with the coordinate scaled
   `(1/32, 1, 1/32)`, a 3D detail texture at two frequencies, and a 2D
   advection texture scrolled by the wind uniform. A blue-noise texel jitters
   the ray start. Per step the extinction is
   `Density · 50 · (Cover − field) / steps` (the density uniform is ramped by
   camera altitude), transmittance accumulates as `exp(-extinction)`, and the
   in-scattered radiance accumulates with the usual
   `(1 − exp(−extinction)) · transmittance` weight. A 48-entry phase table
   indexed by `(0.5 + 0.5·dot(sun, view))·46.5` modulates the sun term, whose
   components are a broad `0.29·exp2(−23.7·shadow)`, a sharp forward lobe
   `0.169 · smoothstep(0, 1.5, |sun·view|) · exp2(−659.5·shadow)`, a
   density-dependent silver lining with `exp2(−10·shadow)`, plus a
   height/ambient term and a final forward-scatter glow. `shadow` is the
   Beer-shadow-map depth term. The output is the premultiplied in-scatter and
   coverage `1 − transmittance`, encoded with the reference's sqrt-HDR
   convention.
4. `CloudsSunCoverFS` turns the shadow map into a ground/global sun cover
   value with 25 taps around the sun direction and
   `max(0, 1 − strength · mean²)`.
5. `CloudsCompFS` composites the (half-resolution) cloud target with a 3×3
   tent (weights `4/2/1`, total 16), decodes `sqrt(clamp(rgb · exposure))`,
   squares the alpha, discards coverage `≤ 0.12`, discards view directions
   with `y < −0.01`, and writes `gl_FragDepth = 0.5`. `CloudsCompSingleTapFS`
   is the one-tap variant. `CloudsClearToSkyColorFS` clears the target to the
   sky colour so samples outside the marched region do not darken it.
6. `CloudsReprojectFilterFS` accumulates up to 7 frames of history, rejecting
   reprojections whose distance changes by more than `0.001` or whose colour
   sum changes by more than `0.153`; `CloudsUpsampleNoHistoryFS` is the
   no-history tent path with a distance fade at `(dist·500 − 227.45)/0.0976`.
   `CloudsWindGenReflectionMapFS` writes the low-resolution cloud map used for
   reflections.

**Our implementation.** `shaders/clouds.wgsl` marches one cloud layer at half
render resolution and `shaders/cloud_composite.wgsl` tent-filters it into the
scene, the same resolution split as the reference chain. The field is our own
deterministic 64³ `Rgba8Unorm` value noise volume (`gpu/clouds.rs`): `R` is a
domain-warped billow field with two warps at different scales, `G` and `B` are
baked detail octaves, and `A` is a two-cell weather field. Cloud coordinates
are the perspective projection of a layer at `1200` studs with a `300`-stud
slab, one noise repeat per `4400` studs, advected by `Workspace.GlobalWind` and
the run clock. A long-period warp and a two-sine drift, both functions of the
view direction rather than the volume, bend and thin the field so the wrapped
volume does not read as one repeated tile.

Density is coverage erosion, not a mask:

```text
field    = R + 0.95·(0.58·(G − 0.5) + 0.36·(B − 0.5)) + 0.33·(G2 − 0.5)
coverT   = clamp(Cover · mix(0.74, 1.20, drift) + 0.20·(A − 0.5), 0, 1)
density  = clamp((coverT − field) / w, 0, 1) · Density · profile(height)
w        = 0.055 + 0.110·coverT
```

`G2` is the same volume sampled at `2.35×` scale, the reference's second detail
frequency. The finite threshold width and the two detail fields feather the
silhouette; a `smoothstep` window rounds the slab's top and bottom. `drift` is
a low-frequency pair of view-direction sines so one part of the sky is broken
and another nearly overcast, which breaks the remaining tile pattern.

30 steps accumulate the same Beer–Lambert integrals as the reference; the
extinction per fully covered column is `44`. Each step reads the volume once
and the fine octave once; only inside cloud it takes a second sunward sample.
The sunward margin difference drives a facing term, and the sunward density
above the sample drives self-shadow:

```text
facing    = clamp(0.5 + 3.4·(margin − margin_sun), 0, 1)
shadow    = 0.90·(1 − facing) + 1.70·margin_sun⁺·(1 − height) / max(sun.y, 0.12)
sun_light = exp(−1.55·shadow) · (0.42 + 0.58·smoothstep(0, 0.85, height))
phase     = 0.55 + 1.45·max(mu,0)^5 + 0.12·max(−mu,0)^3
          + 0.55·max(mu,0)^3·(1 − density)
```

Direct light uses `sun_radiance`, which is warm near the horizon; ambient is
the surface ambient selection with a cool `(0.72, 0.84, 1.05)` tint, occluded
by the cloud above it. Lit surfaces are warm and shadowed surfaces cool, and
the phase's forward lobe and thin-rim term add the sun-side scatter and silver
lining. The layer fades with view elevation:
`horizon = smoothstep(0.012, fade_end, direction.y)` with
`fade_end = 0.16 + 0.16·(drift − 0.5) + noise`, where the noise term is taken
from the first march sample. The composite blends both radiance and coverage
into the sky radiance over `0.03 .. fade_end + 0.10`, so the bottom of the
layer dissolves along cloud clusters instead of ending on one elevation line.

Placement is exact and depth-free: the cloud target is filled before the scene
pass, and the composite draws inside the scene pass immediately after the sky
and before every opaque, decal, transparent and terrain draw. Clouds are the
layer at infinity, so every piece of geometry covers them; they never read or
write the depth buffer and cannot darken or tint a surface. With no `Clouds`
instance, or with `Enabled = false`, both passes are skipped and the frame is
bit-identical to the pre-cloud renderer. `Cover = 0` and `Density = 0` also
produce a bit-identical clear sky.

Evidence: `gpu_screenshots_clouds` writes `target/headless/clouds/{clear,
default,high,disabled,geometry-clear,geometry-clouds}.png` at 1280×720 and
checks: disabled equals clear bit for bit; Cover = 0 and Density = 0 equal
clear; a repeated frame is identical; `Color` tints the layer; high cover
covers more pixels than the default; every pixel covered by a wall is identical
with and without clouds; and rays below the horizon stay cloudless. The
deterministic volume and the half-resolution target are checked by
`gpu::clouds` and `gpu::shaders` tests. Repeated release `gpu_cloud_pass_cost`
runs at 1280×720 on the development RTX 3080 measured the cloud pass delta at
0.02–0.16 ms (median 0.09 ms over twelve runs while the development desktop
also used the GPU). That is well inside the 7 ms steady-state budget, so temporal
reprojection stays out: the single-frame result passes the visual and property
checks at a cost that does not justify a history buffer or its ghosting.

Acceptance captures of `/tmp/showcase.rbxlx` (Cover 0.6, Density 0.7) are
`target/headless/clouds/showcase-16.6.png`, `showcase-low-17.8.png` and
`showcase-noon-12.0.png`; `target/headless/clouds/comparison.png` places the
first beside the clearest cloud reference, `rbx-reference/114-ingame-default.png`,
`before-after.png` pairs the landed layer with the result, and
`detail-16.6.png` is a 2× crop of the final sky. `showcase-as-loaded.png`
is the exact place as shipped, which uses the client's default clock.
The client replica does not receive `Lighting.ClockTime` — the reflection dump
marks it `NotReplicated` and replication has no `TimeOfDay` path — so the
capture copies force the requested clock from a `LocalScript`; the cloud pass
itself only consumes the resolved lighting snapshot.

Differs by: no baked distance field, detail, advection or blue-noise textures;
no Beer shadow map, ground `CloudsSunCover` map or reflection map; no temporal
reprojection (single frame, half resolution plus the tent). The self-shadow is
a local two-tap approximation, so it can miss shadow cast by a cloud cell more
than one sample away. The horizon treatment is an elevation fade into the sky,
not the reference's distance-prefiltered environment. The reference's sqrt-HDR
target is unnecessary because our scene target is linear `Rgba16Float`.
Particle, grass and surface shading do not yet read cloud shadows, so the layer
does not darken the world below it.

### 2.20 Light grid, skylight and froxel clusters — `LightGridPointSplatFS`/`VS`, `SmoothClusterFSUnified`, `AdornObjectFS`, `SmoothClusterTileGen*`

**What the reference does (confidence labelled).**

- Each lighting vertex samples two 3D volumes: `LightMapTexture` (local-light
  radiance) and `LightGridSkylightTexture` (sky visibility). The sampling
  coordinate is `VARYING4.yzx`, computed in the VS as
  `((world_position + normal * 6.0).yxz * gridScale) + gridBias`, so the
  volume is world-space, sampled six studs along the surface normal, with the
  shader's volume axes ordered `x, z, y` in texture space. *High confidence:*
  the arithmetic is visible in `SmoothClusterVSUnified` and `AdornObjectVS`.
- An out-of-volume coordinate is detected with
  `step(boundsMax, abs(coordinate - boundsMin))`; the shader then substitutes
  lightmap `0` and skylight `1`. *High confidence:*
  `SmoothClusterFSUnified` and `AdornObjectFS` show both branches inline.
- The light map contribution is `rgb * (a * 120.0)`; the skylight `x` channel
  scales the sky ambient in `min(AmbientColorNoIBL + SkyAmbientNoIBL * sky,
  LightConfigMax)`, and `y` multiplies the sun/sky shadow term.
  *High confidence* for the composition and the `120` decode
  (`AdornObjectFS`); the exact range of `LightMapTexture`'s alpha is not
  observable.
- `LightGridPointSplatVS` transforms a point primitive into one of 16 NDC
  tiles (`CB2[16]`) and `LightGridPointSplatFS` writes the vertex colour at
  one-pixel size, which reads as a splat into a 16-slice volume atlas.
  *Medium confidence* for the 16-slice layout; **low confidence** for the
  volume resolution, the world extent and the splat kernel. The extracted
  pack has no CPU or compute source, and `LightGridAvgLightCountCS` appears in
  the index only as a name.
- `FroxelTransform` is a `Globals` member, and `SmoothClusterTileGenVS_` /
  `SmoothClusterTileGenFS_` / `SmoothClusterDepthVS` / `SmoothClusterVTFSUnified`
  appear in the index, so the reference culls local lights through a froxel or
  tiled list. **Low confidence** on tile counts, depth distribution and list
  encoding: those pass bodies are not in the shader pack.

**rustblox implementation (`light_grid.rs`, `gpu/volumes.rs`, the 3D sample in
`scene.wgsl` and `terrain.wgsl`).** The reference parameters that are not
observable are replaced by these canonical rustblox choices:

| Parameter | Value | Rationale |
|:--|:--|:--|
| Voxel size | 4 studs | matches the `Voxel` tier's 4×4×4-stud map |
| Grid extent | 160 studs per axis, 40 cells maximum | bounds the CPU build; a window around the camera re-centres a larger scene |
| Skylight sweep | 6 axis directions, strongest-axis combine | coarse hemisphere sampling; a mean would hide a single window |
| Skylight diffusion | 3 seven-tap passes through empty cells | turns the window column into a room gradient |
| Grid sample offset | 6 studs along the normal | same offset as the reference shaders |
| Indirect gain | 0.5 | rustblox shades local lights per pixel already; the grid adds the directionless bounce |
| Packed volume | `Rgba16Float`, `rgb` = light map, `a` = skylight | one texture instead of the reference's two |
| Froxel partition | 16×16 screen tiles × 16 radial slices | 16 matches the splat atlas slice count; tiles are square-ish at 16:9 |
| Froxel depth | radial, `near = 0.1`, `far = 512` studs | four times the longest light reach |
| Froxel list | 64 lights per cell, 65 536 indices, 256 snapshot lights | removes the 32-light fallback cap where lights are dense |
| Splat budget | 1 000 000 cell visits, nearest light first | bounds many long-range lights; the rest still shade through the froxel list |

The light grid is rebuilt on the CPU each frame from the sorted scene bounds,
solid part and terrain bounds and the enabled lights. A cell stores the sum of
`LocalLight::contribution` radiance over the enabled lights (one
`SurfaceLight` sample per cell), and the six-direction sky visibility. The
splat visits lights nearest the camera first and stops after a million cell
visits, which bounds a place with many long-range lights; omitted lights keep
their direct per-pixel shading. The
skylight scalar multiplies only the outdoor ambient and the sky-diffuse term;
the indoor `Ambient` is untouched, matching
`AmbientColorNoIBL + SkyAmbientNoIBL * skylight`.

The fragment shader selects a froxel from `@builtin(position)` (screen tile)
and the radial distance to the camera, then walks that froxel's index list.
The library default is off so a bare `FrameInput` keeps the fallback; the
player enables the grid for `Voxel` and higher tiers, and
`RUSTBLOX_LIGHT_GRID=0` forces the fallback for comparison.
Every frame uploads a bigger light buffer (256 entries) only when the feature
is enabled; with the grid disabled the uniform flag is `0`, the shader takes
the old `min(light_count, 32)` loop and the old outdoor/indoor ambient
expression, and the CPU snapshot keeps the quality-capped list, so the render
is unchanged.

Evidence: `light_grid` unit tests cover the colour splat, the window gradient,
open-air skylight, the out-of-bounds fallback, froxel membership for nine
lights and the tile/slice index; the ignored GPU tests
`light_grid_bleeds_a_coloured_light_onto_ceiling`,
`light_grid_makes_the_window_wall_brighter` and
`froxel_clusters_draw_the_ninth_light` write
`target/headless/lightgrid/{coloured-room,window-wall,ninth-light}.png` and
assert the pixel deltas.

Differs by: no ambient cube (a scalar skylight), no per-voxel occlusion of the
local-light splat, no sun-visibility channel, no GPU splat or tile-generation
compute pass, no temporal cache, local shadows do not attenuate the grid's
indirect fill, and particles (`effects.wgsl`) still shade the light list
directly rather than the grid.
### 2.21 Glass refraction, ForceField and detiling — `DefaultUnifiedGlassFS`, `DefaultUnifiedForcefieldFS`, `DefaultUnifiedDetiledFS`

**Glass** (`shaders/glass.wgsl`) draws in a second pass after the scene pass.
The resolved scene colour is copied aside, the scene depth is bound as a
texture, and the pass runs with no depth attachment, so the shader does the
depth test itself (window-space `z` against the sampled depth) and discards
occluded fragments. The copy plus the glass fragments are the pass's whole
cost, and both are skipped when no glass draw survives culling. Glass has its
own two-entry albedo group and reads the environment cubemap from the frame
group, so the pass stays inside the sixteen sampled textures a fragment stage
may bind once the frame group carries the shadow, sky, material and SSAO
textures.

With `P` the surface point, `N` the geometric normal, `V` the unit vector to
the camera and `opacity = 1 - Transparency`, the reference's construction is:

```text
tintWeight = clamp(2 * opacity, 0, 1)                       (DefaultUnifiedGlassTintFS)
iorFactor  = mix(0.66, 1, (1 - opacity)^2)
chord      = clamp(3 * iorFactor / max(dot(V, N), 0.25), 0, 6)   studs
P1         = P - V * chord - N * 3 * (1 - iorFactor)
delta      = project(P1) - project(P)                        (UV offset)
gate       = 0 when nothing was drawn behind the surface, otherwise
             clamp(min(backgroundDistance(P +- 0.008 UV)) - |camera - P|, 0, 1)
sample     = sceneUV + clamp(delta * gate, length <= 0.12)
```

`3 * iorFactor / dot(eye, N)` is the reference's chord: the eye length cancels
out of `eye * 3 * ior / dot(eye, N)`, so the path is a fixed three studs that
lengthens at grazing incidence. We evaluate the same quantity with `dot(V, N)`,
cap the chord where the reference lets it grow without bound, and cap the
screen displacement. The two probes at `+-0.008 UV` stand in for the
reference's `RefractionBias` depth probes: the offset only applies when the
background sits behind the surface, so the ball cannot drag in an occluder, and
a displaced sample that lands in front of the glass falls back to the
undisplaced position. **With nothing drawn behind the surface the gate is
zero**: a glass shell against the sky shows the sky undisplaced, where the
reference lets the full offset through.

The transmitted radiance is

```text
background = scene[sample] (un-exposed)
tint       = mix(vec3(1), glassColour, tintWeight)
thickness  = chord / 3 - 1                                  (0 head-on)
absorb     = exp(-(1 - glassColour) * 0.35 * thickness)
radiance   = background * tint * absorb
           + environment(reflect(-V, N)) * F(V, N) * tintWeight
           then fog, then exposure
```

`F` is Schlick with `F0 = 0.04`; the reference instead adds a squared
`(1 - dot(N, V))` reflection scaled by `0.8`. Glass writes alpha 1: the
transmitted scene already sits in its colour, so the surface replaces the
pixel rather than blending over the same background twice. The separate tint
layer of `DefaultUnifiedGlassTintFS` is folded into the pass.

**ForceField** (`shaders/forcefield.wgsl`, additive pipeline) generates its
own pointy-top hexagon grid of one-stud circumradius from the planar world UV;
the cell's axial coordinates are hashed for a per-cell value. The reference's
composition is kept:

```text
band     = 1 - clamp(|fract((uv.x + uv.y) * 0.2) - fract(t / 2.5)| * 8, 0, 1)
pattern  = max(band, smoothstep(0.82, 1, hexEdge), 0.35 + 0.25 * cellHash)
rim      = max(1 - clamp(|dot(N, V)| * 2, 0, 1), pattern)
coverage = opacity * (max(mix(pattern, 1, rim) * rim, 0.05) + 0.6 * pattern)
colour   = (Color * map.rgb)^2 * mix(0.7, 1.15, cellHash) * coverage
```

`t` is the frame's visual clock (`water_params.w`, the same clock the water
waves read), which is what `GlobalForceFieldTime` drives in the reference. The
reference's band coordinate and hexagons come from the material's diffuse map
and its band sharpness is 13; rustblox has no committed ForceField texture, so
the pattern is generated, the band sweeps a smooth diagonal phase at sharpness
8 (it always crosses the shell), and the per-cell hash tints the colour — the
"hex-influenced colour" of the reference. The added `0.6 * pattern` term keeps
the hexagons readable across a sphere; the reference's shell is mostly its
Fresnel rim with a `0.05` floor.

**Detiling** (`scene.wgsl`) applies to every world-space tiled material layer —
the built-in atlas, `MaterialVariant` maps and tiled `Texture` overlays — and
follows `DefaultUnifiedDetiledFS`/`DefaultUnifiedDetiledDitheredFS`:

```text
noise = valueNoise(uv * 0.25) * 8;  n = floor(noise)
uv'   = uv + mix(sin((3, 7) * n), sin((3, 7) * (n + 1)), fract(noise))
```

The reference reads that noise from its `NoiseMapTexture`; rustblox hashes its
own bilinear value-noise lattice (`hash21` of `common.wgsl`) with the same
eight levels and the same cross-fade weight. One detiled UV feeds the colour,
normal, ORM and emissive samples, so the maps stay aligned. A `Texture` overlay
whose `StudsPerTileU/V` make its face UVs exceed one tile carries a flag in
`texture_params.w` and detiles through the same function (the reference draws
those overlays with the detiled family); a stretched `Decal` keeps its authored
UVs.

Differences: the reference's per-draw `RefractionBias`/`FadeDistance` globals
become shader constants; `DefaultUnifiedGlassTransparentFS`'s blended variant
is not a separate path (glass always replaces); Wang-tile detiling, dithered
LOD and the `farTilingDiffuse`/`farDiffuseCutoff` cross-fade are not modelled;
terrain material sampling in `terrain.wgsl` is unchanged.

Evidence: the ignored GPU tests
`glass_refracts_the_floor_within_its_silhouette` (a glass ball over a striped
floor: 96 of 97 scanline rows decorrelate from the unrefracted floor, nothing
outside the silhouette changes, an opaque block in front keeps every pixel),
`force_field_pattern_animates` (a sphere over two clock frames: 11 % of the
shell changes, hexagon variance well above a flat wash) and
`detiling_breaks_the_material_tile_repeat` (a `MaterialVariant`-tiled checker
under an orthographic camera: 65 % of pixels differ from their one-tile
neighbour). Captures land in `target/headless/glass/`.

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
| Local EVSM warp | `exp2(7 * (2d - 1))` | `common.wgsl`, `local_shadow_blur.wgsl` |
| Local shadow slot bound | `2` | `local_shadow.rs` `MAX_LOCAL_SHADOW_LIGHTS` |
| Local shadow map size | `256` (levels 14–17), `512` (18+) | `local_shadow.rs` |
| Local shadow blur radius | `clamp(round(1 + 7*ShadowSoftness), 1, 4)` texels | `local_shadow.rs` |
| Local EVSM variance bias | `0.006`, floor `(7*0.006*m)^2` | `common.wgsl` |
| Local shadow receiver bias | `0.02` stud normal offset, `0.0015` NDC depth | `scene.wgsl`, `terrain.wgsl` |
| Water Fresnel | `0.78 - 2.5*|n_dot_v| + 0.3`, scaled by reflectance | `terrain.wgsl` |
| Material atlas | 128-pixel tiles, 8×8 grid, half-texel inset; ORM channels | `material_texture.rs`, `common.wgsl` |
| Star sheet density | 45000 cells; threshold `1 - StarCount/45000` | `common.wgsl` |
| Grass lattice | one-stud cells, hashed sub-cell offset, `0.4 × length` sway | `grass.rs`, `grass.wgsl` |
| Grass sun wrap | `clamp((|N·L| + 0.9) × 0.526, 0, 1)` | `grass.wgsl` |
| Grass distance | 40-stud fade over 6 studs, 48-stud generation | `grass.rs` |
| Terrain side/bottom tiling | 1.25× and 0.556× the top map | `terrain.wgsl` |
| Terrain height blend | 0.35 strength from each projection's luminance | `terrain.wgsl` |
| Sky face order | `+X, -X, +Y, -Y, +Z, -Z` | `gpu/sky.rs`, `scene.rs` `SkyFace` |
| Default sky faces | `rbxasset://textures/sky/sky512_{rt,lf,up,dn,ft,bk}.tex` | reflection defaults, loaded at runtime |
| Bloom bright-pass grid | 9 taps, `0.75`-texel axes, `0.7051227`-texel diagonals | `bloom.wgsl` |
| Bloom knee | `max(peak - Threshold, 0) / (peak + 0.001)` on the maximum channel | `bloom.wgsl`, `post.rs` |
| Bloom layer encoding | `sqrt(clamp(x * 0.25, 0, 1))`, decoded `4x^2`, cap `4.0` | `bloom.wgsl`, `tonemap.wgsl` |
| Bloom pyramid | 4 levels (1/2, 1/4, 1/8, 1/16), tent weight `0.5`, normalisation `1.875` | `bloom.wgsl`, `renderer.rs`, `targets.rs` |
| Bloom Gaussian taps | `1.5, 3.5, ... 2N-0.5` texels, `exp(-d^2/2sigma^2)`, `N <= 7` | `bloom.wgsl` |
| Colour matrix position | after the curve, before the sRGB encode, one clamp | `tonemap.wgsl`, `post.rs` |
| Correction matrix luma weights | `0.2126, 0.7152, 0.0722` | `post.rs` |
| SSAO depth scale | `view_depth / 500`, geometry clamped to `0.998`, sky `1.0` | `gpu/ssao.rs`, `ssao_depth_down.wgsl` |
| SSAO kernel | 8 directions × 2 taps, rings `0.1..0.8`, `125 / sqrt(1 - r²)` depth scale | `ssao_occlusion.wgsl` |
| SSAO radius | 2 studs default, clamped to `10..100` half-resolution texels | `quality.rs`, `gpu/ssao.rs` |
| SSAO depth LOD | `log2(0.1 * radius_texels) - 2`, three pyramid levels | `ssao_occlusion.wgsl` |
| SSAO blur | 7 taps, `exp(-2 i² / 9)`, depth gate `clamp(depth * 0.064, 0.00008, 0.008)` | `ssao_blur.wgsl` |
| SSAO composite | ±2 half-resolution texels, match `0.0008`, disagreement `0.00004` | `ssao_composite.wgsl` |
| Light-grid voxel | 4 studs, 40-cell axis cap | `light_grid.rs` |
| Light-grid sample offset | 6 studs along the normal | `light_grid.rs`, `scene.wgsl` |
| Light-grid indirect gain | 0.5 | `LightGridSettings::local_light_bounce` |
| Froxel partition | 16×16 tiles × 16 radial slices, 0.1..512 studs | `light_grid.rs` |
| Splat budget | 1 000 000 cell visits, nearest light first | `light_grid.rs` |
| Glass refraction chord | `3 studs * mix(0.66, 1, (1 - opacity)^2) / cos` | `glass.wgsl` |
| Glass tint weight | `clamp(2 * opacity, 0, 1)` | `glass.wgsl` |
| Glass depth probes | `+-0.008 UV` (reference `RefractionBias`) | `glass.wgsl` |
| Glass absorption | `0.35` per stud of excess chord | `glass.wgsl` |
| Glass reflection | Schlick, `F0 = 0.04` | `glass.wgsl` |
| ForceField hexagons | pointy-top, 1-stud circumradius | `forcefield.wgsl` |
| ForceField sweep | 2.5 s, band sharpness 8 over a `0.2`-tile phase | `forcefield.wgsl` |
| Detiling | 8 levels, noise scale `0.25`, offsets `sin((3, 7) * n)` | `scene.wgsl` |

## 4. Before/after evidence

The SSAO acceptance captures are written by
`ssao_darkens_contacts_and_disabled_is_bit_identical` to
`target/headless/ssao/{before,after}_{640x360,1280x720}.png`. The scene is two
boxes standing on a 40×40 floor block, rendered ambient-only (`Brightness = 0`)
so occlusion is the only darkening. The chain adds 0.2–0.8 ms per frame at
1280×720 (median ≈ 0.5 ms over repeated 60-frame runs on the development
adapter, scene with 20 boxes and a floor; the frame without it measures
≈ 0.8–1.5 ms). Those files live under the git-ignored `target/` and are never
committed.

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
| SSAO acceptance scene (floor contact, 640×360) | 148.2 | 102.6 | ambient-term occlusion, `§2.17` |
| Brick wall (100..700 × 430..520) | 119, 67, 42 | 84, 47, 30 | generated brick map multiplied into the gamma-2 albedo |
| Slate pillar (1030..1180 × 320..480) | 71, 93, 104 | 54, 72, 82 | generated slate map and normal |
| Terrain (GPU capture) | flat palette colour | textured grass, brick and water | material atlas, planar world mapping, water normal flow |
| Grass blades (GPU capture) | terrain only | grass-tinted blades that move between frames | generated blade mesh, wind model, sun shadow |
| Terrain slope side map (GPU test) | green top projection | red-shifted slope | side projection atlas and height-blended weights |

`grass_blades_sway_with_time_and_stay_off_other_materials` writes
`target/headless/grass/{blades-a,blades-b,blades-off}.png` from the same
1280×720-capable renderer at 640×360; `terrain_side_map_colours_a_slope` writes
`target/headless/terrain-detail/{plain,side}.png`. Both are ignored GPU tests
and their captures are build outputs.

The play-session capture does not show the terrain because the in-process
session's initial replication snapshot does not yet carry the `Terrain`
property blobs; the terrain path is verified through the GPU capture above and
the engine's terrain tests. That replication gap is tracked with the
session/network slice, not with the renderer.

### 4.1 Post chain (gaps 2 and 3)

The demo capture `gpu_screenshots_render_reference` is **byte-identical**
between the parent revision and this change: 0 of 921,600 pixels differ. The
demo scene enables no post effects, so the display pass reads a zero bloom
layer and an identity colour matrix; the post-chain rework changes nothing
where no effect is active. This is the regression baseline: content changes
only when a `BloomEffect` or a non-default `ColorCorrectionEffect` is present.

The new captures below are build outputs under the git-ignored
`target/headless/bloom/` and are never committed. They come from the ignored
GPU tests `gpu::tests::bloom_layer_model_uses_the_reference_bright_pass` and
`gpu::tests::color_correction_matrix_matches_the_reference_position`.

| Capture | Scene | Observed |
|:--|:--|:--|
| `emissive-bloom-off.png` | saturated blue Neon block, no bloom | baseline |
| `emissive-bloom-on.png` | same, default `BloomEffect` | 1,340 background pixels gain more than 2 sRGB levels, max +32; the block's centre rises from linear `(0.044, 0.366, 0.888)` to `(0.072, 0.479, 0.922)`; at `Intensity 1` the halo is 2,040 pixels, max +54 |
| `color-correction-neutral.png` | default `ColorCorrectionEffect` | byte-identical to the frame with no effect (identity matrix) |
| `color-correction-extreme.png` | `Saturation 2`, `Contrast 0.8`, `Brightness 0.05`, tint `(1.1, 0.9, 0.8)` | matches `post::tonemap_with_matrix` at the block centre; the mid-tone sky reads `(0, 194, 255)` against `(0, 239, 255)` for the old display-space position |
| `color-correction-grey.png` | `Saturation -1` | every channel collapses onto the luminance row |

Measured cost, 1280×720, `render_to_rgba` (including the blocking readback),
40-frame mean in the debug test profile: 2.83 ms/frame without bloom and
4.59 ms/frame with the default effect, a **+1.76 ms** delta for the ten-pass
chain (bright, two blurs, one level-0 accumulate, three mip downsamples and
three tent upsamples). The previous four-pass chain shaded four
full-resolution passes; the new chain shades 1.16 full-frame equivalents, and
its Gaussian runs at half resolution with at most 15 taps instead of up to 65
full-resolution taps. HDR target memory falls from 22.1 MB (three
full-resolution `Rgba16Float` targets) to 6.1 MB (two half-resolution scratch
targets plus the four mip levels), a 16.0 MB reduction.

### 4.2 Local shadow cost

Measured with `GpuRenderer::render_to_rgba` at 1280×720 in a release build,
512×512 maps, `ShadowSoftness = 0.2`, on an RTX 3080 shared with other work.
The figures are paired medians of 60 alternating off/on frames, which cancels
most machine drift; absolute frame times still moved by a factor of two
between runs, so the delta is the useful number.

| Scene | Off | On | Delta |
|:--|--:|--:|--:|
| Floor + pole, one shadow-casting point light (the capture scene) | 2.96 ms | 4.16 ms | **+1.05 ms** |
| 242 casters, one shadow-casting point light | 9.10 ms | 12.96 ms | **+3.9 ms** |
| 242 casters, two shadow-casting point lights | 6.44 ms | 15.01 ms | **+8.5 ms** |
| 242 casters, two point lights, quality 17 (256×256 maps) | 4.62 ms | 8.75 ms | **+4.05 ms** |

The acceptance scene therefore costs about 1 ms above the sun-only frame; a
populated place pays the per-face caster draws and scales with the map size.
The bound is exposed as `MAX_LOCAL_SHADOW_LIGHTS` (2) and the quality table's
map size; a host that needs the headroom runs the `Future` tier at quality 17
(256×256 maps), which roughly halves the delta, or lowers
`Lighting.ShadowSoftness` to reduce the blur taps. The 2-slot bound covers a
point and a spot light together while keeping the worst case to twelve faces.

## 5. Gaps and open questions

1. **Clouds.** The sky tint gradient, procedural star field and
   `SunTextureId`/`MoonTextureId` sprites are implemented (§2.11). A `Clouds`
   instance now draws a volumetric layer over the sky (§2.18). The default
   skybox face images themselves already contain the stock cloud layer, so a
   place with both shows the painted layer below the procedural one; the
   remaining cloud gaps are the baked distance-field/detail/advection
   textures, the Beer shadow map and ground sun-cover map, the reflection map
   and temporal reprojection.
2. **Colour matrix — resolved, with caveats.** `ImageProcessFS`'s 3×3 matrix
   plus offsets is now the post-curve stage and the whole
   `ColorCorrectionEffect` chain folds into it (section 2.14.5). Remaining:
   the matrix coefficients are rustblox's mapping of the public formula, not
   the reference's own constants, and `ColorLutContent` is still applied on
   the CPU only (the GPU composes the affine chain and ignores the LUT).
3. **Bloom composition — resolved, with caveats.** The bright pass (9-tap
   rotated grid, max-channel knee, `sqrt(clamp(x/4))` storage), four-level
   mip pyramid, `Blur1FS`..`Blur7FS` taps, `UpSampleTentFS` and the layer
   composition now follow the reference (section 2.14). Remaining: our mip
   count (4), per-level weight (0.5) and `Size / 3` sigma mapping are
   documented choices because the reference uploads them as uniforms;
   `DownSample4x4*`, `FastConvolution*`, temporal glow accumulation and
   detiling are not modelled.
4. **Local-light shadows.** Implemented for `Future` at quality 14 and above:
   the nearest two `PointLight`/`SpotLight` instances with `Shadows = true`
   render six cube faces or one spot map into an `Rg16Float` EVSM array
   (`gpu/local_shadow.rs`, `local_shadow_blur.wgsl`), blurred separably and
   sampled beside the sun shadow. Remaining gaps: no local moment atlas, so
   no `ShadowEvsmClearFS`/`RemapFS`/copy stages; no negative moments; no
   per-light transmittance for transparent casters; the slot bound, map size
   and blur radius are the quality knobs that bound its cost (§3.9.6 of
   `rendering.md` and the measurements in §4.2).
5. **Light grid.** A CPU light grid and froxel clusters now supply per-point
   local-light fill, skylight and up to 256 local lights (see §2.20). What
   remains: the reference's directional ambient cube, per-voxel occlusion of
   the local-light splat, its sun-visibility channel, a GPU splat /
   tile-generation path (our grid is rebuilt on the CPU every frame), local
   shadows attenuating the grid's indirect fill (they attenuate the direct
   term), and grid lighting for particles. The fallback path (grid disabled)
   keeps the flat ambient and the quality-capped light list.
6. **Sky-occlusion split.** The screen-space chain supplies `ao` (§2.17), and
   with the light grid enabled the skylight volume supplies the indoor/outdoor
   blend (§2.20). The fallback path still leaves `occ` at 0, so every fragment
   uses the outdoor ambient. The reference derives `occ` from its
   voxel/shadow-map coverage.
7. **Glass, ForceField, decals and terrain detail.** Refraction, the
   ForceField pattern and detiling remain our approximations. Terrain now
   projects top/side/bottom maps with a height blend (section 2.16) and grows
   animated grass (section 2.15); the remaining gaps there are texture arrays,
   per-vertex material blending, per-material tiling ratios and the exact
   meaning of the reference's `blend.min/max/scale`. Grass has no per-cluster
   streaming, occlusion-cull test or frame-rate density scaling. Official
   texture-pack maps load for 35 part materials; the rest keep the generated
   tile.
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
