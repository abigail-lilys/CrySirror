// SPDX-License-Identifier: MPL-2.0
//! A contact can be rejected before the solver runs. The early ABI returns
//! a boolean. In 6000.7 Unity writes the edited manifold back through the
//! native pointer (including the deprecated boolean adapter in the IL).
use super::*;

fn readback(e: &Engine, vm: &mut Runtime, v: &Value, m: &mut Manifold) -> R<()> {
    let n = member(vm, v, "m_PointCount")?.as_i32()?;
    if !(0..=2).contains(&n) {
        return Err(host("invalid pre-contact point count"));
    }
    m.count = n as usize;
    if n == 0 {
        return Ok(());
    }
    let normal = vector(e, vm, v, "m_Normal")?;
    if !normal.is_finite() || normal.length_squared() < f32::EPSILON {
        return Err(host("invalid pre-contact normal"));
    }
    m.normal = normal.normalize();
    let points = member(vm, v, "m_Points")?;
    for (i, p) in m.points.iter_mut().take(m.count).enumerate() {
        let item = member(
            vm,
            &points,
            if i == 0 {
                "m_ContactInfo0"
            } else {
                "m_ContactInfo1"
            },
        )?;
        let pa = m.origin_a + vector(e, vm, &item, "m_AnchorA")?;
        let pb = m.origin_b + vector(e, vm, &item, "m_AnchorB")?;
        let point = pa.lerp(pb, 0.5);
        if !point.is_finite() {
            return Err(host("invalid pre-contact anchors"));
        }
        p.point = point;
        p.feature = member(vm, &item, "m_Id")?.as_i32()? as u16;
        p.separation = finite(f32_arg(&member(vm, &item, "m_Separation")?)?)?;
    }
    Ok(())
}

pub(super) fn evaluate(
    api: Api,
    e: &Engine,
    vm: &mut Runtime,
    world: &Value,
    req: contact::Request,
) -> R<Manifold> {
    let name = api.name("PhysicsEvents");
    let module = e.managed_type(vm, &name)?.assembly;
    let mut m = req.manifold;
    let [a, b] = req.ids;
    let mut fields = vec![
        ("m_PhysicsWorld", world.clone()),
        ("m_ShapeA", shape(api, e, vm, a)?),
        ("m_ShapeB", shape(api, e, vm, b)?),
    ];
    for (enabled, op) in [
        (req.filter, "ContactFilter"),
        (
            req.pre,
            if e.since(6000, 7) {
                "PreContact"
            } else {
                "PreSolve"
            },
        ),
    ] {
        if !enabled {
            continue;
        }
        let event_type = api.name(&format!("PhysicsEvents+{op}Event"));
        let method = format!("Send{op}Callback");
        if op == "PreContact" {
            let mut value = m.value(api, e, vm, false)?;
            let ty = vm.runtime_type(&value)?;
            let len = vm
                .unmanaged_size(&ty)?
                .filter(|v| *v > 0 && *v <= 4096)
                .ok_or_else(|| host("invalid manifold layout"))?;
            let ptr = vm.allocate_domain_storage(len, 16)?;
            let result = (|| -> R<()> {
                for id in req.ids {
                    let target = store(e)?.dynamics.callback(vm, "Shape", id);
                    let Some(t) = target else { continue };
                    fields.push(("manifold", value.clone()));
                    let event = named(e, vm, &event_type, &fields)?;
                    fields.pop();
                    let initial = vm.native_value_image(&ty, &value)?;
                    vm.write_native(ptr, &initial)?;
                    vm.invoke_static(
                        module,
                        &name,
                        &method,
                        &[
                            Value::Object(t.object()),
                            event,
                            Value::NativeInt(ptr as isize),
                        ],
                    )?;
                    let out = vm.read_native(ptr, len)?;
                    if out != initial {
                        value = vm.native_value_from_image(&ty, &out)?;
                        readback(e, vm, &value, &mut m)?;
                        if m.count == 0 {
                            break;
                        }
                    }
                }
                Ok(())
            })();
            vm.release_domain_storage(ptr)?;
            result?;
        } else {
            if op == "PreSolve" {
                let i =
                    usize::from(m.count == 2 && m.points[1].separation < m.points[0].separation);
                fields.push(("m_Point", e.layouts.new_vec2(vm, m.points[i].point)?));
                fields.push(("m_Normal", e.layouts.new_vec2(vm, m.normal)?));
            }
            let event = named(e, vm, &event_type, &fields)?;
            for id in req.ids {
                let target = store(e)?.dynamics.callback(vm, "Shape", id);
                let Some(t) = target else { continue };
                let allow = vm
                    .invoke_static(
                        module,
                        &name,
                        &method,
                        &[Value::Object(t.object()), event.clone()],
                    )?
                    .ok_or_else(|| host("contact decision missing"))?;
                if !bool_arg(&allow)? {
                    m.count = 0;
                    return Ok(m);
                }
            }
        }
    }
    Ok(m)
}
