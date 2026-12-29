// SPDX-License-Identifier: MPL-2.0
//! Offline synthetic tests covering Unity 2020–6000.7 API families added to
//! close pre-Unity-7 coverage gaps: VFX 6000.x, BatchRendererGroup v2,
//! RayTracing (`UnityEngine.Rendering.*`), GraphicsStateCollection,
//! TextureMipmapLimitGroups, AudioRandomContainer, ArticulationBody reduced-
//! space dynamics, and LowLevelPhysics2D.
use crate::managed::{Fields, Value as Field};
use crate::native::{bind, session};
use crysirror_dotnet::clr::{
    Assembly, MethodHandle, Runtime, RuntimeConfig, Value,
    metadata::{AssemblyReference, FieldDef, MethodDef, MethodSig, TypeDef, TypeRef, TypeSig},
    value::ManagedByRef,
};
use glam::Vec3;

const CORLIB_REF: u32 = 0x2300_0001;
const VALUETYPE_REF: u32 = 0x0100_0001;
const OBJECT_REF: u32 = 0x0100_0002;

struct SyntheticBuilder {
    asm: Assembly,
    next_type: u32,
    next_field: u32,
    next_method: u32,
}

impl SyntheticBuilder {
    fn new(name: &str) -> Self {
        let mut asm = Assembly::metadata_only(name);
        asm.references.push(AssemblyReference {
            token: CORLIB_REF,
            name: "mscorlib".into(),
            version: [4, 0, 0, 0],
            culture: String::new(),
            flags: 0,
            public_key_or_token: vec![0xb7, 0x7a, 0x5c, 0x56, 0x19, 0x34, 0xe0, 0x89],
            hash_value: Vec::new(),
        });
        asm.type_refs.push(TypeRef {
            token: VALUETYPE_REF,
            scope: CORLIB_REF,
            namespace: "System".into(),
            name: "ValueType".into(),
        });
        asm.type_refs.push(TypeRef {
            token: OBJECT_REF,
            scope: CORLIB_REF,
            namespace: "System".into(),
            name: "Object".into(),
        });
        Self {
            asm,
            next_type: 0x0200_0002,
            next_field: 0x0400_0001,
            next_method: 0x0600_0001,
        }
    }

    fn add_type(
        &mut self,
        ns: &str,
        name: &str,
        is_valuetype: bool,
        fields: &[(&str, TypeSig)],
        methods: &[(&str, bool, Vec<TypeSig>, TypeSig)],
    ) -> u32 {
        let token = self.next_type;
        self.next_type += 1;
        let mut field_tokens = Vec::new();
        for (fname, sig) in fields {
            let ft = self.next_field;
            self.next_field += 1;
            self.asm.fields.push(FieldDef {
                token: ft,
                owner: token,
                flags: 0x0006, // Public
                name: (*fname).into(),
                ty: sig.clone(),
                constant: None,
                rva: None,
            });
            field_tokens.push(ft);
        }
        let mut method_tokens = Vec::new();
        for (mname, is_static, params, ret) in methods {
            let mt = self.next_method;
            self.next_method += 1;
            self.asm.methods.push(MethodDef {
                token: mt,
                owner: token,
                flags: if *is_static { 0x0016 } else { 0x0006 },
                impl_flags: 0x1000, // InternalCall
                name: (*mname).into(),
                signature: MethodSig {
                    has_this: !*is_static,
                    explicit_this: false,
                    generic_arity: 0,
                    params: params.clone(),
                    return_type: ret.clone(),
                    calling_convention: if *is_static { 0 } else { 0x20 },
                    sentinel: None,
                },
                body: None,
            });
            method_tokens.push(mt);
        }
        self.asm.types.push(TypeDef {
            token,
            flags: if is_valuetype { 0x0010_0109 } else { 0x0010_0001 },
            namespace: ns.into(),
            name: name.into(),
            extends: Some(if is_valuetype { VALUETYPE_REF } else { OBJECT_REF }),
            fields: field_tokens,
            methods: method_tokens,
            interfaces: Vec::new(),
        });
        token
    }

    fn load(self, vm: &mut Runtime) -> usize {
        vm.load_metadata_assembly(self.asm).unwrap()
    }
}

fn call(
    vm: &mut Runtime,
    asm: usize,
    ty: &str,
    name: &str,
    args: &[Value],
    is_static: bool,
) -> Value {
    let arity = if is_static { args.len() } else { args.len() - 1 };
    let handle: MethodHandle = vm.find_method(asm, ty, name, arity).unwrap();
    vm.invoke(handle, args).unwrap().unwrap_or(Value::Null)
}

#[derive(Default)]
struct MemStorage(std::sync::Mutex<std::collections::HashMap<(String, String), Vec<u8>>>);

impl crysirror_core::service::ClientStorage for MemStorage {
    fn read(&self, path: &crysirror_core::path::VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.0
            .lock()
            .unwrap()
            .get(&(format!("{:?}", path.mount()), path.relative().to_owned()))
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }
    fn write_atomic(&self, path: &crysirror_core::path::VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert((format!("{:?}", path.mount()), path.relative().to_owned()), data.to_vec());
        Ok(())
    }
    fn remove(&self, path: &crysirror_core::path::VfsPath) -> crysirror_core::Result<()> {
        self.0
            .lock()
            .unwrap()
            .remove(&(format!("{:?}", path.mount()), path.relative().to_owned()));
        Ok(())
    }
    fn list(&self, mount: crysirror_core::path::Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
        let key = format!("{mount:?}");
        Ok(self
            .0
            .lock()
            .unwrap()
            .keys()
            .filter(|(m, _)| *m == key)
            .map(|(_, p)| p.clone())
            .collect())
    }
}

fn test_engine() -> crate::native::Shared {
    let e = session::empty_engine_with_storage(
        "6000.7.0f1",
        [640, 480],
        std::sync::Arc::new(MemStorage::default()),
    );
    e.clock.lock().unwrap().fixed_delta = 0.02;
    e
}

#[test]
fn vfx_6000_bindings_register_and_roundtrip() {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let mut b = SyntheticBuilder::new("UnityEngine.VFXModule");
    let gb = b.add_type("UnityEngine", "GraphicsBuffer", false, &[("m_Ptr", TypeSig::I)], &[]);
    b.add_type(
        "UnityEngine.VFX",
        "VFXManager",
        false,
        &[],
        &[
            ("get_fixedTimeStep", true, vec![], TypeSig::R4),
            ("set_fixedTimeStep", true, vec![TypeSig::R4], TypeSig::Void),
            ("get_activateCameraCount", true, vec![], TypeSig::I4),
            ("get_renderPipeSettingsPath", true, vec![], TypeSig::String),
        ],
    );
    b.add_type(
        "UnityEngine.VFX",
        "VisualEffect",
        false,
        &[("m_CachedPtr", TypeSig::I)],
        &[
            ("HasAnySystemAwake", false, vec![], TypeSig::Bool),
            ("get_playRate", false, vec![], TypeSig::R4),
            ("set_playRate", false, vec![TypeSig::R4], TypeSig::Void),
            ("get_pause", false, vec![], TypeSig::Bool),
            ("set_pause", false, vec![TypeSig::Bool], TypeSig::Void),
            ("HasGraphicsBuffer", false, vec![TypeSig::I4], TypeSig::Bool),
            ("SetGraphicsBuffer", false, vec![TypeSig::I4, TypeSig::Class(gb)], TypeSig::Void),
            ("GetGraphicsBuffer", false, vec![TypeSig::I4], TypeSig::Class(gb)),
        ],
    );
    b.add_type(
        "UnityEngine.VFX",
        "VFXEventAttribute",
        false,
        &[("m_Ptr", TypeSig::I)],
        &[
            ("Internal_Create", true, vec![], TypeSig::I),
            ("Internal_Destroy", true, vec![TypeSig::I], TypeSig::Void),
        ],
    );
    let asm = b.load(&mut vm);

    let e = test_engine();
    bind::install(&mut vm, &e);

    // VFXManager fixedTimeStep & queries
    call(&mut vm, asm, "UnityEngine.VFX.VFXManager", "set_fixedTimeStep", &[Value::F32(0.025)], true);
    assert_eq!(
        call(&mut vm, asm, "UnityEngine.VFX.VFXManager", "get_fixedTimeStep", &[], true),
        Value::F32(0.025)
    );
    assert_eq!(
        call(&mut vm, asm, "UnityEngine.VFX.VFXManager", "get_activateCameraCount", &[], true),
        Value::I32(0)
    );

    // VFXEventAttribute create/destroy (previously gated out on 6000.x!)
    let ev_ptr = call(&mut vm, asm, "UnityEngine.VFX.VFXEventAttribute", "Internal_Create", &[], true);
    assert_ne!(ev_ptr.as_native_int().unwrap(), 0);
    call(&mut vm, asm, "UnityEngine.VFX.VFXEventAttribute", "Internal_Destroy", &[ev_ptr], true);

    // VisualEffect playRate, pause, GraphicsBuffer override
    let fx_ty = vm.find_type(asm, "UnityEngine.VFX.VisualEffect").unwrap();
    let fx_obj = vm.new_object(&fx_ty).unwrap();
    bind::material::new_asset(&e, &mut vm, fx_obj, 2083052967, "fx", Fields::default()).unwrap();
    let fx = Value::Object(fx_obj);
    assert_eq!(call(&mut vm, asm, "UnityEngine.VFX.VisualEffect", "HasAnySystemAwake", &[fx.clone()], false), Value::I32(0));
    call(&mut vm, asm, "UnityEngine.VFX.VisualEffect", "set_playRate", &[fx.clone(), Value::F32(2.5)], false);
    assert_eq!(call(&mut vm, asm, "UnityEngine.VFX.VisualEffect", "get_playRate", &[fx.clone()], false), Value::F32(2.5));
    call(&mut vm, asm, "UnityEngine.VFX.VisualEffect", "set_pause", &[fx.clone(), Value::I32(1)], false);
    assert_eq!(call(&mut vm, asm, "UnityEngine.VFX.VisualEffect", "get_pause", &[fx.clone()], false), Value::I32(1));

    let gb_ty = vm.find_type(asm, "UnityEngine.GraphicsBuffer").unwrap();
    let gb_obj = vm.new_object(&gb_ty).unwrap();
    vm.set_field(gb_obj, "m_Ptr", Value::NativeInt(0x1234)).unwrap();
    assert_eq!(call(&mut vm, asm, "UnityEngine.VFX.VisualEffect", "HasGraphicsBuffer", &[fx.clone(), Value::I32(7)], false), Value::I32(0));
    call(&mut vm, asm, "UnityEngine.VFX.VisualEffect", "SetGraphicsBuffer", &[fx.clone(), Value::I32(7), Value::Object(gb_obj)], false);
    assert_eq!(call(&mut vm, asm, "UnityEngine.VFX.VisualEffect", "HasGraphicsBuffer", &[fx.clone(), Value::I32(7)], false), Value::I32(1));
    let got_gb = call(&mut vm, asm, "UnityEngine.VFX.VisualEffect", "GetGraphicsBuffer", &[fx, Value::I32(7)], false);
    assert_eq!(vm.get_field(got_gb.as_object().unwrap(), "m_Ptr").unwrap(), Value::NativeInt(0x1234));
}

#[test]
fn batch_renderer_group_v2_and_ray_tracing_work_on_6000() {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let mut b = SyntheticBuilder::new("UnityEngine.CoreModule");
    let mesh_tok = b.add_type("UnityEngine", "Mesh", false, &[("m_CachedPtr", TypeSig::I)], &[]);
    let mat_tok = b.add_type("UnityEngine", "Material", false, &[("m_CachedPtr", TypeSig::I)], &[]);
    let mesh_id = b.add_type("UnityEngine.Rendering", "BatchMeshID", true, &[("value", TypeSig::U4)], &[]);
    let mat_id = b.add_type("UnityEngine.Rendering", "BatchMaterialID", true, &[("value", TypeSig::U4)], &[]);
    let batch_id = b.add_type("UnityEngine.Rendering", "BatchID", true, &[("value", TypeSig::U4)], &[]);
    let gb_handle = b.add_type("UnityEngine", "GraphicsBufferHandle", true, &[("value", TypeSig::U4)], &[]);
    b.add_type(
        "UnityEngine.Rendering",
        "BatchRendererGroup",
        false,
        &[("m_GroupHandle", TypeSig::I)],
        &[
            ("Create", true, vec![TypeSig::Object, TypeSig::I], TypeSig::I),
            ("Destroy", true, vec![TypeSig::I], TypeSig::Void),
            ("GetConstantBufferMaxWindowSize", true, vec![], TypeSig::I4),
            ("GetConstantBufferOffsetAlignment", true, vec![], TypeSig::I4),
            ("RegisterMesh", false, vec![TypeSig::Class(mesh_tok)], TypeSig::ValueType(mesh_id)),
            ("GetRegisteredMesh", false, vec![TypeSig::ValueType(mesh_id)], TypeSig::Class(mesh_tok)),
            ("UnregisterMesh", false, vec![TypeSig::ValueType(mesh_id)], TypeSig::Void),
            ("RegisterMaterial", false, vec![TypeSig::Class(mat_tok)], TypeSig::ValueType(mat_id)),
            ("GetRegisteredMaterial", false, vec![TypeSig::ValueType(mat_id)], TypeSig::Class(mat_tok)),
            ("AddDrawCommandBatch", false, vec![TypeSig::I, TypeSig::I4, TypeSig::ValueType(gb_handle), TypeSig::U4, TypeSig::U4], TypeSig::ValueType(batch_id)),
            ("RemoveDrawCommandBatch", false, vec![TypeSig::ValueType(batch_id)], TypeSig::Void),
        ],
    );
    b.add_type(
        "UnityEngine.Rendering",
        "RayTracingAccelerationStructure",
        false,
        &[("m_Ptr", TypeSig::I)],
        &[
            ("Create", true, vec![], TypeSig::I),
            ("Destroy", true, vec![TypeSig::Object], TypeSig::Void),
            ("GetSize", false, vec![], TypeSig::I8),
            ("GetInstanceCount", false, vec![], TypeSig::I4),
            ("Build", false, vec![], TypeSig::Void),
            ("ClearInstances", false, vec![], TypeSig::Void),
        ],
    );
    let asm = b.load(&mut vm);

    let e = test_engine();
    bind::install(&mut vm, &e);

    // BRG v2
    assert_eq!(call(&mut vm, asm, "UnityEngine.Rendering.BatchRendererGroup", "GetConstantBufferMaxWindowSize", &[], true), Value::I32(65536));
    assert_eq!(call(&mut vm, asm, "UnityEngine.Rendering.BatchRendererGroup", "GetConstantBufferOffsetAlignment", &[], true), Value::I32(256));
    let brg_ty = vm.find_type(asm, "UnityEngine.Rendering.BatchRendererGroup").unwrap();
    let brg_obj = vm.new_object(&brg_ty).unwrap();
    let ptr = call(&mut vm, asm, "UnityEngine.Rendering.BatchRendererGroup", "Create", &[Value::Object(brg_obj), Value::NativeInt(0)], true);
    vm.set_field(brg_obj, "m_GroupHandle", ptr.clone()).unwrap();

    let mesh_ty = vm.find_type(asm, "UnityEngine.Mesh").unwrap();
    let mesh_obj = vm.new_object(&mesh_ty).unwrap();
    bind::material::new_asset(&e, &mut vm, mesh_obj, 43, "m", Fields::default()).unwrap();
    let mid = call(&mut vm, asm, "UnityEngine.Rendering.BatchRendererGroup", "RegisterMesh", &[Value::Object(brg_obj), Value::Object(mesh_obj)], false);
    let got_mesh = call(&mut vm, asm, "UnityEngine.Rendering.BatchRendererGroup", "GetRegisteredMesh", &[Value::Object(brg_obj), mid.clone()], false);
    {
        let w = e.world().unwrap();
        assert_eq!(w.try_id(&got_mesh), w.try_id(&Value::Object(mesh_obj)));
    }

    let gbh_ty = vm.find_type(asm, "UnityEngine.GraphicsBufferHandle").unwrap();
    let gbh = vm.default_value(&gbh_ty).unwrap();
    let bid = call(
        &mut vm,
        asm,
        "UnityEngine.Rendering.BatchRendererGroup",
        "AddDrawCommandBatch",
        &[Value::Object(brg_obj), Value::NativeInt(0), Value::I32(0), gbh, Value::I32(0), Value::I32(256)],
        false,
    );
    assert!(e.gfx().unwrap().brg.any());
    call(&mut vm, asm, "UnityEngine.Rendering.BatchRendererGroup", "RemoveDrawCommandBatch", &[Value::Object(brg_obj), bid], false);
    assert!(!e.gfx().unwrap().brg.any());
    call(&mut vm, asm, "UnityEngine.Rendering.BatchRendererGroup", "UnregisterMesh", &[Value::Object(brg_obj), mid], false);
    call(&mut vm, asm, "UnityEngine.Rendering.BatchRendererGroup", "Destroy", &[ptr], true);

    // RayTracing (UnityEngine.Rendering.*)
    let rt_ty = vm.find_type(asm, "UnityEngine.Rendering.RayTracingAccelerationStructure").unwrap();
    let rt_obj = vm.new_object(&rt_ty).unwrap();
    let rt_ptr = call(&mut vm, asm, "UnityEngine.Rendering.RayTracingAccelerationStructure", "Create", &[], true);
    vm.set_field(rt_obj, "m_Ptr", rt_ptr).unwrap();
    assert_eq!(call(&mut vm, asm, "UnityEngine.Rendering.RayTracingAccelerationStructure", "GetSize", &[Value::Object(rt_obj)], false), Value::I64(0));
    assert_eq!(call(&mut vm, asm, "UnityEngine.Rendering.RayTracingAccelerationStructure", "GetInstanceCount", &[Value::Object(rt_obj)], false), Value::I32(0));
    call(&mut vm, asm, "UnityEngine.Rendering.RayTracingAccelerationStructure", "Build", &[Value::Object(rt_obj)], false);
    call(&mut vm, asm, "UnityEngine.Rendering.RayTracingAccelerationStructure", "ClearInstances", &[Value::Object(rt_obj)], false);
    call(&mut vm, asm, "UnityEngine.Rendering.RayTracingAccelerationStructure", "Destroy", &[Value::Object(rt_obj)], true);
}

#[test]
fn graphics_state_collection_and_mipmap_limit_groups_work_on_6000() {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let mut b = SyntheticBuilder::new("UnityEngine.CoreModule");
    let variant_tok = b.add_type(
        "UnityEngine.Experimental.Rendering",
        "ShaderVariant",
        true,
        &[("passName", TypeSig::String), ("subshaderIndex", TypeSig::I4)],
        &[],
    );
    let state_tok = b.add_type("UnityEngine.Experimental.Rendering", "GraphicsState", true, &[("tag", TypeSig::I4)], &[]);
    let job_tok = b.add_type("Unity.Jobs", "JobHandle", true, &[("jobGroup", TypeSig::I8)], &[]);
    b.add_type(
        "UnityEngine.Experimental.Rendering",
        "GraphicsStateCollection",
        false,
        &[("m_CachedPtr", TypeSig::I)],
        &[
            ("Internal_Create", true, vec![TypeSig::Object], TypeSig::Void),
            ("BeginTrace", false, vec![], TypeSig::Void),
            ("EndTrace", false, vec![], TypeSig::Void),
            ("get_isTracing", false, vec![], TypeSig::Bool),
            ("set_qualityLevelName", false, vec![TypeSig::String], TypeSig::Void),
            ("get_qualityLevelName", false, vec![], TypeSig::String),
            ("AddVariant", false, vec![TypeSig::ValueType(variant_tok)], TypeSig::Bool),
            ("ContainsVariant", false, vec![TypeSig::ValueType(variant_tok)], TypeSig::Bool),
            ("get_variantCount", false, vec![], TypeSig::I4),
            ("AddGraphicsStateForVariant", false, vec![TypeSig::ValueType(variant_tok), TypeSig::ValueType(state_tok)], TypeSig::Bool),
            ("get_totalGraphicsStateCount", false, vec![], TypeSig::I4),
            ("WarmUp", false, vec![TypeSig::ValueType(job_tok)], TypeSig::ValueType(job_tok)),
            ("get_isWarmedUp", false, vec![], TypeSig::Bool),
            ("get_completedWarmupCount", false, vec![], TypeSig::I4),
            ("ClearVariants", false, vec![], TypeSig::Void),
            ("SaveToFile", false, vec![TypeSig::String], TypeSig::Bool),
            ("LoadFromFile", false, vec![TypeSig::String], TypeSig::Bool),
        ],
    );
    b.add_type(
        "UnityEngine",
        "TextureMipmapLimitGroups",
        false,
        &[],
        &[
            ("CreateGroup", true, vec![TypeSig::String], TypeSig::Void),
            ("RemoveGroup", true, vec![TypeSig::String], TypeSig::Void),
            ("HasGroup", true, vec![TypeSig::String], TypeSig::Bool),
            ("GetGroups", true, vec![], TypeSig::SzArray(Box::new(TypeSig::String))),
        ],
    );
    let asm = b.load(&mut vm);

    let e = test_engine();
    bind::install(&mut vm, &e);

    // GraphicsStateCollection
    let gsc_ty = vm.find_type(asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection").unwrap();
    let gsc_obj = vm.new_object(&gsc_ty).unwrap();
    let gsc = Value::Object(gsc_obj);
    call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "Internal_Create", &[gsc.clone()], true);
    call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "BeginTrace", &[gsc.clone()], false);
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "get_isTracing", &[gsc.clone()], false), Value::I32(1));
    call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "EndTrace", &[gsc.clone()], false);
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "get_isTracing", &[gsc.clone()], false), Value::I32(0));

    let ultra = Value::Object(vm.string("Ultra").unwrap());
    call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "set_qualityLevelName", &[gsc.clone(), ultra], false);
    let got_q = call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "get_qualityLevelName", &[gsc.clone()], false);
    assert_eq!(crate::native::text(&vm, &got_q).unwrap(), "Ultra");

    let var_ty = vm.find_type(asm, "UnityEngine.Experimental.Rendering.ShaderVariant").unwrap();
    let variant = vm.default_value(&var_ty).unwrap();
    let st_ty = vm.find_type(asm, "UnityEngine.Experimental.Rendering.GraphicsState").unwrap();
    let gstate = vm.native_value_from_image(&st_ty, &42i32.to_le_bytes()).unwrap();
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "AddVariant", &[gsc.clone(), variant.clone()], false), Value::I32(1));
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "ContainsVariant", &[gsc.clone(), variant.clone()], false), Value::I32(1));
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "AddGraphicsStateForVariant", &[gsc.clone(), variant, gstate], false), Value::I32(1));
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "get_variantCount", &[gsc.clone()], false), Value::I32(1));
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "get_totalGraphicsStateCount", &[gsc.clone()], false), Value::I32(1));

    let job_ty = vm.find_type(asm, "Unity.Jobs.JobHandle").unwrap();
    let job = vm.default_value(&job_ty).unwrap();
    call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "WarmUp", &[gsc.clone(), job], false);
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "get_isWarmedUp", &[gsc.clone()], false), Value::I32(1));
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "get_completedWarmupCount", &[gsc.clone()], false), Value::I32(1));

    let path = Value::Object(vm.string("gsc/cache.json").unwrap());
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "SaveToFile", &[gsc.clone(), path.clone()], false), Value::I32(1));
    call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "ClearVariants", &[gsc.clone()], false);
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "get_variantCount", &[gsc.clone()], false), Value::I32(0));
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "LoadFromFile", &[gsc.clone(), path], false), Value::I32(1));
    assert_eq!(call(&mut vm, asm, "UnityEngine.Experimental.Rendering.GraphicsStateCollection", "get_variantCount", &[gsc], false), Value::I32(1));

    // TextureMipmapLimitGroups
    let gname = Value::Object(vm.string("Characters").unwrap());
    call(&mut vm, asm, "UnityEngine.TextureMipmapLimitGroups", "CreateGroup", &[gname.clone()], true);
    assert_eq!(call(&mut vm, asm, "UnityEngine.TextureMipmapLimitGroups", "HasGroup", &[gname.clone()], true), Value::I32(1));
    let groups = call(&mut vm, asm, "UnityEngine.TextureMipmapLimitGroups", "GetGroups", &[], true);
    assert_eq!(vm.array_values(&groups).unwrap().len(), 1);
    call(&mut vm, asm, "UnityEngine.TextureMipmapLimitGroups", "RemoveGroup", &[gname.clone()], true);
    assert_eq!(call(&mut vm, asm, "UnityEngine.TextureMipmapLimitGroups", "HasGroup", &[gname], true), Value::I32(0));
}

#[test]
fn audio_random_container_advances_clips_on_audio_source() {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let mut b = SyntheticBuilder::new("UnityEngine.AudioModule");
    let clip_tok = b.add_type("UnityEngine", "AudioClip", false, &[("m_CachedPtr", TypeSig::I)], &[]);
    let elem_tok = b.add_type(
        "UnityEngine.Audio",
        "AudioContainerElement",
        false,
        &[("m_CachedPtr", TypeSig::I)],
        &[
            ("Internal_Create", true, vec![TypeSig::Object], TypeSig::Void),
            ("set_audioClip", false, vec![TypeSig::Class(clip_tok)], TypeSig::Void),
        ],
    );
    b.add_type(
        "UnityEngine.Audio",
        "AudioRandomContainer",
        false,
        &[("m_CachedPtr", TypeSig::I)],
        &[
            ("Internal_Create", true, vec![TypeSig::Object], TypeSig::Void),
            ("set_elements", false, vec![TypeSig::SzArray(Box::new(TypeSig::Class(elem_tok)))], TypeSig::Void),
            ("get_elements", false, vec![], TypeSig::SzArray(Box::new(TypeSig::Class(elem_tok)))),
        ],
    );
    b.add_type(
        "UnityEngine",
        "AudioSource",
        false,
        &[("m_CachedPtr", TypeSig::I)],
        &[
            ("get_clip", false, vec![], TypeSig::Class(clip_tok)),
            ("set_clip", false, vec![TypeSig::Class(clip_tok)], TypeSig::Void),
            ("get_resource", false, vec![], TypeSig::Object),
            ("set_resource", false, vec![TypeSig::Object], TypeSig::Void),
            ("SkipToNextElementIfHasContainer", false, vec![], TypeSig::Void),
            ("get_isContainerPlaying", false, vec![], TypeSig::Bool),
        ],
    );
    let asm = b.load(&mut vm);

    let e = test_engine();
    bind::install(&mut vm, &e);

    let clip_ty = vm.find_type(asm, "UnityEngine.AudioClip").unwrap();
    let clip1 = vm.new_object(&clip_ty).unwrap();
    let clip2 = vm.new_object(&clip_ty).unwrap();
    let c1_id = bind::material::new_asset(&e, &mut vm, clip1, 83, "clip1", Fields::default()).unwrap();
    let c2_id = bind::material::new_asset(&e, &mut vm, clip2, 83, "clip2", Fields::default()).unwrap();

    let elem_ty = vm.find_type(asm, "UnityEngine.Audio.AudioContainerElement").unwrap();
    let e1 = vm.new_object(&elem_ty).unwrap();
    let e2 = vm.new_object(&elem_ty).unwrap();
    call(&mut vm, asm, "UnityEngine.Audio.AudioContainerElement", "Internal_Create", &[Value::Object(e1)], true);
    call(&mut vm, asm, "UnityEngine.Audio.AudioContainerElement", "Internal_Create", &[Value::Object(e2)], true);
    call(&mut vm, asm, "UnityEngine.Audio.AudioContainerElement", "set_audioClip", &[Value::Object(e1), Value::Object(clip1)], false);
    call(&mut vm, asm, "UnityEngine.Audio.AudioContainerElement", "set_audioClip", &[Value::Object(e2), Value::Object(clip2)], false);

    let arc_ty = vm.find_type(asm, "UnityEngine.Audio.AudioRandomContainer").unwrap();
    let arc = vm.new_object(&arc_ty).unwrap();
    call(&mut vm, asm, "UnityEngine.Audio.AudioRandomContainer", "Internal_Create", &[Value::Object(arc)], true);
    let arr = vm.new_array(elem_ty, vec![Value::Object(e1), Value::Object(e2)]).unwrap();
    call(&mut vm, asm, "UnityEngine.Audio.AudioRandomContainer", "set_elements", &[Value::Object(arc), Value::Object(arr)], false);

    let src_ty = vm.find_type(asm, "UnityEngine.AudioSource").unwrap();
    let src = vm.new_object(&src_ty).unwrap();
    bind::material::new_asset(&e, &mut vm, src, 82, "src", Fields::default()).unwrap();

    call(&mut vm, asm, "UnityEngine.AudioSource", "set_resource", &[Value::Object(src), Value::Object(arc)], false);
    let res = call(&mut vm, asm, "UnityEngine.AudioSource", "get_resource", &[Value::Object(src)], false);
    {
        let w = e.world().unwrap();
        assert_eq!(w.try_id(&res), w.try_id(&Value::Object(arc)));
    }

    let first_clip = call(&mut vm, asm, "UnityEngine.AudioSource", "get_clip", &[Value::Object(src)], false);
    assert_eq!(e.world().unwrap().try_id(&first_clip), Some(c1_id));

    call(&mut vm, asm, "UnityEngine.AudioSource", "SkipToNextElementIfHasContainer", &[Value::Object(src)], false);
    let second_clip = call(&mut vm, asm, "UnityEngine.AudioSource", "get_clip", &[Value::Object(src)], false);
    assert_eq!(e.world().unwrap().try_id(&second_clip), Some(c2_id));
}

#[test]
fn articulation_body_jacobian_gravity_and_low_level_physics2d_work() {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let mut b = SyntheticBuilder::new("UnityEngine.PhysicsModule");
    b.add_type("UnityEngine", "Object", false, &[("m_CachedPtr", TypeSig::I)], &[]);
    b.add_type("UnityEngine", "Component", false, &[("m_CachedPtr", TypeSig::I)], &[]);
    b.add_type("UnityEngine", "Behaviour", false, &[("m_CachedPtr", TypeSig::I)], &[]);
    b.add_type("UnityEngine", "MonoBehaviour", false, &[("m_CachedPtr", TypeSig::I)], &[]);
    b.add_type("UnityEngine", "GameObject", false, &[("m_CachedPtr", TypeSig::I)], &[]);
    b.add_type("UnityEngine", "Transform", false, &[("m_CachedPtr", TypeSig::I)], &[]);
    b.add_type("UnityEngine", "Vector2", true, &[("x", TypeSig::R4), ("y", TypeSig::R4)], &[]);
    b.add_type("UnityEngine", "Vector3", true, &[("x", TypeSig::R4), ("y", TypeSig::R4), ("z", TypeSig::R4)], &[]);
    let jac_tok = b.add_type(
        "UnityEngine",
        "ArticulationJacobian",
        true,
        &[("rowsCount", TypeSig::I4), ("colsCount", TypeSig::I4), ("matrixData", TypeSig::Object)],
        &[],
    );
    b.add_type(
        "UnityEngine",
        "ArticulationBody",
        false,
        &[("m_CachedPtr", TypeSig::I)],
        &[
            ("GetDenseJacobian", false, vec![TypeSig::ByRef(Box::new(TypeSig::ValueType(jac_tok)))], TypeSig::I4),
            ("GetJointGravityForces", false, vec![TypeSig::Object], TypeSig::I4),
            ("GetDriveForces", false, vec![TypeSig::Object], TypeSig::I4),
        ],
    );
    let w2_tok = b.next_type;
    let b2_tok = w2_tok + 1;
    let s2_tok = w2_tok + 2;
    b.add_type(
        "UnityEngine.LowLevelPhysics2D",
        "PhysicsWorld",
        true,
        &[("id", TypeSig::U4)],
        &[
            ("Create", true, vec![], TypeSig::ValueType(w2_tok)),
            ("Simulate", false, vec![TypeSig::R4], TypeSig::Void),
            ("OverlapPoint", false, vec![TypeSig::Object], TypeSig::ValueType(s2_tok)),
            ("Raycast", false, vec![TypeSig::Object, TypeSig::Object, TypeSig::R4], TypeSig::ValueType(s2_tok)),
        ],
    );
    b.add_type(
        "UnityEngine.LowLevelPhysics2D",
        "PhysicsBody",
        true,
        &[("id", TypeSig::U4)],
        &[
            ("Create", true, vec![TypeSig::ValueType(w2_tok)], TypeSig::ValueType(b2_tok)),
            ("get_position", false, vec![], TypeSig::Object),
            ("set_position", false, vec![TypeSig::Object], TypeSig::Void),
        ],
    );
    b.add_type(
        "UnityEngine.LowLevelPhysics2D",
        "PhysicsShape",
        true,
        &[("id", TypeSig::U4)],
        &[
            ("CreateCircle", true, vec![TypeSig::ValueType(b2_tok), TypeSig::R4], TypeSig::ValueType(s2_tok)),
            ("TestPoint", false, vec![TypeSig::Object], TypeSig::Bool),
        ],
    );
    let asm = b.load(&mut vm);

    let e = test_engine();
    let scene = e.world().unwrap().new_scene("Phys", "Phys.unity", 0);
    e.world().unwrap().active_scene = scene;
    bind::install(&mut vm, &e);

    // Build 2-link ArticulationBody tree: immovable root at (0,0,0), child revolute link at (1,0,0)
    let root_go = bind::core::create_game_object(&e, &mut vm, None, "root", false).unwrap();
    let child_go = bind::core::create_game_object(&e, &mut vm, None, "arm", false).unwrap();
    {
        let mut w = e.world().unwrap();
        let root_tr = w.transform_of(root_go).unwrap();
        let child_tr = w.transform_of(child_go).unwrap();
        w.set_parent(child_tr, Some(root_tr), false).unwrap();
        w.set_local_position(child_tr, Vec3::new(1.0, 0.0, 0.0)).unwrap();
    }
    let ab_ty = vm.find_type(asm, "UnityEngine.ArticulationBody").unwrap();
    let root_ab = bind::core::add_component(&e, &mut vm, root_go, &ab_ty).unwrap();
    let child_ab = bind::core::add_component(&e, &mut vm, child_go, &ab_ty).unwrap();
    bind::props::update_fields(&e, root_ab, |f| {
        bind::props::set_field(f, "m_Immovable", Field::Bool(true));
    })
    .unwrap();
    bind::props::update_fields(&e, child_ab, |f| {
        // Revolute joint around X (m_ArticulationJointType = 2 -> 1 DOF, xDrive)
        bind::props::set_field(f, "m_ArticulationJointType", Field::Int(2));
        bind::props::set_field(f, "m_TwistLock", Field::Int(2));
        bind::props::set_field(f, "m_Mass", Field::Float(2.0));
        bind::props::set_field(
            f,
            "m_XDrive",
            Field::Struct(Fields(vec![
                ("stiffness".into(), Field::Float(100.0)),
                ("damping".into(), Field::Float(0.0)),
                ("target".into(), Field::Float(90.0)),
                ("targetVelocity".into(), Field::Float(0.0)),
                ("forceLimit".into(), Field::Float(1000.0)),
            ])),
        );
    })
    .unwrap();

    let child_val = e.world().unwrap().wrapper(child_ab).unwrap();
    let mut float_list_ty = vm.builtin("System.Collections.Generic.List`1");
    float_list_ty.generic_args = vec![vm.builtin("System.Single")].into();
    let mat_list = vm.new_object(&float_list_ty).unwrap();
    let jac_ty = vm.find_type(asm, "UnityEngine.ArticulationJacobian").unwrap();
    let mut jac_val = vm.default_value(&jac_ty).unwrap();
    if let Value::Struct(ref mut sv) = jac_val {
        for (fh, slot) in &mut sv.fields {
            if vm.assembly(fh.assembly).unwrap().field(fh.token).unwrap().name == "matrixData" {
                *slot = Value::Object(mat_list);
            }
        }
    }
    let jac_box = vm.box_value(jac_val, &jac_ty).unwrap().as_object().unwrap();
    let rows = call(
        &mut vm,
        asm,
        "UnityEngine.ArticulationBody",
        "GetDenseJacobian",
        &[child_val.clone(), Value::ByRef(ManagedByRef::Boxed(jac_box))],
        false,
    );
    assert_eq!(rows, Value::I32(6));
    let jac_entries = vm.list_values(mat_list).unwrap();
    assert_eq!(jac_entries.len(), 6);

    let grav_list = vm.new_object(&float_list_ty).unwrap();
    let g_count = call(&mut vm, asm, "UnityEngine.ArticulationBody", "GetJointGravityForces", &[child_val.clone(), Value::Object(grav_list)], false);
    assert_eq!(g_count, Value::I32(1));

    let drv_list = vm.new_object(&float_list_ty).unwrap();
    let d_count = call(&mut vm, asm, "UnityEngine.ArticulationBody", "GetDriveForces", &[child_val, Value::Object(drv_list)], false);
    assert_eq!(d_count, Value::I32(1));
    assert!(vm.list_values(drv_list).unwrap()[0].as_f32().unwrap() > 0.0);

    // LowLevelPhysics2D: create world, body, circle shape, raycast & simulate gravity.
    let w2 = call(&mut vm, asm, "UnityEngine.LowLevelPhysics2D.PhysicsWorld", "Create", &[], true);
    let b2 = call(&mut vm, asm, "UnityEngine.LowLevelPhysics2D.PhysicsBody", "Create", &[w2.clone()], true);
    let p0 = e.layouts.new_vec2(&mut vm, glam::Vec2::new(3.0, 4.0)).unwrap();
    call(&mut vm, asm, "UnityEngine.LowLevelPhysics2D.PhysicsBody", "set_position", &[b2.clone(), p0], false);
    let s2 = call(&mut vm, asm, "UnityEngine.LowLevelPhysics2D.PhysicsShape", "CreateCircle", &[b2.clone(), Value::F32(1.0)], true);
    let test_pt = e.layouts.new_vec2(&mut vm, glam::Vec2::new(3.2, 4.2)).unwrap();
    assert_eq!(call(&mut vm, asm, "UnityEngine.LowLevelPhysics2D.PhysicsShape", "TestPoint", &[s2.clone(), test_pt.clone()], false), Value::I32(1));
    let hit = call(&mut vm, asm, "UnityEngine.LowLevelPhysics2D.PhysicsWorld", "OverlapPoint", &[w2.clone(), test_pt], false);
    assert_eq!(hit, s2);
    let ro = e.layouts.new_vec2(&mut vm, glam::Vec2::new(0.0, 4.0)).unwrap();
    let rd = e.layouts.new_vec2(&mut vm, glam::Vec2::new(1.0, 0.0)).unwrap();
    let ray_hit = call(&mut vm, asm, "UnityEngine.LowLevelPhysics2D.PhysicsWorld", "Raycast", &[w2.clone(), ro, rd, Value::F32(10.0)], false);
    assert_eq!(ray_hit, s2);
    call(&mut vm, asm, "UnityEngine.LowLevelPhysics2D.PhysicsWorld", "Simulate", &[w2, Value::F32(0.5)], false);
    let p1 = call(&mut vm, asm, "UnityEngine.LowLevelPhysics2D.PhysicsBody", "get_position", &[b2], false);
    let p1_vec = e.layouts.vec2(&mut vm, &p1).unwrap();
    assert!(p1_vec.y < 4.0, "expected gravity to move body downward, got {p1_vec:?}");
}
