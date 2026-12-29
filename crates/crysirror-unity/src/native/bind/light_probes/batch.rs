// SPDX-License-Identifier: MPL-2.0
//! 2018.1.9f2 CoreModule MethodDefs 1147/1148 validate the public
//! array/List overloads, then pass arrays and a logical length to 1149.
//! The List backing arrays can be longer than Count, including the inputs.
use super::{Engine, R, Runtime, SH, Value, current_probes, host, interpolate};
use crysirror_dotnet::clr::{Error, value::ManagedByRef::ArrayElement};

pub(super) fn calculate(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let [positions, count, light, shade] = a else {
        return Err(host("unexpected LightProbes interpolation ABI"));
    };
    let argument = |message: &str| Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: message.into(),
        stack_trace: vec![],
    };
    if positions.is_null() {
        return Err(Error::Managed {
            type_name: "System.ArgumentNullException".into(),
            message: "positions".into(),
            stack_trace: vec![],
        });
    }
    if light.is_null() && shade.is_null() {
        return Err(argument(
            "Argument lightProbes and occlusionProbes cannot both be null.",
        ));
    }
    let n = usize::try_from(count.as_i32()?).map_err(|_| argument("negative light probe count"))?;
    if n == 0 {
        return Ok(None);
    }
    // Defensive checks for direct icall users. Validate *both* destination
    // ranges before publishing any result, without cloning entire arrays.
    let checked = |value: &Value, message| {
        let array = value.as_object()?;
        vm.read_byref(&ArrayElement {
            array,
            index: n - 1,
        })
        .map_err(|_| argument(message))?;
        Ok::<_, Error>(array)
    };
    let positions = checked(positions, "count exceeds positions length")?;
    let light = (!light.is_null())
        .then(|| {
            checked(
                light,
                "Argument lightProbes has less elements than positions",
            )
        })
        .transpose()?;
    let shade = (!shade.is_null())
        .then(|| {
            checked(
                shade,
                "Argument occlusionProbes has less elements than positions",
            )
        })
        .transpose()?;
    let probes = current_probes(e, vm)?;
    for index in 0..n {
        let position = vm.read_byref(&ArrayElement {
            array: positions,
            index,
        })?;
        let p = e.layouts.vec3(vm, &position)?;
        let (sh, occlusion) = interpolate(e, &probes, p, None)?;
        if let Some(array) = light {
            let v = e.layouts.make(vm, SH, &sh)?;
            vm.write_byref(&ArrayElement { array, index }, v)?;
        }
        if let Some(array) = shade {
            let v = e.layouts.make(vm, "UnityEngine.Vector4", &occlusion)?;
            vm.write_byref(&ArrayElement { array, index }, v)?;
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
