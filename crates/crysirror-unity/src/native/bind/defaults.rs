// SPDX-License-Identifier: MPL-2.0
//! Values the engine gives the properties of a newly added component, by
//! class and serialized path. A component added by a script holds only the
//! fields something has set; property reads and animations of the others
//! start from here. Properties that are never serialized (contact offset,
//! solver settings) are listed under the path their accessor uses.
use super::props::P;

type Rows = &'static [(&'static str, P)];

const WHITE: P = P::Color([1.; 4]);
const RENDERER: Rows = &[
    ("m_Enabled", P::Bool(true)), ("m_DynamicOccludee", P::Bool(true)), ("m_RenderingLayerMask", P::Int(1)),
];
const LIT: Rows = &[
    ("m_CastShadows", P::Int(1)), ("m_ReceiveShadows", P::Bool(true)), ("m_MotionVectors", P::Int(1)),
    ("m_LightProbeUsage", P::Int(1)), ("m_ReflectionProbeUsage", P::Int(1)),
];
const RIBBON: Rows = &[
    ("m_CastShadows", P::Int(1)), ("m_ReceiveShadows", P::Bool(true)), ("m_Parameters.widthMultiplier", P::Float(1.)),
    ("m_Parameters.textureScale", P::Vec2([1.; 2])), ("m_Parameters.shadowBias", P::Float(0.5)),
];
const COLLIDER: Rows = &[("m_Enabled", P::Bool(true)), ("m_ContactOffset", P::Float(0.01))];
const COLLIDER_2D: Rows = &[("m_Density", P::Float(1.))];

fn rows(class: i32) -> [Rows; 3] {
    const NONE: Rows = &[];
    match class {
        // Light
        108 => [&[
            ("m_Type", P::Int(2)), ("m_Color", WHITE), ("m_Intensity", P::Float(1.)), ("m_Range", P::Float(10.)),
            ("m_SpotAngle", P::Float(30.)), ("m_InnerSpotAngle", P::Float(21.80208)), ("m_CookieSize", P::Float(10.)),
            ("m_CullingMask", P::Mask(-1)), ("m_RenderingLayerMask", P::Int(1)), ("m_BounceIntensity", P::Float(1.)),
            ("m_ColorTemperature", P::Float(6570.)), ("m_AreaSize", P::Vec2([1.; 2])),
            ("m_UseViewFrustumForShadowCasterCull", P::Bool(true)), ("m_Shadows.m_Resolution", P::Int(-1)),
            ("m_Shadows.m_CustomResolution", P::Int(-1)), ("m_Shadows.m_Strength", P::Float(1.)),
            ("m_Shadows.m_Bias", P::Float(0.05)), ("m_Shadows.m_NormalBias", P::Float(0.4)), ("m_Shadows.m_NearPlane", P::Float(0.2)),
        ], NONE, NONE],
        // MeshRenderer, SkinnedMeshRenderer
        23 => [RENDERER, LIT, &[("m_RayTracingMode", P::Int(2))]],
        137 => [RENDERER, LIT, &[("m_SkinnedMotionVectors", P::Bool(true)), ("m_RayTracingMode", P::Int(3))]],
        // SpriteRenderer
        212 => [RENDERER, &[
            ("m_MotionVectors", P::Int(1)), ("m_LightProbeUsage", P::Int(1)), ("m_ReflectionProbeUsage", P::Int(1)),
        ], &[
            ("m_Color", WHITE), ("m_Size", P::Vec2([1.; 2])), ("m_AdaptiveModeThreshold", P::Float(0.5)),
            ("m_FlipX", P::Bool(false)), ("m_FlipY", P::Bool(false)), ("m_SortingOrder", P::Int(0)),
        ]],
        // LineRenderer, TrailRenderer
        120 => [RENDERER, RIBBON, &[("m_UseWorldSpace", P::Bool(true))]],
        96 => [RENDERER, RIBBON, &[
            ("m_Time", P::Float(5.)), ("m_MinVertexDistance", P::Float(0.1)), ("m_Emitting", P::Bool(true)),
        ]],
        // ParticleSystemRenderer, BillboardRenderer, SpriteShapeRenderer
        199 | 227 | 1971053207 => [RENDERER, NONE, NONE],
        // ReflectionProbe
        215 => [&[
            ("m_BoxSize", P::Vec3([10.; 3])), ("m_NearClip", P::Float(0.3)), ("m_FarClip", P::Float(1000.)),
            ("m_IntensityMultiplier", P::Float(1.)), ("m_HDR", P::Bool(true)), ("m_ShadowDistance", P::Float(100.)),
            ("m_Resolution", P::Int(128)), ("m_CullingMask", P::Mask(-1)), ("m_ClearFlags", P::Int(1)),
            ("m_BackGroundColor", P::Color([0.19215687, 0.3019608, 0.4745098, 0.])), ("m_BlendDistance", P::Float(1.)),
            ("m_Importance", P::Int(1)),
        ], NONE, NONE],
        // LODGroup
        205 => [&[("m_Enabled", P::Bool(true)), ("m_Size", P::Float(1.))], NONE, NONE],
        // Box, sphere, capsule, mesh, terrain and wheel colliders, CharacterController
        65 => [COLLIDER, &[("m_Size", P::Vec3([1.; 3]))], NONE],
        135 => [COLLIDER, &[("m_Radius", P::Float(0.5))], NONE],
        136 => [COLLIDER, &[("m_Radius", P::Float(0.5)), ("m_Height", P::Float(2.)), ("m_Direction", P::Int(1))], NONE],
        64 => [COLLIDER, &[("m_CookingOptions", P::Int(30))], NONE],
        154 | 146 => [COLLIDER, NONE, NONE],
        143 => [COLLIDER, &[
            ("m_Radius", P::Float(0.5)), ("m_Height", P::Float(2.)), ("m_SlopeLimit", P::Float(45.)), ("m_StepOffset", P::Float(0.3)),
            ("m_SkinWidth", P::Float(0.08)), ("m_MinMoveDistance", P::Float(0.001)), ("m_DetectCollisions", P::Bool(true)),
            ("m_EnableOverlapRecovery", P::Bool(true)),
        ], NONE],
        // Rigidbody
        54 => [&[
            ("m_MaxAngularVelocity", P::Float(7.)), ("m_MaxLinearVelocity", P::Float(1e16)), ("m_MaxDepenetrationVelocity", P::Float(1e32)),
            ("m_SolverIterations", P::Int(6)), ("m_SolverVelocityIterations", P::Int(1)), ("m_SleepThreshold", P::Float(0.005)),
            ("m_ImplicitCom", P::Bool(true)), ("m_ImplicitTensor", P::Bool(true)),
        ], NONE, NONE],
        // Box, circle, capsule, polygon, edge, composite and tilemap colliders
        61 | 70 => [COLLIDER_2D, &[("m_Size", P::Vec2([1.; 2]))], NONE],
        58 => [COLLIDER_2D, &[("m_Radius", P::Float(0.5))], NONE],
        60 | 68 | 66 | 19719996 => [COLLIDER_2D, NONE, NONE],
        // Rigidbody2D
        50 => [&[
            ("m_Simulated", P::Bool(true)), ("m_Mass", P::Float(1.)), ("m_AngularDrag", P::Float(0.05)),
            ("m_AngularDamping", P::Float(0.05)), ("m_GravityScale", P::Float(1.)), ("m_SleepingMode", P::Int(1)),
        ], NONE, NONE],
        // Audio zone and filters
        167 => [&[
            ("m_MinDistance", P::Float(10.)), ("m_MaxDistance", P::Float(15.)), ("m_ReverbPreset", P::Int(1)), ("m_Room", P::Int(-1000)),
            ("m_RoomHF", P::Int(-100)), ("m_DecayTime", P::Float(1.49)), ("m_DecayHFRatio", P::Float(0.83)), ("m_Reflections", P::Int(-2602)),
            ("m_ReflectionsDelay", P::Float(0.007)), ("m_Reverb", P::Int(200)), ("m_ReverbDelay", P::Float(0.011)),
            ("m_HFReference", P::Float(5000.)), ("m_LFReference", P::Float(250.)), ("m_Diffusion", P::Float(100.)), ("m_Density", P::Float(100.)),
        ], NONE, NONE],
        169 => [&[("m_CutoffFrequency", P::Float(5000.)), ("m_LowpassResonanceQ", P::Float(1.))], NONE, NONE],
        165 => [&[("m_CutoffFrequency", P::Float(5000.)), ("m_HighpassResonanceQ", P::Float(1.))], NONE, NONE],
        168 => [&[
            ("m_Delay", P::Float(500.)), ("m_DecayRatio", P::Float(0.5)), ("m_WetMix", P::Float(1.)), ("m_DryMix", P::Float(1.)),
        ], NONE, NONE],
        166 => [&[
            ("m_DryMix", P::Float(0.5)), ("m_WetMix1", P::Float(0.5)), ("m_WetMix2", P::Float(0.5)), ("m_WetMix3", P::Float(0.5)),
            ("m_Delay", P::Float(40.)), ("m_Rate", P::Float(0.8)), ("m_Depth", P::Float(0.03)),
        ], NONE, NONE],
        170 => [&[("m_DistortionLevel", P::Float(0.5))], NONE, NONE],
        // TextMesh
        102 => [&[
            ("m_CharacterSize", P::Float(1.)), ("m_LineSpacing", P::Float(1.)), ("m_TabSize", P::Float(4.)), ("m_RichText", P::Bool(true)),
            ("m_Color", WHITE),
        ], NONE, NONE],
        // Projector
        119 => [&[
            ("m_NearClipPlane", P::Float(0.1)), ("m_FarClipPlane", P::Float(100.)), ("m_FieldOfView", P::Float(60.)),
            ("m_AspectRatio", P::Float(1.)), ("m_OrthographicSize", P::Float(10.)),
        ], NONE, NONE],
        // WindZone
        182 => [&[
            ("m_Radius", P::Float(20.)), ("m_WindMain", P::Float(1.)), ("m_WindTurbulence", P::Float(1.)),
            ("m_WindPulseMagnitude", P::Float(0.5)), ("m_WindPulseFrequency", P::Float(0.01)),
        ], NONE, NONE],
        // CanvasGroup
        225 => [&[("m_Alpha", P::Float(1.))], NONE, NONE],
        _ => [NONE; 3],
    }
}

pub(super) fn properties(class: i32) -> impl Iterator<Item = &'static (&'static str, P)> {
    rows(class).into_iter().flatten()
}

pub(super) fn value(class: i32, path: &str) -> Option<P> {
    properties(class).find(|r| r.0 == path).map(|r| r.1)
}
