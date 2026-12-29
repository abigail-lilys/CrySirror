// SPDX-License-Identifier: MPL-2.0
use super::*;

// Linux 6000.7 PhysicsShape_GetDefaultDefinition 0x1657d4e, surface
// 0x1657e3c. Select fields by their managed names as the bool group
// and settings argument differ across 6000.3–7.
fn surface(api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
    named(
        e,
        vm,
        &api.name("PhysicsShape+SurfaceMaterial"),
        &[
            ("m_Friction", Value::F32(0.6)),
            ("m_FrictionMixing", Value::I32(1)),
            ("m_BouncinessMixing", Value::I32(4)),
        ],
    )
}
pub(super) fn defaults(api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
    let material = surface(api, e, vm)?;
    let categories = named(
        e,
        vm,
        &api.name("PhysicsMask"),
        &[("bitMask", Value::I64(1))],
    )?;
    let contacts = named(
        e,
        vm,
        &api.name("PhysicsMask"),
        &[("bitMask", Value::I64(-1))],
    )?;
    let filter = named(
        e,
        vm,
        &api.name("PhysicsShape+ContactFilter"),
        &[("m_Categories", categories), ("m_Contacts", contacts)],
    )?;
    let mover = named(
        e,
        vm,
        &api.name("PhysicsShape+MoverData"),
        &[
            ("m_PushLimit", Value::F32(1e6)),
            ("m_ClipVelocity", Value::I32(1)),
        ],
    )?;
    let mut data = vec![
        ("contactFilter", filter),
        ("surfaceMaterial", material),
        ("moverData", mover),
        ("m_Density", Value::F32(1.)),
        ("m_TriggerEvents", Value::I32(1)),
        ("m_ContactEvents", Value::I32(1)),
        ("m_StartStaticContacts", Value::I32(1)),
        ("m_StartMassUpdate", Value::I32(1)),
    ];
    if e.since(6000, 5) {
        data.push(("m_WorldDrawing", Value::I32(1)))
    }
    named(e, vm, &api.name("PhysicsShapeDefinition"), &data)
}
#[derive(Clone)]
pub(super) struct Definition {
    raw: Vec<u8>,
    pub(super) contact: super::contact::Properties,
    pub(super) push_limit: f32,
    pub(super) clip_velocity: bool,
    pub(super) density: f32,
    pub(super) start_mass: bool,
}
impl Definition {
    pub(super) fn read(vm: &mut Runtime, value: &Value) -> R<Self> {
        let density = nonnegative(f32_arg(&member(vm, value, "m_Density")?)?)?;
        let start_mass = bool_arg(&member(vm, value, "m_StartMassUpdate")?)?;
        let material = member(vm, value, "surfaceMaterial")?;
        for name in ["m_Friction", "m_Bounciness", "m_RollingResistance"] {
            nonnegative(f32_arg(&member(vm, &material, name)?)?)?;
        }
        finite(f32_arg(&member(vm, &material, "m_TangentSpeed")?)?)?;
        let mover = member(vm, value, "moverData")?;
        let push_limit = nonnegative(f32_arg(&member(vm, &mover, "m_PushLimit")?)?)?;
        let clip_velocity = bool_arg(&member(vm, &mover, "m_ClipVelocity")?)?;
        let raw = image(vm, value)?;
        Ok(Self {
            raw,
            push_limit,
            clip_velocity,
            contact: super::contact::Properties::read(vm, value, &material)?,
            density,
            start_mass,
        })
    }
    pub(super) fn value(&self, api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
        let ty = e.managed_type(vm, &api.name("PhysicsShapeDefinition"))?;
        vm.native_value_from_image(&ty, &self.raw)
    }
}
pub(super) fn set(vm: &Runtime, target: &mut Value, name: &str, value: Value) -> R<()> {
    let Value::Struct(s) = target else {
        return Err(host("invalid shape definition"));
    };
    let key = (&s.fields)
        .into_iter()
        .find_map(|(f, _)| {
            vm.assembly(f.assembly)
                .and_then(|a| a.field(f.token))
                .is_ok_and(|d| d.name == name)
                .then(|| f.clone())
        })
        .ok_or_else(|| host(format!("shape field {name} missing")))?;
    s.fields.insert(key, value);
    Ok(())
}

impl Shapes {
    // Report the affected body so a batch only recomputes each mass once.
    pub(super) fn write_definition(&mut self, id: u64, def: Definition) -> R<Option<u64>> {
        let item = self.get_mut(id)?;
        let refresh = (def.density != item.def.density).then_some(item.body);
        let changed = item.def.contact.changes_pair(def.contact);
        item.def = def;
        if changed {
            self.invalidate(id);
        }
        Ok(refresh)
    }

    pub(super) fn update_property(
        &mut self,
        id: u64,
        api: Api,
        e: &Engine,
        vm: &mut Runtime,
        field: &str,
        material: bool,
        value: Value,
    ) -> R<()> {
        let item = self.get_mut(id)?;
        let mut v = item.def.value(api, e, vm)?;
        if material {
            let mut m = member(vm, &v, "surfaceMaterial")?;
            set(vm, &mut m, field, value)?;
            set(vm, &mut v, "surfaceMaterial", m)?;
        } else {
            set(vm, &mut v, field, value)?;
        }
        let prev = item.def.contact;
        item.def = Definition::read(vm, &v)?;
        if prev.changes_pair(item.def.contact) {
            self.invalidate(id);
        }
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    for (op, field) in [
        ("SetContactEvents", "m_ContactEvents"),
        ("SetHitEvents", "m_HitEvents"),
    ] {
        api.bind(
            vm,
            e,
            &format!("PhysicsBody_{op}_Injected"),
            2,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let enabled = bool_arg(&a[1])?;
                let mut g = store(e)?;
                let ids = g.dynamics.body(id)?.shapes.clone();
                for key in ids {
                    let item = g.dynamics.shapes.get_mut(key)?;
                    let mut v = item.def.value(api, e, vm)?;
                    set(vm, &mut v, field, Value::I32(enabled as i32))?;
                    item.def = Definition::read(vm, &v)?;
                }
                Ok(None)
            },
        );
    }
    api.bind(
        vm,
        e,
        "PhysicsShape_GetDefaultDefinition_Injected",
        2,
        move |e, vm, a| {
            let v = match settings::project_definition(e, bool_arg(&a[0])?, "PhysicsShapeDefinition")? {
                Some(snapshot) => snapshot,
                None => defaults(api, e, vm)?,
            };
            put(vm, &a[1], v)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsShape_GetDefaultSurfaceMaterial_Injected",
        if e.since(6000, 5) { 2 } else { 1 },
        move |e, vm, a| {
            let v = surface(api, e, vm)?;
            put(vm, &a[a.len() - 1], v)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsShape_ReadDefinition_Injected",
        2,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let g = store(e)?;
            api.out(
                e,
                vm,
                "PhysicsShapeDefinition",
                &g.dynamics.shapes.get(id)?.def.raw,
                &a[1],
            )
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsShape_WriteDefinition_Injected",
        3,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            if bool_arg(&a[2])? {
                store(e)?.dynamics.shapes.get(id)?;
                // 6000.7 Linux: 0x15047c6 branches straight to the epilogue
                // at 0x150490f for extended-only writes on ordinary shapes.
                if e.since(6000, 7) {
                    return Ok(None);
                }
                return Err(host("extended-only shape definition update unsupported"));
            }
            let def = Definition::read(vm, &a[1])?;
            let mut g = store(e)?;
            if let Some(key) = g.dynamics.shapes.write_definition(id, def)? {
                g.dynamics.refresh_mass(key)?;
            }
            Ok(None)
        },
    );
    api.bind(vm, e, "PhysicsShape_GetDensity_Injected", 1, |e, vm, a| {
        let id = body_id(vm, &a[0])?;
        Ok(Some(Value::F32(
            store(e)?.dynamics.shapes.get(id)?.def.density,
        )))
    });
    api.bind(
        vm,
        e,
        "PhysicsShape_SetDensity_Injected",
        3,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let update = bool_arg(&a[2])?;
            let mut g = store(e)?;
            let item = g.dynamics.shapes.get_mut(id)?;
            let mut value = item.def.value(api, e, vm)?;
            set(vm, &mut value, "m_Density", a[1].clone())?;
            item.def = Definition::read(vm, &value)?;
            let key = item.body;
            if update {
                g.dynamics.refresh_mass(key)?;
            }
            Ok(None)
        },
    );

    for (op, field, material, structure) in [
        ("Friction", "m_Friction", true, false),
        ("Bounciness", "m_Bounciness", true, false),
        ("FrictionMixing", "m_FrictionMixing", true, false),
        ("BouncinessMixing", "m_BouncinessMixing", true, false),
        ("FrictionPriority", "m_FrictionPriority", true, false),
        ("BouncinessPriority", "m_BouncinessPriority", true, false),
        ("TangentSpeed", "m_TangentSpeed", true, false),
        ("RollingResistance", "m_RollingResistance", true, false),
        ("CustomColor", "m_CustomColor", true, true),
        ("SurfaceMaterial", "surfaceMaterial", false, true),
        ("ContactFilter", "contactFilter", false, true),
        ("MoverData", "moverData", false, true),
        ("IsTrigger", "m_IsTrigger", false, false),
        ("TriggerEvents", "m_TriggerEvents", false, false),
        (
            "ContactFilterCallbacks",
            "m_ContactFilterCallbacks",
            false,
            false,
        ),
        if e.since(6000, 7) {
            ("PreContactCallbacks", "m_PreContactCallbacks", false, false)
        } else {
            ("PreSolveCallbacks", "m_PreSolveCallbacks", false, false)
        },
        ("ContactEvents", "m_ContactEvents", false, false),
        ("HitEvents", "m_HitEvents", false, false),
        ("StartMassUpdate", "m_StartMassUpdate", false, false),
        ("StartStaticContacts", "m_StartStaticContacts", false, false),
    ] {
        api.bind(
            vm,
            e,
            &format!("PhysicsShape_Get{op}_Injected"),
            if structure { 2 } else { 1 },
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let mut v = store(e)?.dynamics.shapes.get(id)?.def.value(api, e, vm)?;
                if material {
                    v = member(vm, &v, "surfaceMaterial")?;
                }
                let field = member(vm, &v, field)?;
                if structure {
                    put(vm, &a[1], field)?;
                    Ok(None)
                } else {
                    Ok(Some(field))
                }
            },
        );
        if op.starts_with("Start") {
            continue;
        }
        api.bind(
            vm,
            e,
            &format!("PhysicsShape_Set{op}_Injected"),
            2,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let mut g = store(e)?;
                let value = deref(vm, &a[1])?;
                g.dynamics
                    .shapes
                    .update_property(id, api, e, vm, field, material, value)?;
                Ok(None)
            },
        );
    }
}
