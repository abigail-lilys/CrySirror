// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Service classes: Layers (2D retained layers), Ui (widgets), Audio and
//! Save. Specs are parsed with the engine's own serde types, so every field
//! the runtime accepts is reachable from Rust and scripts alike.
use crate::{
    context::EngineContext,
    object::{Class, ClassInfo, ClassRegistry, MethodInfo, ObjectId, PropertyInfo, TypeHint as T},
    value::Value,
};
use anyhow::{Context, Result, bail};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
    state::{AudioVoice, Command},
};
use crysirror_scene::{ServiceBatch, layer::LayerCommand, ui::UiCommand};
use std::sync::{Arc, OnceLock};

/// Every typed engine command and the API method that issues it.
/// `tests/api_coverage.rs` fails when a command variant has no entry.
pub const COMMAND_API: &[(&str, &str, &str)] = &[
    ("input_route","put","InputRoutes.put"),
    ("input_route","remove","InputRoutes.remove"),
    ("input_route","clear","InputRoutes.clear"),
    ("input_route","set_enabled","InputRoutes.setEnabled"),
    ("input_route","set_priority","InputRoutes.setPriority"),
    ("input_route","acknowledge","InputRoutes.acknowledge"),
    ("input_route","cancel","InputRoutes.cancel"),
    ("world", "spawn", "World.spawn"),
    ("world", "despawn", "Entity.destroy"),
    ("world", "set_transform", "Entity.position"),
    ("world", "set_velocity", "Entity.velocity"),
    ("world", "set_angular_velocity", "Entity.angularVelocity"),
    ("world", "set_physics", "Physics.gravity"),
    ("world", "set_parent", "Entity.setParent"),
    ("world", "set_visible", "Entity.visible"),
    ("world", "tween", "Entity.tween"),
    ("world", "pause", "World.pause"),
    ("world", "set_camera", "World.setCamera"),
    ("world", "set_environment", "World.setEnvironment"),
    ("world", "set_material", "Entity.setMaterial"),
    ("world", "set_animation", "Entity.play"),
    ("world", "set_collider", "Entity.setCollider"),
    ("world", "set_gameplay", "Entity.applyEffect"),
    ("world", "define_gameplay", "World.defineGameplay"),
    ("world", "define_animation", "World.defineAnimation"),
    ("world", "define_ai", "World.defineBehaviorTree"),
    ("world", "set_ai", "Entity.runBehaviorTree"),
    ("world", "set_particles", "Entity.setParticles"),
    ("world", "set_vfx", "Entity.setVfx"),
    ("world", "set_light", "Entity.setLight"),
    ("world", "set_reflection_probe", "Entity.setReflectionProbe"),
    (
        "world",
        "set_irradiance_volume",
        "Entity.setIrradianceVolume",
    ),
    ("world", "set_streaming", "World.streamLevel"),
    ("world", "set_video", "World.playVideo"),
    ("world", "play_sequence", "World.playSequence"),
    ("world", "stop_sequence", "World.stopSequence"),
    ("layer", "put", "Layers.put"),
    ("layer", "remove", "Layers.remove"),
    ("layer", "set_transform", "Layers.setTransform"),
    ("layer", "set_visible", "Layers.setVisible"),
    ("layer", "set_clock_paused", "Layers.setClockPaused"),
    ("layer", "complete_reveal", "Layers.completeReveal"),
    ("layer", "set_opacity", "Layers.setOpacity"),
    ("layer", "set_order", "Layers.setOrder"),
    ("layer", "set_depth", "Layers.setDepth"),
    ("layer", "set_solid_color", "Layers.setSolidColor"),
    ("layer", "set_paint", "Layers.setPaint"),
    ("layer", "set_parent", "Layers.setParent"),
    ("layer", "advance_time", "Layers.advanceTime"),
    ("layer", "set_clip", "Layers.setClip"),
    ("layer", "set_viewport_clip", "Layers.setViewportClip"),
    ("layer", "set_source_crop", "Layers.setSourceCrop"),
    ("layer", "set_glyph_crops", "Layers.setGlyphCrops"),
    ("layer", "set_filter", "Layers.setFilter"),
    ("layer", "rebind_image", "Layers.rebindImage"),
    ("layer", "transition", "Layers.transition"),
    ("layer", "end_transition", "Layers.endTransition"),
    ("layer", "begin_crossfade", "Layers.beginCrossfade"),
    ("layer", "begin_crossfade_effect", "Layers.beginCrossfadeEffect"),
    ("layer", "end_crossfade", "Layers.endCrossfade"),
    ("layer", "set_crossfade_elapsed", "Layers.setCrossfadeElapsed"),
    ("layer", "begin_motion", "Layers.beginMotion"),
    ("layer", "begin_sequence", "Layers.beginSequence"),
    ("layer", "sequence", "Layers.sequence"),
    ("layer", "begin_external_motion", "Layers.beginExternalMotion"),
    ("layer", "commit_external_motion", "Layers.commitExternalMotion"),
    ("layer", "request_external_motion_skip", "Layers.requestExternalMotionSkip"),
    ("layer", "remove_external_motion", "Layers.removeExternalMotion"),
    ("layer", "set_rect", "Layers.setRect"),
    ("layer", "create_render_target", "Layers.createRenderTarget"),
    ("layer", "set_output", "Layers.setOutput"),
    ("layer", "set_motion_elapsed", "Layers.setMotionElapsed"),
    ("layer", "end_motion", "Layers.endMotion"),
    ("layer", "puppet", "Puppets.setParameter"),
    ("canvas", "create", "Canvases.apply"),
    ("canvas", "clear", "Canvases.apply"),
    ("canvas", "draw", "Canvases.apply"),
    ("canvas", "set", "Canvases.apply"),
    ("canvas", "copy", "Canvases.apply"),
    ("canvas", "resize", "Canvases.apply"),
    ("canvas", "fill", "Canvases.apply"),
    ("canvas", "transform_copy", "Canvases.apply"),
    ("canvas", "copy_subtree", "Canvases.apply"),
    ("canvas", "draw_subtree", "Canvases.apply"),
    ("canvas", "fade", "Canvases.apply"),
    ("canvas", "filter", "Canvases.apply"),
    ("canvas", "restore", "Canvases.apply"),
    ("canvas", "present", "Canvases.apply"),
    ("canvas", "present_isolated", "Canvases.apply"),
    ("canvas", "present_target", "Canvases.apply"),
    ("canvas", "hide", "Canvases.apply"),
    ("canvas", "destroy", "Canvases.apply"),
    ("canvas", "retire", "Canvases.apply"),
    ("ui", "set_menu", "Ui.setMenu"),
    ("ui", "remove_menu", "Ui.removeMenu"),
    ("ui", "open_menu", "Ui.openMenu"),
    ("ui", "open_dialog", "Ui.openDialog"),
    ("ui", "close_dialog", "Ui.closeDialog"),
    ("ui", "warp_pointer", "Ui.warpPointer"),
    ("ui", "move_pointer_stepped", "Ui.movePointerStepped"),
    ("ui", "advance_pointer_motion", "Ui.advancePointerMotion"),
    ("ui", "close_menu", "Ui.closeMenu"),
    ("ui", "set_menu_checked", "Ui.setMenuChecked"),
    ("ui", "set_menu_enabled", "Ui.setMenuEnabled"),
    ("ui", "put_tooltip", "Ui.putTooltip"),
    ("ui", "remove_tooltip", "Ui.removeTooltip"),
    ("ui", "show_tooltip", "Ui.showTooltip"),
    ("ui", "hide_tooltip", "Ui.hideTooltip"),
    ("ui", "put", "Ui.put"),
    ("ui", "remove", "Ui.remove"),
    ("ui", "set_rect", "Ui.setRect"),
    ("ui", "set_visible", "Ui.setVisible"),
    ("ui", "set_enabled", "Ui.setEnabled"),
    ("ui", "set_value", "Ui.setValue"),
    ("ui", "set_hit_mask", "Ui.setHitMask"),
    ("ui", "set_hit_mask_geometry", "Ui.setHitMaskGeometry"),
    ("ui", "set_text", "Ui.setText"),
    ("ui", "set_title", "Ui.setTitle"),
    ("ui", "set_window_policy", "Ui.setWindowPolicy"),
    ("ui", "begin_window_drag", "Ui.beginWindowDrag"),
    ("ui", "reset_window_shape", "Ui.resetWindowShape"),
    ("ui", "set_ime_cursor_area", "Ui.setImeCursorArea"),
    ("ui", "set_fullscreen", "Ui.setFullscreen"),
    ("ui", "set_capture_scale", "Ui.setCaptureScale"),
    ("ui", "set_cursor_visible", "Ui.setCursorVisible"),
    ("ui", "define_cursor", "Ui.defineCursor"),
    ("ui", "set_cursor", "Ui.setCursor"),
    ("ui", "insert_text", "Ui.insertText"),
    ("ui", "set_text_selection", "Ui.setTextSelection"),
    ("ui", "backspace", "Ui.backspace"),
    ("ui", "focus", "Ui.focusTextField"),
    ("ui", "begin_motion", "Ui.beginMotion"),
    ("ui", "set_motion_elapsed", "Ui.setMotionElapsed"),
    ("ui", "end_motion", "Ui.endMotion"),
    ("media", "play", "Media.play"),
    ("media", "stop", "Media.stop"),
    ("service", "media_status", "Media.status"),
    ("service", "play_audio", "Audio.play"),
    ("service", "stop_audio", "Audio.stop"),
    ("runtime", "snapshot", "Save.save"),
    ("runtime", "restore", "Save.load"),
];

pub fn register(r: &mut ClassRegistry) -> Result<()> {
    r.register(Arc::new(LayersClass))?;
    r.register(Arc::new(UiClass))?;
    r.register(Arc::new(crate::audio_api::AudioClass))?;
    r.register(Arc::new(SaveClass))?;
    r.register(Arc::new(crate::input_api::InputClass))?;
    r.register(Arc::new(crate::platform_api::PlatformClass))?;
    r.register(Arc::new(crate::localization::LocalizationClass))?;
    r.register(Arc::new(crate::text_api::TextClass))?;
    r.register(Arc::new(crate::bitmap_api::BitmapClass))?;
    r.register(Arc::new(crate::resource_api::ResourcesClass))?;
    r.register(Arc::new(crate::puppet_api::PuppetsClass))?;
    Ok(())
}

fn m(
    name: &'static str,
    params: Vec<(&'static str, T)>,
    returns: T,
    doc: &'static str,
) -> MethodInfo {
    MethodInfo {
        name,
        params,
        returns,
        doc,
    }
}
fn arg<'a>(args: &'a [Value], i: usize, what: &str) -> Result<&'a Value> {
    args.get(i)
        .with_context(|| format!("missing argument '{what}'"))
}
fn id(args: &[Value]) -> Result<u32> {
    Ok(u32::try_from(arg(args, 0, "id")?.as_i64()?)?)
}
fn json<T: serde::de::DeserializeOwned>(v: &Value, what: &str) -> Result<T> {
    serde_json::from_value(v.to_json()).with_context(|| format!("invalid {what}"))
}
fn submit(cx: &mut EngineContext, batch: ServiceBatch) -> Result<()> {
    let s = cx.state()?;
    let client = s.client;
    s.runtime.host.engine.submit(client, &batch)
}

// ---------------------------------------------------------------- Layers
pub struct LayersClass;
fn layers_info() -> &'static ClassInfo {
    static I: OnceLock<ClassInfo> = OnceLock::new();
    I.get_or_init(|| ClassInfo {
        name: "Layers",
        doc: "Retained 2D layer hierarchy (sprites, text, solid fills) composited over 3D.",
        properties: vec![
            PropertyInfo { name: "count", ty: T::Int, writable: false, doc: "Layers owned by this client." },
            PropertyInfo { name: "activeTransition", ty: T::Any, writable: false, doc: "Active screen transition {code, progress, elapsed_ms, duration_ms, mine} or null." },
        ],
        methods: vec![
            m("put", vec![("layer", T::Map)], T::Void, "Insert/replace {id, parent?, rect, paint, transform?, order?, clip?, opacity?, visible?, blend?, uv?}."),
            m("remove", vec![("id", T::Int)], T::Void, "Remove a layer and its descendants."),
            m("setTransform", vec![("id", T::Int), ("transform", T::Map)], T::Void, "Pivot/anchor/rotation/scale/z and optional column-major affine local_matrix, applied after local scale/YPR before the anchor. Shear is preserved; perspective, singular matrices and matrix billboards fail."),
            m("setVisible", vec![("id", T::Int), ("visible", T::Bool)], T::Void, "Inherited visibility."),
            m("setClockPaused",vec![("id",T::Int),("paused",T::Bool)],T::Void,"Pause or resume automatic subtree motion, positioned-text reveal and crossfade clocks while retaining elapsed time; explicit external updates remain caller-owned."),
            m("revealStatus", vec![("id", T::Int)], T::Optional(Box::new(T::Map)), "Engine-owned glyph reveal {visible,total,complete}, or null for an absent/non-glyph layer."),
            m("completeReveal", vec![("id", T::Int)], T::Void, "Show the complete positioned text run without a VM-private reveal clock."),
            m("setOpacity", vec![("id", T::Int), ("opacity", T::Int)], T::Void, "Inherited opacity 0..255."),
            m("setSolidColor",vec![("id",T::Int),("rgba",T::List(Box::new(T::Int)))],T::Void,"Change existing Solid paint RGBA bytes while preserving unrelated motion, transform, opacity, order and clip. Other paint kinds fail."),
            m("setDepth",vec![("id",T::Int),("depth",T::Optional(Box::new(T::Number)))],T::Void,"Opt this subtree into stable floating-depth painter order within its major bucket. Equal depths preserve the last committed frame order; ordinary layers draw before depth scopes. Null restores ordinary order. This does not change geometric position."),
            m("setOrder", vec![("id", T::Int), ("order", T::List(Box::new(T::Int)))], T::Void, "Explicit [major, minor] draw order."),
            m("setClip", vec![("id", T::Int), ("clip", T::Optional(Box::new(T::List(Box::new(T::Number)))))], T::Void, "Clip rectangle [x,y,w,h] or null."),
            m("setViewportClip",vec![("id",T::Int),("clip",T::Optional(Box::new(T::List(Box::new(T::Number)))))],T::Void,"Inherited clip [x,y,w,h] in logical render-target coordinates, unaffected by layer or parent transforms. Zero width/height hides the subtree; null removes this clip. Local clip remains independent."),
            m("setGlyphCrops",vec![("id",T::Int),("crops",T::List(Box::new(T::Optional(Box::new(T::List(Box::new(T::Number)))))))],T::Void,"Replace each positioned glyph clip {x,y,width,height} or null; preserves all layer motion and sequence ownership. Count must match the existing glyph run."),
            m("setSourceCrop",vec![("id",T::Int),("crop",T::Optional(Box::new(T::List(Box::new(T::Number)))))],T::Void,"Crop this layer's own geometry and source UVs in local [x,y,w,h] coordinates before projection, without changing content layout or children. Null removes; zero extent hides its payload."),
            m("sourceCrop",vec![("id",T::Int)],T::Optional(Box::new(T::List(Box::new(T::Number)))),"Read this owned layer's source crop; a missing target fails, null means none."),
            m("viewportClip",vec![("id",T::Int)],T::Optional(Box::new(T::List(Box::new(T::Number)))),"Read this owned layer's explicit render-target clip; a missing target fails, null means none."),
            m("setFilter", vec![("id", T::Int), ("filter", T::Optional(Box::new(T::Map)))], T::Void,
                "Siglus-style 2D filter {mono, invert, bright, dark, color_rate, color, add, tone_curve?:{asset,row,saturation}, mask?:{asset,gray_alpha?,channel?:'rgba'|'red'|'green'|'blue'|'alpha',offset?:number}, alpha_test, distortion?:{kind:'mosaic'|'raster'|'radial_blur'|'threshold_fade',...}} or null."),
            m("transition", vec![("transition", T::Map)], T::Void,
                "Screen transition from the last presented frame: {effect:{kind:'crossfade'|'mask'{asset,fade}|'slide'{direction}|'mosaic'{size}|'ordered_dither'{cell:[x,y],diagonal?,steps}|'siglus'{code,options?,mask?}}, duration_ms, easing?:'linear'|'ease_in'|'ease_out'|'smooth'}."),
            m("crossfadeStatus", vec![("id", T::Int)], T::Optional(Box::new(T::Map)), "Owned subtree transition {source, duration_ms, elapsed_ms}, or null."),
            m("beginCrossfade", vec![("id", T::Int), ("source", T::Int), ("durationMs", T::Int)], T::Void, "Crossfade two isolated sibling subtrees using the engine clock."),
            m("beginCrossfadeEffect", vec![("id", T::Int), ("source", T::Int), ("durationMs", T::Int), ("effect", T::Map)], T::Void, "Isolated subtree effect: blur {before:[x,y],after:[x,y],dynamic?}, or dim {rule:{asset,vague},blur:[x,y],negative?,acceleration?}; engine-owned time and GPU resources."),
            m("endCrossfade", vec![("id", T::Int)], T::Void, "Release a subtree crossfade; leaves original nodes intact."),
            m("setCrossfadeElapsed", vec![("id", T::Int), ("elapsedMs", T::Int)], T::Void, "Set an externally clocked crossfade's progress (clamped to its duration)."),
            m("endTransition", vec![], T::Void, "Finish this client's transition now (skip)."),
            m("beginMotion", vec![("id", T::Int), ("track", T::Map)], T::Void, "Animate layer position, scale, rotation (radians), pivot, opacity or filter RGB multiplication with shared MotionTrackSpec. Optional repeat counts additional passes; -1 repeats indefinitely. Opacity samples truncate to0..255 bytes; RGB multipliers use0..1. Engine duration uses milliseconds; external duration uses caller units."),
            m("beginSequence",vec![("id",T::Int),("spec",T::Map)],T::Void,"Create owned externally clocked incremental channels and Layer/filter bindings. Banked linear/oscillating queues retain activation, velocity, loop origins and capture/replay state."),
            m("sequence",vec![("id",T::Int),("operation",T::Map)],T::Void,"Enqueue, set, capture, replay, advance or finish an owned channel queue. Advance requires consecutive decimal-string generation/revision receipts; a pending worker never advances its clock."),
            m("sequenceStatus",vec![("id",T::Int)],T::Optional(Box::new(T::Map)),"Retained owner-scoped sequence channels, queues, active/last records and exact generation/revision. Null means the owned layer has no sequence."),
            m("beginExternalMotion",vec![("id",T::Int),("driver",T::Int)],T::Void,"Register an external procedural animation producer. Query motionStatus for its fresh generation; engine stores no executable callback. Retire producers before scene snapshots."),
            m("commitExternalMotion",vec![("id",T::Int),("driver",T::Int),("stamp",T::Map),("complete",T::Bool),("pose",T::Optional(Box::new(T::Map)))],T::Void,"Atomically publish an optional {rect,transform,opacity} pose with a consecutive animation revision using {generation,revision} decimal u64 strings. Completion reflects the real producer; stale/invalid samples roll back both pose and revision."),
            m("requestExternalMotionSkip",vec![("id",T::Int),("driver",T::Int),("generation",T::String)],T::Void,"Request the actual external producer's skip branch. The request alone never completes or samples an endpoint."),
            m("removeExternalMotion",vec![("id",T::Int),("driver",T::Int),("generation",T::String)],T::Void,"Retire a scoped external producer; old asynchronous results remain invalid after node/driver reuse."),
            m("advanceTime",vec![("deltaMs",T::Int)],T::Void,"Advance only this client's automatic layer motion, text reveal and transition clocks by 0..86400000 ms; external tracks and other clients retain their clocks."),
            m("setParent",vec![("id",T::Int),("parent",T::Optional(Box::new(T::Int)))],T::Void,"Reparent an owned node while preserving paint, animation and child hierarchy; absent/cyclic/foreign parents fail atomically."),
            m("setPaint",vec![("id",T::Int),("paint",T::Map)],T::Void,"Replace owned layer paint while retaining geometry and animation; non-image paints clear image-only sampling and UV crop."),
            m("createRenderTarget",vec![("id",T::Int),("spec",T::Map)],T::Void,"Allocate persistent client-owned bitmap backing with size, clear, optional immutable initial image and opaque sampling. Replacement starts a fresh generation; mutable pixels require readback before checkpoints."),
            m("setOutput",vec![("id",T::Int),("target",T::Optional(Box::new(T::Int)))],T::Void,"Redirect an owned bitmap/text draw into another owned persistent target in ordinary painter order. Null restores frame output. Removing a destination detaches its sources; hidden targets retain backing."),
            m("setRect",vec![("id",T::Int),("rect",T::List(Box::new(T::Number)))],T::Void,"Change finite positive rectangle geometry while preserving scalar/external animation and unrelated Layer state."),
            m("setMotionElapsed", vec![("id", T::Int), ("property", T::String), ("elapsed", T::Int)], T::Void, "Sample an externally clocked motion track at caller elapsed units."),
            m("endMotion", vec![("id", T::Int), ("property", T::Optional(Box::new(T::String))), ("finish", T::Bool)], T::Void, "Cancel one track or all tracks; finish optionally applies the target before removal."),
            m("motionStatus", vec![("id", T::Int)], T::Map, "Owned scalar tracks, external drivers with exact generation/revision stamps, and combined completion; a missing target fails."),
        ],
    })
}
impl Class for LayersClass {
    fn info(&self) -> &ClassInfo {
        layers_info()
    }
    fn get(&self, cx: &mut EngineContext, _: ObjectId, p: &str) -> Result<Value> {
        let s = cx.state()?;
        if p == "activeTransition" {
            let layers = &s.runtime.host.engine.layers;
            let (Some(t), Some(f)) = (layers.transition(), layers.transition_frame()) else {
                return Ok(Value::Null);
            };
            return Ok(Value::from_json(serde_json::json!({
                "code": f.code,
                "progress": f.progress,
                "elapsed_ms": t.elapsed_ms,
                "duration_ms": t.spec.duration_ms,
                "mine": t.owner == s.client.0,
            })));
        }
        let frame = s
            .runtime
            .host
            .engine
            .layers
            .frame(s.runtime.project.canvas)?;
        let c = s.client.0;
        Ok((frame.iter().filter(|p| p.owner == c && p.sub == 0).count() as u64).into())
    }
    fn call(
        &self,
        cx: &mut EngineContext,
        _: ObjectId,
        method: &str,
        args: &[Value],
    ) -> Result<Value> {
        if method=="sourceCrop" {
            let id=id(args)?;let state=cx.state()?;
            let layer=state.runtime.host.engine.layers.get(state.client,id).context("source crop layer missing")?;
            return Ok(Value::from_json(serde_json::to_value(layer.source_crop)?));
        }
        if method=="viewportClip" {
            let id=id(args)?;let state=cx.state()?;
            let layer=state.runtime.host.engine.layers.get(state.client,id).context("viewport clip layer missing")?;
            return Ok(Value::from_json(serde_json::to_value(layer.viewport_clip)?));
        }
        if method=="sequenceStatus"{
            let target=id(args)?;let state=cx.state()?;
            return Ok(Value::from_json(serde_json::to_value(state.runtime.host.engine.layers.sequence_status(state.client,target)?)?));
        }
        if method == "motionStatus" {
            let target = id(args)?;
            let state = cx.state()?;
            return Ok(Value::from_json(serde_json::to_value(
                state.runtime.host.engine.layers.motion_status(state.client, target)?
            )?));
        }
        if method == "crossfadeStatus" {
            let id = id(args)?;
            let state = cx.state()?;
            return Ok(Value::from_json(serde_json::to_value(
                state.runtime.host.engine.layers.crossfade(state.client, id)
            )?));
        }
        if method == "revealStatus" {
            let id = id(args)?;
            let state = cx.state()?;
            return Ok(state
                .runtime
                .host
                .engine
                .layers
                .reveal_status(state.client, id)
                .map(|status| {
                    Value::from_json(serde_json::to_value(status).expect("plain reveal status"))
                })
                .unwrap_or(Value::Null));
        }
        let cmd = match method {
            "put" => LayerCommand::Put {
                layer: json(arg(args, 0, "layer")?, "layer spec")?,
            },
            "remove" => LayerCommand::Remove { id: id(args)? },
            "setTransform" => LayerCommand::SetTransform {
                id: id(args)?,
                transform: json(arg(args, 1, "transform")?, "transform")?,
            },
            "setVisible" => LayerCommand::SetVisible {
                id: id(args)?,
                visible: arg(args, 1, "visible")?.as_bool()?,
            },
            "setClockPaused"=>LayerCommand::SetClockPaused{id:id(args)?,paused:arg(args,1,"paused")?.as_bool()?},
            "completeReveal" => LayerCommand::CompleteReveal { id: id(args)? },
            "setOpacity" => LayerCommand::SetOpacity {
                id: id(args)?,
                opacity: u8::try_from(arg(args, 1, "opacity")?.as_i64()?)?,
            },
            "setOrder" => LayerCommand::SetOrder {
                id: id(args)?,
                order: json(arg(args, 1, "order")?, "order")?,
            },
            "advanceTime"=>LayerCommand::AdvanceTime{delta_ms:u64::try_from(arg(args,0,"deltaMs")?.as_i64()?)?},
            "setParent"=>LayerCommand::SetParent{id:id(args)?,parent:match args.get(1){None|Some(Value::Null)=>None,Some(v)=>Some(u32::try_from(v.as_i64()?)?)}},
            "createRenderTarget"=>LayerCommand::CreateRenderTarget{id:id(args)?,spec:json(arg(args,1,"spec")?,"render target spec")?,reset_view:false},
            "setOutput"=>LayerCommand::SetOutput{id:id(args)?,target:match args.get(1){None|Some(Value::Null)=>None,Some(v)=>Some(u32::try_from(v.as_i64()?)?)}},
            "setPaint"=>LayerCommand::SetPaint{id:id(args)?,paint:json(arg(args,1,"paint")?,"layer paint")?},
            "setSolidColor"=>LayerCommand::SetSolidColor{id:id(args)?,color:json(arg(args,1,"rgba")?,"solid color RGBA")?},
            "setDepth"=>LayerCommand::SetDepth{id:id(args)?,depth:match args.get(1){None|Some(Value::Null)=>None,Some(value)=>Some(value.as_f32()?)}},
            "setClip" => LayerCommand::SetClip {
                id: id(args)?,
                clip: json(args.get(1).unwrap_or(&Value::Null), "clip")?,
            },
            "setGlyphCrops"=>LayerCommand::SetGlyphCrops{id:id(args)?,crops:json(arg(args,1,"crops")?,"positioned glyph crops")?},
            "setSourceCrop"=>LayerCommand::SetSourceCrop{id:id(args)?,crop:json(args.get(1).unwrap_or(&Value::Null),"source crop")?},
            "setViewportClip"=>LayerCommand::SetViewportClip{id:id(args)?,clip:json(args.get(1).unwrap_or(&Value::Null),"viewport clip")?},
            "rebindImage"=>LayerCommand::RebindImage{from:arg(args,0,"source asset")?.as_str()?.to_owned(),to:arg(args,1,"destination asset")?.as_str()?.to_owned()},
            "setFilter" => LayerCommand::SetFilter {
                id: id(args)?,
                filter: json(args.get(1).unwrap_or(&Value::Null), "filter")?,
            },
            "transition" => LayerCommand::Transition {
                transition: json(arg(args, 0, "transition")?, "transition")?,
            },
            "endTransition" => LayerCommand::EndTransition,
            "beginMotion" => LayerCommand::BeginMotion { id: id(args)?, track: json(arg(args,1,"track")?,"motion track")? },
            "beginSequence"=>LayerCommand::BeginSequence{id:id(args)?,spec:json(arg(args,1,"spec")?,"sequence spec")?},
            "sequence"=>LayerCommand::Sequence{id:id(args)?,operation:json(arg(args,1,"operation")?,"sequence operation")?},
            "beginExternalMotion"=>LayerCommand::BeginExternalMotion{id:id(args)?,driver:u32::try_from(arg(args,1,"driver")?.as_i64()?)?},
            "commitExternalMotion"=>LayerCommand::CommitExternalMotion{id:id(args)?,driver:u32::try_from(arg(args,1,"driver")?.as_i64()?)?,stamp:json(arg(args,2,"stamp")?,"external motion stamp")?,complete:arg(args,3,"complete")?.as_bool()?,pose:json(args.get(4).unwrap_or(&Value::Null),"external motion pose")?},
            "requestExternalMotionSkip"=>LayerCommand::RequestExternalMotionSkip{id:id(args)?,driver:u32::try_from(arg(args,1,"driver")?.as_i64()?)?,generation:arg(args,2,"generation")?.as_str()?.parse()?},
            "removeExternalMotion"=>LayerCommand::RemoveExternalMotion{id:id(args)?,driver:u32::try_from(arg(args,1,"driver")?.as_i64()?)?,generation:arg(args,2,"generation")?.as_str()?.parse()?},
            "setRect"=>LayerCommand::SetRect{id:id(args)?,rect:json(arg(args,1,"rect")?,"layer rectangle")?},
            "setMotionElapsed" => LayerCommand::SetMotionElapsed { id:id(args)?, property:json(arg(args,1,"property")?,"motion property")?, elapsed:u64::try_from(arg(args,2,"elapsed")?.as_i64()?)? },
            "endMotion" => LayerCommand::EndMotion { id:id(args)?, property:json(args.get(1).unwrap_or(&Value::Null),"motion property")?, finish:arg(args,2,"finish")?.as_bool()? },
            "beginCrossfade" => LayerCommand::BeginCrossfade { id: id(args)?, source: u32::try_from(arg(args, 1, "source")?.as_i64()?)?, duration_ms: u64::try_from(arg(args, 2, "durationMs")?.as_i64()?)?, rule: None, external: false },
            "beginCrossfadeEffect" => LayerCommand::BeginCrossfadeEffect {
                id: id(args)?, source: u32::try_from(arg(args,1,"source")?.as_i64()?)?,
                duration_ms: u64::try_from(arg(args,2,"durationMs")?.as_i64()?)?,
                effect: json(arg(args,3,"effect")?,"subtree transition effect")?, external: false,
            },
            "endCrossfade" => LayerCommand::EndCrossfade { id: id(args)? },
            "setCrossfadeElapsed" => LayerCommand::SetCrossfadeElapsed { id: id(args)?, elapsed_ms: u64::try_from(arg(args, 1, "elapsedMs")?.as_i64()?)? },
            _ => unreachable!(),
        };
        submit(
            cx,
            ServiceBatch {
                layers: vec![cmd],
                ..Default::default()
            },
        )?;
        Ok(Value::Null)
    }
}

// ---------------------------------------------------------------- Ui
pub struct UiClass;
fn ui_info() -> &'static ClassInfo {
    static I: OnceLock<ClassInfo> = OnceLock::new();
    I.get_or_init(|| ClassInfo {
        name: "Ui",
        doc: "Retained widgets (panel/label/button/toggle/slider/text_field) with focus, capture and modal routing.",
        properties: vec![
            PropertyInfo { name: "events", ty: T::List(Box::new(T::Map)), writable: false, doc: "This client's retained UI events: {widget:{owner,id},kind,value,menu_bar?}. The last 256 events are retained globally; use drainEvents to consume them." },
            PropertyInfo { name: "focus", ty: T::Any, writable: false, doc: "Focused widget or null." },
        ],
        methods: vec![
            m("drainSubtreeEvents",vec![("root",T::Int)],T::List(Box::new(T::Map)),"Consume only this client's retained events in an owned widget subtree, preserving all other deliveries."),
            m("drainEvents",vec![],T::List(Box::new(T::Map)),"Consume this client's retained events once, preserving other clients' events. Use this for action dispatch; events only reads a snapshot of the queue."),
            m("snapshotLayers",vec![("root",T::Optional(Box::new(T::Int)))],T::List(Box::new(T::Map)),"Freeze owned UI into independent logical LayerSpec records on the project canvas. Pass null for all owned UI, or a widget id for its subtree; current values, style and clip are preserved."),
            m("putTooltip",vec![("tooltip",T::Map)],T::Void,"Prepare font-measured bounds and register an owned plain single-line TooltipSpec; no native VM or pointer capture is required."),
            m("removeTooltip",vec![("id",T::Int)],T::Void,"Remove an owned tooltip and its active presentation."),
            m("showTooltip",vec![("id",T::Int),("position",T::List(Box::new(T::Number)))],T::Void,"Start or update a passive tooltip at logical pointer coordinates; shared UI owns its delay and lifetime."),
            m("hideTooltip",vec![("id",T::Optional(Box::new(T::Int)))],T::Void,"Hide one owned tooltip, or all of this client's tooltips with null."),
            m("setMenu",vec![("menu",T::Map)],T::Void,"Install a client-owned MenuSpec tree, independently of a native VM. Popups, radio groups and activation events are engine state."),
            m("removeMenu",vec![("id",T::Int)],T::Void,"Remove a client menu tree."),
            m("openMenu",vec![("id",T::Int),("item",T::Optional(Box::new(T::Int))),("position",T::Optional(Box::new(T::List(Box::new(T::Number)))))],T::Void,"Open a root submenu or a context popup at a logical canvas position."),
            m("closeMenu",vec![("id",T::Int)],T::Void,"Close this client's menu popups."),
            m("openDialog",vec![("dialog",T::Map)],T::Void,"Open an engine-drawn modal message dialog {id, title?, message, buttons:[{id,label}], default, cancel?, font, text_size?}; the choice arrives as a dialog_result event (value = button id)."),
            m("closeDialog",vec![("id",T::Int)],T::Void,"Close this client's open dialog without a result."),
            m("movePointerStepped",vec![("motion",T::Map)],T::Void,"Begin owner-scoped externally ticked f32 pointer motion {start,target,ticks}; each axis snaps within one absolute increment."),
            m("advancePointerMotion",vec![("ticks",T::Int)],T::Void,"Advance only this client's externally clocked pointer motion."),
            m("warpPointer",vec![("position",T::List(Box::new(T::Int)))],T::Void,"Ask the presenting host to move the OS pointer to a canvas position."),
            m("setMenuChecked",vec![("id",T::Int),("item",T::Int),("checked",T::Bool)],T::Void,"Update checked state with shared sibling radio-group semantics."),
            m("setMenuEnabled",vec![("id",T::Int),("item",T::Int),("enabled",T::Bool)],T::Void,"Enable or disable an owned menu item, closing invalid popup branches and canceling ineligible gestures."),
            m("put", vec![("widget", T::Map)], T::Void, "Insert/replace a widget spec {id, parent?, rect, kind, flow?, text?, slider_axis?:horizontal|vertical, focus_follows_pointer?:bool, ...}. Sliders use that axis for shared pointer capture, keyboard adjustment and fill."),
            m("remove", vec![("id", T::Int)], T::Void, "Remove a widget and its children."),
            m("setRect", vec![("id", T::Int), ("rect", T::List(Box::new(T::Number)))], T::Void, "Update owned widget geometry while retaining input and motion state."),
            m("setVisible", vec![("id", T::Int), ("visible", T::Bool)], T::Void, "Show/hide."),
            m("setEnabled", vec![("id", T::Int), ("enabled", T::Bool)], T::Void, "Enable/disable input."),
            m("setValue", vec![("id", T::Int), ("value", T::Number)], T::Void, "Toggle/slider value."),
            m("setHitMask", vec![("id", T::Int), ("mask", T::Optional(Box::new(T::Map)))], T::Void, "Bind an immutable WidgetHitMask coverage grid to pointer input, or clear it with null; keyboard focus remains independent."),
            m("setHitMaskGeometry", vec![("id",T::Int),("geometry",T::Map)],T::Void,"Update retained source-coverage mappings and union rectangles without copying pixels or resetting input capture."),
            m("setCursorVisible",vec![("visible",T::Bool)],T::Void,"Set engine cursor presentation visibility."),
            m("defineCursor",vec![("id",T::Int),("cursor",T::Map)],T::Void,"Define or replace a client cursor {frames:[{width,height,hotspot:[x,y],rgba:[bytes]}], steps:[[frame,ms]]} (edges 1..256, straight RGBA8; one 0 ms step for a still cursor)."),
            m("setCursor",vec![("cursor",T::Map)],T::Void,"Select the pointer shape: {kind:'standard', shape:'default'|'pointer'|'text'|'wait'|...} or {kind:'custom', id} for a cursor this client defined."),
            m("setCaptureScale",vec![("scale",T::Int)],T::Void,"Set the presentation screenshot magnification (1, 2 or 4) in client-owned state."),
            m("setFullscreen",vec![("enabled",T::Bool)],T::Void,"Request borderless desktop fullscreen. Headless hosts retain client-owned state; the desktop applies it at frame publication."),
            m("setWindowPolicy",vec![("decorated",T::Bool),("resizable",T::Bool)],T::Void,"Request desktop decorations and resizing through engine-owned client state. Headless hosts retain the request; the desktop applies it at frame publication."),
            m("beginWindowDrag",vec![],T::Void,"Request a native pointer-driven move of the presenting window; requires an active pointer gesture."),
            m("resetWindowShape",vec![],T::Void,"Restore the native window to its ordinary opaque rectangle."),
            m("setImeCursorArea",vec![("rect",T::List(Box::new(T::Int)))],T::Void,"Set IME candidate geometry in logical canvas pixels."),
            m("setTitle",vec![("text",T::String)],T::Void,"Set engine presentation title."),
            m("focusTextField", vec![("id", T::Int)], T::Void, "Focus an enabled, visible text field owned by this client."),
            m("insertText", vec![("text", T::String)], T::Void, "Insert committed Unicode at the active selection, or append in a plain field, up to max_length scalars."),
            m("setTextSelection", vec![("id", T::Int), ("start", T::Int), ("end", T::Int)], T::Void, "Enable caret editing and select a UTF-16 range in an owned field. End -1 extends to the end. Start -1 collapses at the caret."),
            m("backspace", vec![("id", T::Int)], T::Void, "Delete the active selection or previous grapheme in a range editor, or the final scalar in a plain field."),
            m("setText", vec![("id", T::Int), ("text", T::String), ("font", T::Optional(Box::new(T::String)))], T::Void, "Label/button text and optional font alias; null preserves the existing font."),
            m("beginMotion", vec![("id", T::Int), ("track", T::Map)], T::Void, "Animate widget x/y using a shared MotionTrackSpec; engine duration uses milliseconds, external duration uses caller units."),
            m("setMotionElapsed", vec![("id", T::Int), ("property", T::String), ("elapsed", T::Int)], T::Void, "Sample an external widget motion before engine hit testing."),
            m("endMotion", vec![("id", T::Int), ("property", T::Optional(Box::new(T::String))), ("finish", T::Bool)], T::Void, "Cancel one or all widget motion tracks, optionally applying their targets."),
            m("motionStatus", vec![("id", T::Int)], T::Map, "Current owned widget motion tracks and completion; a missing target fails."),
        ],
    })
}
impl Class for UiClass {
    fn info(&self) -> &ClassInfo {
        ui_info()
    }
    fn get(&self, cx: &mut EngineContext, _: ObjectId, p: &str) -> Result<Value> {
        let state = cx.state()?;
        let owner = state.client.0;
        let ui = &state.runtime.host.engine.ui;
        Ok(Value::from_json(match p {
            "events" => serde_json::to_value(
                ui.events
                    .iter()
                    .filter(|event| event.widget.owner == owner)
                    .collect::<Vec<_>>(),
            )?,
            "focus" => serde_json::to_value(ui.focus.filter(|focus| focus.owner == owner))?,
            _ => unreachable!(),
        }))
    }
    fn call(
        &self,
        cx: &mut EngineContext,
        _: ObjectId,
        method: &str,
        args: &[Value],
    ) -> Result<Value> {
        if method == "snapshotLayers" {
            let root=args.first().filter(|v|!matches!(v,Value::Null)).map(|v|u32::try_from(v.as_i64()?).map_err(anyhow::Error::from)).transpose()?;
            let state=cx.state()?;
            let layers=state.runtime.host.engine.ui.snapshot_layers(state.client.0,state.runtime.project.canvas,root)?;
            return Ok(Value::from_json(serde_json::to_value(layers)?));
        }
        if method == "putTooltip" {
            let tooltip=json(arg(args,0,"tooltip")?,"tooltip")?;
            let batch=ServiceBatch{ui:vec![UiCommand::PutTooltip{tooltip}],..Default::default()};
            let state=cx.state()?;
            state.runtime.host.submit_engine(state.client,1,&serde_json::to_vec(&batch)?)?;
            return Ok(Value::Null);
        }
        if method == "motionStatus" {
            let target = id(args)?;
            let state = cx.state()?;
            return Ok(Value::from_json(serde_json::to_value(
                state.runtime.host.engine.ui.motion_status(state.client, target)?
            )?));
        }
        if method == "drainSubtreeEvents" {
            let root=id(args)?;
            let state=cx.state()?;
            return Ok(Value::from_json(serde_json::to_value(state.runtime.host.engine.ui.drain_subtree_events(state.client.0,root))?));
        }
        if method == "drainEvents" {
            let state = cx.state()?;
            return Ok(Value::from_json(serde_json::to_value(
                state
                    .runtime
                    .host
                    .engine
                    .ui
                    .drain_events(state.client.0, None),
            )?));
        }
        let cmd = match method {
            "removeTooltip" => UiCommand::RemoveTooltip{id:id(args)?},
            "showTooltip" => UiCommand::ShowTooltip{id:id(args)?,position:json(arg(args,1,"position")?,"tooltip position")?},
            "hideTooltip" => UiCommand::HideTooltip{id:json(args.first().unwrap_or(&Value::Null),"tooltip id")?},
            "setMenu" => UiCommand::SetMenu {
                menu: json(arg(args, 0, "menu")?, "menu spec")?,
            },
            "removeMenu" => UiCommand::RemoveMenu { id: id(args)? },
            "openMenu" => UiCommand::OpenMenu {
                id: id(args)?,
                item: args
                    .get(1)
                    .filter(|v| !matches!(v, Value::Null))
                    .map(|v| u32::try_from(v.as_i64()?).context("menu item"))
                    .transpose()?,
                position: args
                    .get(2)
                    .filter(|v| !matches!(v, Value::Null))
                    .map(|v| json(v, "menu position"))
                    .transpose()?,
            },
            "closeMenu" => UiCommand::CloseMenu { id: id(args)? },
            "openDialog" => UiCommand::OpenDialog {
                help: None,
                dialog: json(arg(args, 0, "dialog")?, "dialog spec")?,
            },
            "closeDialog" => UiCommand::CloseDialog { id: id(args)? },
            "movePointerStepped" => UiCommand::MovePointerStepped {motion:json(arg(args,0,"motion")?,"stepped pointer motion")?},
            "advancePointerMotion" => UiCommand::AdvancePointerMotion {ticks:u32::try_from(arg(args,0,"ticks")?.as_i64()?)?},
            "warpPointer" => UiCommand::WarpPointer {
                position: json(arg(args, 0, "position")?, "pointer position")?,
            },
            "setMenuChecked" => UiCommand::SetMenuChecked {
                id: id(args)?,
                item: u32::try_from(arg(args, 1, "item")?.as_i64()?)?,
                checked: arg(args, 2, "checked")?.as_bool()?,
            },
            "setMenuEnabled" => UiCommand::SetMenuEnabled {
                id: id(args)?,
                item: u32::try_from(arg(args,1,"item")?.as_i64()?)?,
                enabled: arg(args,2,"enabled")?.as_bool()?,
            },
            "put" => UiCommand::Put {
                widget: json(arg(args, 0, "widget")?, "widget spec")?,
            },
            "remove" => UiCommand::Remove { id: id(args)? },
            "beginMotion" => UiCommand::BeginMotion { id: id(args)?, track: json(arg(args,1,"track")?,"motion track")? },
            "setMotionElapsed" => UiCommand::SetMotionElapsed { id:id(args)?, property:json(arg(args,1,"property")?,"motion property")?, elapsed:u64::try_from(arg(args,2,"elapsed")?.as_i64()?)? },
            "endMotion" => UiCommand::EndMotion { id:id(args)?, property:json(args.get(1).unwrap_or(&Value::Null),"motion property")?, finish:arg(args,2,"finish")?.as_bool()? },
            "setRect" => UiCommand::SetRect {id:id(args)?,rect:json(arg(args,1,"rect")?,"widget rectangle")?},
            "setVisible" => UiCommand::SetVisible {
                id: id(args)?,
                visible: arg(args, 1, "visible")?.as_bool()?,
            },
            "setEnabled" => UiCommand::SetEnabled {
                id: id(args)?,
                enabled: arg(args, 1, "enabled")?.as_bool()?,
            },
            "setValue" => UiCommand::SetValue {
                id: id(args)?,
                value: arg(args, 1, "value")?.as_f32()?,
            },
            "setHitMask" => UiCommand::SetHitMask {
                id: id(args)?,
                mask: json(arg(args,1,"mask")?,"widget hit mask")?,
            },
            "setHitMaskGeometry" => UiCommand::SetHitMaskGeometry {
                id:id(args)?,geometry:json(arg(args,1,"geometry")?,"widget hit geometry")?,
            },
            "defineCursor" => UiCommand::DefineCursor {
                id: id(args)?,
                cursor: json(arg(args, 1, "cursor")?, "cursor spec")?,
            },
            "setCursor" => UiCommand::SetCursor {
                cursor: json(arg(args, 0, "cursor")?, "cursor selection")?,
            },
            "setCursorVisible" => UiCommand::SetCursorVisible {
                visible: arg(args, 0, "visible")?.as_bool()?,
            },
            "setCaptureScale" => UiCommand::SetCaptureScale {scale: id(args)?},
            "setFullscreen" => UiCommand::SetFullscreen{enabled:arg(args,0,"enabled")?.as_bool()?},
            "setWindowPolicy" => UiCommand::SetWindowPolicy{decorated:arg(args,0,"decorated")?.as_bool()?,resizable:arg(args,1,"resizable")?.as_bool()?},
            "beginWindowDrag" => UiCommand::BeginWindowDrag{},
            "resetWindowShape" => UiCommand::ResetWindowShape{},
            "setImeCursorArea" => UiCommand::SetImeCursorArea{rect:json(arg(args,0,"rect")?,"IME cursor rectangle")?},
            "setTitle" => UiCommand::SetTitle {
                text: arg(args, 0, "text")?.as_str()?.into(),
            },
            "focusTextField" => UiCommand::Focus { id: id(args)? },
            "insertText" => UiCommand::InsertText {
                text: arg(args, 0, "text")?.as_str()?.to_owned(),
            },
            "backspace" => UiCommand::Backspace { id: id(args)? },
            "setTextSelection" => UiCommand::SetTextSelection { id:id(args)?,
                start:arg(args,1,"start")?.as_i64()?, end:arg(args,2,"end")?.as_i64()? },
            "setText" => UiCommand::SetText {
                id: id(args)?,
                text: arg(args, 1, "text")?.as_str()?.to_owned(),
                font: args
                    .get(2)
                    .filter(|v| !matches!(v, Value::Null))
                    .map(|v| v.as_str().map(str::to_owned))
                    .transpose()?,
            },
            _ => unreachable!(),
        };
        submit(
            cx,
            ServiceBatch {
                ui: vec![cmd],
                ..Default::default()
            },
        )?;
        Ok(Value::Null)
    }
}

// ---------------------------------------------------------------- Audio
pub struct AudioClass;
fn audio_info() -> &'static ClassInfo {
    static I: OnceLock<ClassInfo> = OnceLock::new();
    I.get_or_init(|| ClassInfo {
        name: "Audio",
        doc: "Voice channels mixed by the host audio device (BGM/SE/voice are channel conventions).",
        properties: vec![],
        methods: vec![
            m("play", vec![("channel", T::Int), ("voice", T::Map)], T::Void, "Play {asset, looping?, gain?: 0..=1} on a channel, replacing it."),
            m("stop", vec![("channel", T::Int)], T::Void, "Stop a channel."),
            m("playAt", vec![("channel", T::Int), ("voice", T::Map), ("where", T::Map)], T::Void,
                "Positional voice: where {position?: [x,y,z], follow?: Entity, radius?: 20, min_distance?: 1}; gain falls off with camera distance."),
        ],
    })
}
impl Class for AudioClass {
    fn info(&self) -> &ClassInfo {
        audio_info()
    }
    fn get(&self, _: &mut EngineContext, _: ObjectId, p: &str) -> Result<Value> {
        bail!("Audio has no property {p}")
    }
    fn call(
        &self,
        cx: &mut EngineContext,
        _: ObjectId,
        method: &str,
        args: &[Value],
    ) -> Result<Value> {
        let channel = u32::try_from(arg(args, 0, "channel")?.as_i64()?)?;
        if method == "playAt" {
            let w = arg(args, 2, "where")?;
            let follow = match w.field("follow") {
                Some(e) => {
                    let oid = e.as_object()?;
                    Some(
                        cx.state()?
                            .objects
                            .get(oid)?
                            .payload
                            .field("id")
                            .context("entity id")?
                            .as_i64()? as u32,
                    )
                }
                None => None,
            };
            let spatial = crate::systems::Spatial {
                gain: arg(args, 1, "voice")?
                    .field("gain")
                    .map(Value::as_f32)
                    .transpose()?
                    .unwrap_or(1.),
                position: w
                    .field("position")
                    .map(Value::as_vec3)
                    .transpose()?
                    .unwrap_or_default(),
                follow,
                min_distance: w
                    .field("min_distance")
                    .map(Value::as_f32)
                    .transpose()?
                    .unwrap_or(1.),
                radius: w
                    .field("radius")
                    .map(Value::as_f32)
                    .transpose()?
                    .unwrap_or(20.),
                applied: u16::MAX,
            };
            anyhow::ensure!(
                spatial.radius > spatial.min_distance && spatial.min_distance >= 0.,
                "radius must exceed min_distance"
            );
            // Start silent; the spatial system sets the gain this frame.
            let mut voice = arg(args, 1, "voice")?.clone();
            if let Value::Map(m) = &mut voice {
                m.insert("gain".into(), Value::Float(0.));
            }
            self.call(
                cx,
                ObjectId(0),
                "play",
                &[Value::Int(channel.into()), voice],
            )?;
            cx.state()?.audio.voices.insert(channel, spatial);
            return Ok(Value::Null);
        }
        let cmd = match method {
            "play" => {
                let v = arg(args, 1, "voice")?;
                let asset = v.field("asset").context("voice.asset")?.as_str()?;
                let gain = v
                    .field("gain")
                    .map(Value::as_f64)
                    .transpose()?
                    .unwrap_or(1.);
                anyhow::ensure!((0.0..=1.0).contains(&gain), "gain must be 0..=1");
                Command::PlayAudio {
                    channel,
                    voice: AudioVoice {
                        asset: VfsPath::new(Mount::Asset, asset)
                            .map_err(|e| anyhow::anyhow!("{asset}: {e}"))?,
                        looping: v
                            .field("looping")
                            .map(Value::as_bool)
                            .transpose()?
                            .unwrap_or(false),
                        gain_milli: (gain * 1000.).round() as u16,
                    },
                }
            }
            "stop" => Command::StopAudio { channel },
            _ => unreachable!(),
        };
        let s = cx.state()?;
        let client = s.client;
        s.runtime
            .host
            .submit(client, &[cmd])
            .map_err(|e| anyhow::anyhow!("audio: {e}"))?;
        Ok(Value::Null)
    }
}

// ---------------------------------------------------------------- Save
pub struct SaveClass;
impl Class for SaveClass {
    fn info(&self) -> &ClassInfo {
        crate::save_api::info()
    }
    fn get(&self, _: &mut EngineContext, _: ObjectId, _: &str) -> Result<Value> {
        unreachable!()
    }
    fn call(
        &self,
        cx: &mut EngineContext,
        _: ObjectId,
        method: &str,
        args: &[Value],
    ) -> Result<Value> {
        crate::save_api::call(cx, method, args)
    }
}

// ---------------------------------------------------------------- Input
/// Named action bindings (session configuration, not saved).
#[derive(Default)]
pub struct ActionMap {
    pub bindings: std::collections::BTreeMap<String, u64>,
    pub previous_down: u64,
    pub previous_pointer: (i32, i32),
}
pub struct InputClass;
fn input_info() -> &'static ClassInfo {
    static I: OnceLock<ClassInfo> = OnceLock::new();
    I.get_or_init(|| ClassInfo {
        name: "Input",
        doc: "Action maps over keyboard/mouse buttons: bind('jump', ['space']), isDown, pressed, axis.",
        properties: vec![
            PropertyInfo { name: "pointer", ty: T::List(Box::new(T::Int)), writable: false, doc: "Pointer position in canvas pixels." },
            PropertyInfo { name: "pointerDelta", ty: T::List(Box::new(T::Int)), writable: false, doc: "Pointer motion since the previous frame." },
            PropertyInfo { name: "keys", ty: T::List(Box::new(T::String)), writable: false, doc: "Bindable key names." },
        ],
        methods: vec![
            m("bind", vec![("action", T::String), ("keys", T::List(Box::new(T::String)))], T::Void, "Bind an action to one or more keys (replaces previous)."),
            m("isDown", vec![("action", T::String)], T::Bool, "Any bound key held this frame."),
            m("pressed", vec![("action", T::String)], T::Bool, "Any bound key went down this frame."),
            m("axis", vec![("negative", T::String), ("positive", T::String)], T::Number, "-1, 0 or 1 from two actions."),
        ],
    })
}
impl Class for InputClass {
    fn info(&self) -> &ClassInfo {
        input_info()
    }
    fn get(&self, cx: &mut EngineContext, _: ObjectId, p: &str) -> Result<Value> {
        let s = cx.state()?;
        let i = s.input;
        Ok(match p {
            "pointer" => Value::List(vec![
                Value::Int(i.pointer_x.into()),
                Value::Int(i.pointer_y.into()),
            ]),
            "pointerDelta" => Value::List(vec![
                Value::Int((i.pointer_x - s.actions.previous_pointer.0).into()),
                Value::Int((i.pointer_y - s.actions.previous_pointer.1).into()),
            ]),
            "keys" => Value::List(
                crysirror_core::service::buttons::NAMES
                    .iter()
                    .map(|(n, _)| Value::Str((*n).into()))
                    .collect(),
            ),
            _ => unreachable!(),
        })
    }
    fn call(
        &self,
        cx: &mut EngineContext,
        _: ObjectId,
        method: &str,
        args: &[Value],
    ) -> Result<Value> {
        let s = cx.state()?;
        let mask = |s: &crate::EngineState, a: &str| -> Result<u64> {
            s.actions
                .bindings
                .get(a)
                .copied()
                .with_context(|| format!("action '{a}' is not bound"))
        };
        let down = s.input.buttons_down | s.input.buttons_pressed;
        Ok(match method {
            "bind" => {
                let action = arg(args, 0, "action")?.as_str()?.to_owned();
                let Value::List(keys) = arg(args, 1, "keys")? else {
                    bail!("keys must be a list")
                };
                let mut bits = 0;
                for k in keys {
                    let k = k.as_str()?;
                    bits |= crysirror_core::service::buttons::NAMES
                        .iter()
                        .find(|(n, _)| *n == k)
                        .map(|(_, b)| *b)
                        .with_context(|| format!("unknown key '{k}'"))?;
                }
                s.actions.bindings.insert(action, bits);
                Value::Null
            }
            "isDown" => (down & mask(s, arg(args, 0, "action")?.as_str()?)? != 0).into(),
            "pressed" => {
                let m = mask(s, arg(args, 0, "action")?.as_str()?)?;
                ((s.input.buttons_pressed & m != 0)
                    || (down & m != 0 && s.actions.previous_down & m == 0))
                    .into()
            }
            "axis" => {
                let n = down & mask(s, arg(args, 0, "negative")?.as_str()?)? != 0;
                let p = down & mask(s, arg(args, 1, "positive")?.as_str()?)? != 0;
                Value::Float(f64::from(i32::from(p) - i32::from(n)))
            }
            _ => unreachable!(),
        })
    }
}
