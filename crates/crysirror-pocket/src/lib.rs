// SPDX-License-Identifier: MPL-2.0
//! PocketJS bundles. Each overlay owns its VM, command
//! queues and UI tree. No script can open a file or call another client.
//! The owner advances one frame at a time and takes a plain RGBA resource.
mod fonts;
mod quickjs;
use anyhow::{Result, anyhow, ensure};
use boa_engine::{
    Context, JsData, JsNativeError, JsResult, JsValue, NativeFunction, Source, js_string,
    object::builtins::JsUint8Array, property::Attribute,
};
use boa_gc::{Finalize, Trace};
pub use fonts::{Glyph, Rasterizer};
use pocket_package::bundle::{Bundle, section};
use pocket_runtime::{OpArg, OpContext, OpResult};
use pocketjs_core::Ui;
use std::{cell::RefCell, collections::VecDeque};

const MAX_MAIL: usize = 1 << 20;
#[derive(Default)]
struct Mail {
    open: bool,
    input: Vec<u8>,
    output: VecDeque<String>,
    queued: usize,
}

// The native state stores byte strings and PocketJS nodes only. It has
// no handles into Boa's garbage-collected heap.
#[derive(Trace, Finalize, JsData)]
struct Host {
    #[unsafe_ignore_trace]
    ops: OpContext,
    #[unsafe_ignore_trace]
    mail: RefCell<Mail>,
    #[unsafe_ignore_trace]
    fonts: RefCell<Option<fonts::Fonts>>,
}

fn invalid() -> boa_engine::JsError {
    JsNativeError::typ()
        .with_message("invalid Pocket operation")
        .into()
}

fn dispatch(_: &JsValue, args: &[JsValue], cx: &mut Context) -> JsResult<JsValue> {
    let op = args.first().ok_or_else(invalid)?.to_u32(cx)? as u16;
    let args = args.get(1..).ok_or_else(invalid)?;
    if args.len() > 16 || args.len() % 2 != 0 {
        return Err(invalid());
    }
    let mut blobs = Vec::new();
    for pair in args.chunks_exact(2) {
        if pair[0].as_number() == Some(2.) {
            let bytes = JsUint8Array::from_object(pair[1].as_object().ok_or_else(invalid)?)?;
            if bytes.length(cx)? > 16 * 1024 * 1024 {
                return Err(invalid());
            }
            blobs.push(bytes.iter(cx).collect::<Vec<_>>());
        }
    }
    let mut iter = blobs.iter();
    let mut values = Vec::new();
    for pair in args.chunks_exact(2) {
        values.push(match pair[0].as_number() {
            Some(0.) => OpArg::Integer(pair[1].as_number().ok_or_else(invalid)? as i64),
            Some(1.) => OpArg::Real(pair[1].as_number().ok_or_else(invalid)?),
            Some(2.) => OpArg::Bytes(iter.next().ok_or_else(invalid)?),
            _ => return Err(invalid()),
        });
    }
    let state = cx.get_data::<Host>().ok_or_else(invalid)?;
    let result = invoke(state, op, &values)
        .map_err(|e| JsNativeError::error().with_message(e.to_string()))?;
    Ok(match result {
        OpResult::None => JsValue::undefined(),
        OpResult::Integer(v) => JsValue::from(v as f64),
        OpResult::Real(v) => JsValue::from(v),
        OpResult::Bytes(v) => JsUint8Array::from_iter(v, cx)?.into(),
    })
}

fn invoke(state: &Host, op: u16, values: &[OpArg<'_>]) -> Result<OpResult> {
    let prepare = || -> Result<()> {
        if let Some(fonts) = state.fonts.borrow_mut().as_mut() {
            let mut core = state
                .ops
                .core_mut()
                .map_err(|_| anyhow!("invalid Pocket operation"))?;
            fonts.prepare(&mut core.ui, op, values);
        }
        Ok(())
    };
    if matches!(op, 7 | 8 | 16 | 43) {
        prepare()?
    }
    let result = match (op, values) {
        (30, [OpArg::Bytes(service)]) => {
            let mut m = state.mail.borrow_mut();
            m.open = *service == b"pocket.overlay";
            OpResult::Integer(i64::from(m.open))
        }
        (31, []) => {
            let mut m = state.mail.borrow_mut();
            if !m.open || m.input.is_empty() {
                OpResult::None
            } else {
                OpResult::Bytes(std::mem::take(&mut m.input))
            }
        }
        (32, [OpArg::Bytes(data)]) => {
            let mut m = state.mail.borrow_mut();
            if m.queued + data.len() > MAX_MAIL || m.output.len() >= 1024 {
                return Err(anyhow!("invalid Pocket operation"));
            }
            let line =
                std::str::from_utf8(data).map_err(|_| anyhow!("invalid Pocket operation"))?;
            m.queued += data.len();
            m.output.push_back(line.into());
            OpResult::None
        }
        _ => state
            .ops
            .dispatch(op, values)
            .map_err(|e| anyhow!("Pocket op {op}: {e:?}"))?,
    };
    if matches!(op, 5 | 6) {
        prepare()?
    }
    Ok(result)
}
fn js_error(e: boa_engine::JsError) -> anyhow::Error {
    anyhow!("PocketJS: {e}")
}

enum Guest {
    Boa(Context),
    QuickJs(Box<quickjs::Guest>),
}
pub struct Overlay {
    guest: Guest,
    size: [u32; 2],
}
impl Overlay {
    pub fn load(bytes: &[u8], size: [u32; 2], platform: &str) -> Result<Self> {
        Self::load_with_fonts(bytes, size, platform, None)
    }
    pub fn load_with_fonts(
        bytes: &[u8],
        size: [u32; 2],
        platform: &str,
        rasterizer: Option<Rasterizer>,
    ) -> Result<Self> {
        ensure!(bytes.len() <= 32 * 1024 * 1024, "Pocket bundle size limit");
        ensure!(
            size.iter().all(|v| (1..=4096).contains(v)),
            "invalid overlay size"
        );
        let bundle = Bundle::parse(bytes, false).map_err(|e| anyhow!("Pocket package: {e:?}"))?;
        ensure!(
            bundle.host_abi == 12,
            "unsupported Pocket ABI {}",
            bundle.host_abi
        );
        let section = |tag| {
            bundle
                .section(tag)
                .map_err(|e| anyhow!("Pocket section: {e:?}"))
        };
        let program = quickjs::select(section(section::JS)?, section(section::BYTECODE)?, "UI")?
            .ok_or_else(|| anyhow!("Pocket package needs UI code"))?;
        let worker_source = section(section::WORKER_JS)?;
        let worker = quickjs::select(worker_source, section(section::WORKER_BYTECODE)?, "worker")?;
        let declared =
            pocket_package::plan_facts::worker_declared(section(section::PLAN)?.unwrap_or(b"{}"))
                .map_err(|e| anyhow!("Pocket worker plan: {e:?}"))?;
        ensure!(
            declared == worker.is_some(),
            "Pocket worker section mismatch"
        );
        if let Some(source) = worker_source {
            ensure!(
                source.len() >= 2 && source.last() == Some(&0),
                "invalid Pocket worker source"
            );
        }
        let mut ui = Ui::new();
        ui.set_viewport(size[0] as f32, size[1] as f32);
        ui.set_texture_budget(32 * 1024 * 1024);
        let ops = OpContext::from_ui(ui);
        let supported: Vec<_> = (1u16..=61)
            .filter(|op| ops.supports_op(*op) || (30..=32).contains(op))
            .collect();
        let mut environment = serde_json::json!({"host":platform,"hostAbi":12,"tickHz":60,"viewport":{"w":size[0],"h":size[1]}});
        if let Some(pak) = section(section::PAK)?.filter(|p| !p.is_empty()) {
            let registry = ops
                .install_assets(pak)
                .map_err(|e| anyhow!("Pocket assets: {e:?}"))?;
            environment["textures"] = registry
                .textures
                .iter()
                .map(|t| serde_json::json!({"name":t.name,"handle":t.handle}))
                .collect();
            environment["sprites"] = registry.sprites.iter().map(|t|serde_json::json!({"name":t.name,"handle":t.handle,"columns":t.columns,"frames":t.frames,"step":t.step})).collect();
        }
        let host = Host {
            ops,
            mail: RefCell::default(),
            fonts: RefCell::new(rasterizer.map(fonts::Fonts::new)),
        };
        let init = format!(
            r#"(function(dispatch,env,ids){{
            {}
            {}
            env.pak=globalThis.__assets;
            mountUi({{supportsOp:id=>ids.includes(id),dispatch(id,args){{
                const inputs=[];
                for(const a of args) inputs.push(a.kind==="integer"?0:a.kind==="real"?1:2,a.value);
                const value=dispatch(id,...inputs);
                const descriptor=UI_DESCRIPTORS.find(d=>d.id===id);
                const kind=value===undefined?"none":typeof value==="number"?(descriptor.result==="real"?"real":"integer"):"bytes";
                return {{kind,value}};
            }}}},env);
        }})(__dispatch,{environment},{supported:?}); delete globalThis.__assets; delete globalThis.__dispatch;"#,
            include_str!("../bindings/ui-descriptors.js").replace("export const ", "const "),
            include_str!("../bindings/generated-ui.js")
                .lines()
                .filter(|line| !line.starts_with("import ") && !line.starts_with("export {"))
                .collect::<Vec<_>>()
                .join("\n")
                .replace("export function ", "function ")
        );
        let guest = if let (quickjs::Program::Source(source), None) = (program, worker) {
            let mut context = Context::default();
            context
                .runtime_limits_mut()
                .set_loop_iteration_limit(1_000_000);
            context.runtime_limits_mut().set_recursion_limit(128);
            context.runtime_limits_mut().set_stack_size_limit(8192);
            context.insert_data(host);
            context
                .register_global_builtin_callable(
                    js_string!("__dispatch"),
                    1,
                    NativeFunction::from_fn_ptr(dispatch),
                )
                .map_err(js_error)?;
            if let Some(pak) = section(section::PAK)? {
                let data =
                    JsUint8Array::from_iter(pak.iter().copied(), &mut context).map_err(js_error)?;
                context
                    .register_global_property(js_string!("__assets"), data, Attribute::all())
                    .map_err(js_error)?;
            }
            context.eval(Source::from_bytes(&init)).map_err(js_error)?;
            context.eval(Source::from_bytes(source)).map_err(js_error)?;
            Guest::Boa(context)
        } else {
            Guest::QuickJs(Box::new(quickjs::Guest::new(
                host,
                &init,
                section(section::PAK)?,
                program,
                worker,
            )?))
        };
        Ok(Self { guest, size })
    }
    fn host(&self) -> &Host {
        match &self.guest {
            Guest::Boa(cx) => cx.get_data::<Host>().expect("overlay owns its context"),
            Guest::QuickJs(vm) => vm.host(),
        }
    }
    pub fn post(&mut self, line: &str) -> Result<()> {
        let mut m = self.host().mail.borrow_mut();
        ensure!(
            line.len() < MAX_MAIL && m.input.len() + line.len() < MAX_MAIL,
            "Pocket inbox full"
        );
        m.input.extend_from_slice(line.as_bytes());
        m.input.push(b'\n');
        Ok(())
    }
    pub fn receive(&mut self) -> Option<String> {
        let mut m = self.host().mail.borrow_mut();
        let line = m.output.pop_front()?;
        m.queued -= line.len();
        Some(line)
    }
    pub fn tick(
        &mut self,
        buttons: u32,
        pointer: Option<(f64, f64, bool)>,
        transparent: bool,
    ) -> Result<Vec<u8>> {
        let point=pointer.map(|(x,y,down)|serde_json::json!({"surface":0,"x":x,"y":y,"buttons":u32::from(down),"scrollX":0,"scrollY":0})).unwrap_or_default();
        let frame = format!(
            "if(typeof frame === 'function') frame({buttons},0,[],[],[],0,[],null,[],{point},[]);"
        );
        match &mut self.guest {
            Guest::Boa(cx) => {
                cx.eval(Source::from_bytes(&frame)).map_err(js_error)?;
            }
            Guest::QuickJs(vm) => vm.tick(&frame)?,
        }
        let mut state = self
            .host()
            .ops
            .core_mut()
            .map_err(|e| anyhow!("Pocket frame: {e:?}"))?;
        let ui = &mut state.ui;
        ui.tick();
        ui.draw();
        let mut pixels = vec![0; self.size[0] as usize * self.size[1] as usize * 4];
        let words = &ui.current_draw_list().words;
        if transparent {
            pocket_raster::render_scaled_premultiplied(ui, words, &mut pixels, 1);
            for p in pixels.chunks_exact_mut(4) {
                let a = p[3] as u32;
                if a > 0 && a < 255 {
                    for v in &mut p[..3] {
                        *v = ((u32::from(*v) * 255 + a / 2) / a).min(255) as u8;
                    }
                }
            }
        } else {
            pocket_raster::render(ui, words, &mut pixels);
        }
        Ok(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocket_package::{bundle::fnv1a64, package_format::*};
    fn bundle(parts: &[(u32, &[u8])]) -> Vec<u8> {
        let mut data = vec![0; 64 + parts.len() * 16];
        for (offset, n) in [
            (0, BUNDLE_MAGIC),
            (4, BUNDLE_VERSION),
            (8, 12),
            (12, parts.len() as u32),
        ] {
            data[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
        }
        data[16..24].copy_from_slice(
            &fnv1a64(&parts.iter().map(|x| x.1).collect::<Vec<_>>()).to_le_bytes(),
        );
        for (index, &(tag, bytes)) in parts.iter().enumerate() {
            let base = 64 + 16 * index;
            let start = data.len() as u32;
            for (offset, n) in [
                (base, tag),
                (base + 8, start),
                (base + 12, bytes.len() as u32),
            ] {
                data[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
            }
            data.extend_from_slice(bytes);
            data.resize(data.len().next_multiple_of(16), 0);
        }
        data.extend_from_slice(&fnv1a64(&[&data]).to_le_bytes());
        data
    }
    fn package(script: &str) -> Vec<u8> {
        bundle(&[(SECTION_JS, script.as_bytes())])
    }
    #[test]
    fn mixed_program_uses_nul_terminated_source_and_rejects_bad_envelopes() {
        let js = b"ui.svcOpen('pocket.overlay');ui.svcSend('from source');\0";
        let envelope = pocket_package::bytecode::encode(&[42; 32], &[1, 2, 3, 4]);
        let load = |parts: &[(u32, &[u8])]| Overlay::load(&bundle(parts), [64, 32], "krkrz");
        let mut ui = load(&[(SECTION_JS, js), (SECTION_BYTECODE, &envelope)]).unwrap();
        assert_eq!(ui.receive().as_deref(), Some("from source"));
        assert_eq!(ui.receive(), None);
        let only = load(&[(SECTION_BYTECODE, &envelope)]).err().unwrap();
        assert!(only.to_string().contains("bytecode-only"));
        for tag in [SECTION_BYTECODE, SECTION_WORKER_BYTECODE] {
            let bad = load(&[(SECTION_JS, js), (tag, &envelope[..47])])
                .err()
                .unwrap();
            assert!(bad.to_string().contains("Truncated"), "{bad}");
        }
    }
    #[test]
    fn bytecode_layout_pointer_and_worker() {
        let code = |data: &[u8]| pocket_package::bytecode::encode(&quickjs::ABI, data);
        let ui = code(include_bytes!("../guest/ui.bc"));
        let worker = code(include_bytes!("../guest/worker.bc"));
        let plan =
            br#"{"domains":{"worker":{"entry":"worker.ts"}},"features":{"runtime.worker":true}}"#;
        for parts in [
            vec![(SECTION_BYTECODE, ui.as_slice())],
            vec![
                (SECTION_PLAN, plan.as_slice()),
                (SECTION_BYTECODE, ui.as_slice()),
                (SECTION_WORKER_BYTECODE, worker.as_slice()),
            ],
        ] {
            let mut vm = Overlay::load(&bundle(&parts), [64, 32], "krkrz").unwrap();
            vm.post("abc").unwrap();
            let pixels = vm.tick(64, Some((22., 33., true)), true).unwrap();
            assert_eq!(vm.receive().as_deref(), Some("abc64:22"));
            assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
            assert_eq!(&pixels[48..52], &[0; 4]);
            assert_eq!(&pixels[64 * 8 * 4..][..4], &[0; 4]);
            let pixels = vm.tick(0, Some((22., 33., false)), true).unwrap();
            assert_eq!(&pixels[..4], &[0, 255, 0, 255]);
            assert_eq!(
                vm.receive().as_deref(),
                (parts.len() > 1).then_some("worker=65")
            );
        }
        for bytes in [vec![24], vec![25, 0, 0]] {
            assert!(
                Overlay::load(
                    &bundle(&[(SECTION_BYTECODE, &code(&bytes))]),
                    [64, 32],
                    "test"
                )
                .is_err()
            );
        }
        assert!(
            Overlay::load(
                &bundle(&[(SECTION_BYTECODE, &ui), (SECTION_WORKER_BYTECODE, &worker)]),
                [64, 32],
                "test"
            )
            .is_err()
        );
    }
    #[test]
    fn worker_source_fallback_and_fault_isolation() {
        let ui = pocket_package::bytecode::encode(&quickjs::ABI, include_bytes!("../guest/ui.bc"));
        let foreign =
            pocket_package::bytecode::encode(&[0; 32], include_bytes!("../guest/worker.bc"));
        let plan =
            br#"{"domains":{"worker":{"entry":"worker.ts"}},"features":{"runtime.worker":true}}"#;
        let load = |worker: Option<&[u8]>| {
            let mut parts = vec![
                (SECTION_PLAN, plan.as_slice()),
                (SECTION_BYTECODE, ui.as_slice()),
            ];
            if let Some(worker) = worker {
                parts.push((SECTION_WORKER_JS, worker));
            }
            parts.push((SECTION_WORKER_BYTECODE, &foreign));
            Overlay::load(&bundle(&parts), [64, 32], "krkrz")
        };
        let failure = load(None).err().unwrap().to_string();
        assert!(failure.contains("worker bytecode-only"), "{failure}");
        let mut a = load(Some(
            concat!(include_str!("../guest/worker.js"), "\0").as_bytes(),
        ))
        .unwrap();
        let mut b = load(Some(b"globalThis.__pocketWorkerTurn=()=>{for(;;){}};\0")).unwrap();
        a.post("active").unwrap();
        a.tick(4, Some((2., 3., true)), true).unwrap();
        assert_eq!(a.receive().as_deref(), Some("active4:2"));
        let failure = b.tick(0, None, true).unwrap_err().to_string();
        assert!(failure.contains("fuel"), "{failure}");
        assert!(
            b.tick(0, None, true)
                .unwrap_err()
                .to_string()
                .contains("stopped")
        );
        a.tick(0, None, true).unwrap();
        assert_eq!(a.receive().as_deref(), Some("worker=5"));
    }

    #[test]
    fn overlay_dynamic_glyphs() {
        let b =
            package(r#"ui.svcOpen("pocket.overlay");ui.svcSend(String(ui.measureText("字a",0)));"#);
        let draw = |ch| {
            Some(Glyph {
                advance: if ch == '字' { 16 } else { 8 },
                origin: [1, 2],
                width: 2,
                coverage: vec![255; 4],
            })
        };
        let mut ui = Overlay::load_with_fonts(&b, [64, 32], "test", Some(Box::new(draw))).unwrap();
        assert_eq!(ui.receive().as_deref(), Some("24"));
        let state = ui.host().ops.core_mut().unwrap();
        let atlas = state.ui.font_atlas(0).unwrap();
        assert_eq!(atlas.lookup('字' as u32), Some((1, 16)));
    }
    #[test]
    fn overlay_input_and_pixels() {
        let b = package(
            r#"ui.svcOpen("pocket.overlay");globalThis.frame=(buttons,a,b,c,d,e,f,g,h,p)=>{
            ui.svcSend(ui.svcPoll()+buttons+":"+p.x);
            ui.setProp(1,64,0xff0000ff);
        };"#,
        );
        let mut ui = Overlay::load(&b, [64, 32], "test").unwrap();
        ui.post("日本").unwrap();
        let frame = ui.tick(64, Some((12., 3., true)), false).unwrap();
        assert_eq!(ui.receive().as_deref(), Some("日本\n64:12"));
        assert_eq!(&frame[..4], &[255, 0, 0, 255]);
        assert!(Overlay::load(&b[..b.len() - 1], [64, 32], "test").is_err());
    }
}
