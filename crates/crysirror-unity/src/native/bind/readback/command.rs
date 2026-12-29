// SPDX-License-Identifier: MPL-2.0
//! Capture the destination lease at record time, but sample the source only
//! when the command executes. A buffer may be replayed more than once.
use super::super::{compute, graphics_format};
use super::*;

#[derive(Clone, Copy)]
enum Input {
    Buffer(Option<(i32, i32)>),
    Texture {
        mip: i32,
        region: Option<[i32; 6]>,
        format: Option<i32>,
    },
}

#[derive(Clone)]
pub(in crate::native::bind) enum Recorded {
    Wait,
    Read(Transfer),
}
#[derive(Clone)]
pub(in crate::native::bind) struct Transfer {
    input: Input,
    destination: Option<Destination>,
    callback: Option<Arc<RootedObject>>,
}
impl Recorded {
    pub(in crate::native::bind) fn parse(
        e: &Engine,
        vm: &mut Runtime,
        name: &str,
        args: &[Value],
    ) -> R<Option<Self>> {
        let name = name.strip_suffix("_Injected").unwrap_or(name);
        if name == "WaitAllAsyncReadbackRequests" {
            return Ok(Some(Self::Wait));
        }
        let Some(kind) = name.strip_prefix("Internal_RequestAsyncReadback_") else {
            return Ok(None);
        };
        let callback = match kind {
            "1" | "3" | "8" => 1,
            "2" | "5" | "9" => 3,
            "4" => 2,
            "6" => 8,
            "7" => 9,
            _ => return Err(host("unknown command buffer readback overload")),
        };
        if !(callback + 1..=callback + 2).contains(&args.len()) {
            return Err(host("readback command argument count"));
        }
        let input = match kind {
            "1" | "8" => Input::Buffer(None),
            "2" | "9" => Input::Buffer(Some((args[1].as_i32()?, args[2].as_i32()?))),
            _ => Input::Texture {
                mip: if kind == "3" { 0 } else { args[1].as_i32()? },
                region: if matches!(kind, "6" | "7") {
                    Some([
                        args[2].as_i32()?,
                        args[3].as_i32()?,
                        args[4].as_i32()?,
                        args[5].as_i32()?,
                        args[6].as_i32()?,
                        args[7].as_i32()?,
                    ])
                } else {
                    None
                },
                format: if matches!(kind, "5" | "7") {
                    Some(args[callback - 1].as_i32()?)
                } else {
                    None
                },
            },
        };
        let destination = match args.get(callback + 1) {
            None => None,
            Some(v) => Destination::read(e, vm, v)?,
        };
        let callback = match &args[callback] {
            Value::Null => None,
            v => Some(Arc::new(vm.root(v.as_object()?)?)),
        };
        Ok(Some(Self::Read(Transfer {
            input,
            callback,
            destination,
        })))
    }

    pub(in crate::native::bind) fn execute(
        self,
        e: &Engine,
        vm: &mut Runtime,
        args: &[Value],
    ) -> R<()> {
        let Self::Read(t) = self else {
            return complete(e, vm, None);
        };
        let src = match t.input {
            Input::Buffer(slice) => {
                compute::readback_range(e, vm, &args[0], slice)?.map(|(p, n)| Source::Buffer(p, n))
            }
            Input::Texture {
                mip,
                region,
                format,
            } => {
                let id = e.world()?.id(&args[0])?;
                let format = format
                    .map(|f| {
                        if e.since(2019, 0) {
                            graphics_format::texture_id(f)
                        } else {
                            Ok(f)
                        }
                    })
                    .transpose();
                match format {
                    Ok(fmt) => capture(e, id, mip, region, fmt)?
                        .map(|(layers, dims)| Source::Texture(layers, dims)),
                    Err(_) => None,
                }
            }
        };
        let mut q = requests(e)?;
        let h = q
            .next
            .checked_add(1)
            .ok_or_else(|| host("readback handle overflow"))?;
        let mut r = stage(vm, src, t.destination)?;
        r.callback = t.callback;
        q.next = h;
        q.live.insert(h, r);
        Ok(())
    }
}
