// SPDX-License-Identifier: MPL-2.0
//! Win64 2019.1 AudioModule command and request ABI. Handles carry their
//! parent graph. Edits enter the same command queue as Unity.Audio.
use super::*;
use crate::native::bind::jobs::schedule;

const REQUEST: &str = "Unity.Experimental.Audio.DSPNodeUpdateRequestHandle";
const RESOURCE: &str = "Unity.Experimental.Audio.ResourceContext";

struct Block {
    owner: H,
    id: H,
}

impl Block {
    fn read(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let owner = read(vm, v, "m_Graph")?;
        let id = read(vm, v, "m_Handle")?;
        let d = dsp(e)?;
        let g = checked(&d, vm, owner)?;
        if !d.graphs[&g].blocks.contains_key(&id.node) || live_id(vm, id)?.is_none() {
            return Err(argument("Invalid Handle"));
        }
        Ok(Self { owner, id })
    }
    // 4174F0,4176C0,4177B0. A node or connection created earlier in
    // this block already has a generation, but no slot until BeginMix.
    fn member(&self, vm: &mut Runtime, v: &Value, connection: bool, allow_root: bool) -> R<H> {
        let h = read(vm, v, "m_Handle")?;
        let owner = read(vm, v, "m_Graph")?;
        if owner != self.owner {
            return Err(argument(if connection {
                "Command block and DSPConnection do not have the same parent graph"
            } else {
                "Command block and DSPNode do not have the same parent graph"
            }));
        }
        match valid(vm, h)? {
            None => Err(argument("Invalid Handle")),
            Some(0) if !connection && !allow_root => {
                Err(argument("Cannot modify root DSPGraph node"))
            }
            _ => Ok(h),
        }
    }
    fn node(&self, vm: &mut Runtime, v: &Value) -> R<H> {
        self.member(vm, v, false, false)
    }
    fn push(&self, e: &Engine, cmd: Cmd) -> R<Option<Value>> {
        let mut d = dsp(e)?;
        let queue = d
            .graphs
            .get_mut(&self.owner.node)
            .and_then(|g| g.blocks.get_mut(&self.id.node))
            .ok_or_else(|| argument("Invalid Handle"))?;
        queue.push(cmd);
        Ok(None)
    }
    fn output(&self, e: &Engine, vm: &mut Runtime, v: &Value) -> R<H> {
        let h = dsp(e)?.handles.alloc(vm, e)?;
        write(vm, v, h, Some(self.owner))?;
        Ok(h)
    }
}

fn input(a: &Value) -> R<usize> {
    Ok(a.as_native_int()? as usize)
}

fn install_edits(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        BLOCK,
        &["Internal_CreateDSPNode"],
        8,
        true,
        |e, vm, a| {
            let b = Block::read(e, vm, &a[0])?;
            let reflection = a[2].as_native_int()?;
            let job = input(&a[3])?;
            let (params, providers) = descriptions(vm, &a[4..])?;
            let node = b.output(e, vm, &a[1])?;
            b.push(
                e,
                Cmd::Create {
                    node,
                    reflection,
                    job,
                    params,
                    providers,
                },
            )
        },
    );
    on(
        vm,
        e,
        BLOCK,
        &["Internal_ReleaseDSPNode"],
        2,
        true,
        |e, vm, a| {
            let b = Block::read(e, vm, &a[0])?;
            b.push(e, Cmd::Release(b.node(vm, &a[1])?))
        },
    );
    for (name, inlet) in [
        ("Internal_AddInletPort", true),
        ("Internal_AddOutletPort", false),
    ] {
        on(vm, e, BLOCK, &[name], 4, true, move |e, vm, a| {
            let b = Block::read(e, vm, &a[0])?;
            let node = b.node(vm, &a[1])?;
            let channels = a[2].as_i32()?;
            let format = a[3].as_i32()?;
            let frames = dsp(e)?.graphs[&b.owner.node].buffer_size;
            if (channels as u32)
                .checked_mul(frames)
                .is_none_or(|n| n > 16 * 1024 * 1024)
            {
                return Err(exception(
                    "System.OutOfMemoryException",
                    "DSP port exceeds mixer capacity",
                ));
            }
            b.push(
                e,
                Cmd::Port {
                    node,
                    channels,
                    format,
                    inlet,
                },
            )
        });
    }
    for (name, connect) in [("Internal_Connect", true), ("Internal_Disconnect", false)] {
        on(
            vm,
            e,
            BLOCK,
            &[name],
            if connect { 6 } else { 5 },
            true,
            move |e, vm, a| {
                let b = Block::read(e, vm, &a[0])?;
                let output = b.node(vm, &a[1])?;
                let input = b.member(vm, &a[3], false, true)?;
                let output_port = a[2].as_i32()?;
                let input_port = a[4].as_i32()?;
                let cmd = if connect {
                    let connection = b.output(e, vm, &a[5])?;
                    Cmd::Connect {
                        connection,
                        output,
                        output_port,
                        input,
                        input_port,
                    }
                } else {
                    Cmd::Disconnect {
                        output,
                        output_port,
                        input,
                        input_port,
                    }
                };
                b.push(e, cmd)
            },
        );
    }
    on(
        vm,
        e,
        BLOCK,
        &["Internal_DisconnectByHandle"],
        2,
        true,
        |e, vm, a| {
            let b = Block::read(e, vm, &a[0])?;
            b.push(e, Cmd::DisconnectHandle(b.member(vm, &a[1], true, true)?))
        },
    );
    on(vm, e, BLOCK, &["Internal_SetFloat"], 6, true, |e, vm, a| {
        let b = Block::read(e, vm, &a[0])?;
        let node = b.node(vm, &a[1])?;
        b.push(
            e,
            Cmd::SetFloat {
                node,
                reflection: a[2].as_native_int()?,
                index: a[3].as_i32()? as u32,
                value: a[4].as_f32()?,
                length: a[5].as_i32()? as u32,
            },
        )
    });
    for (name, sustain) in [
        ("Internal_AddFloatKey", false),
        ("Internal_SustainFloat", true),
    ] {
        on(
            vm,
            e,
            BLOCK,
            &[name],
            if sustain { 5 } else { 6 },
            true,
            move |e, vm, a| {
                let b = Block::read(e, vm, &a[0])?;
                let node = b.node(vm, &a[1])?;
                let clock = a[4].as_i64()? as u64;
                if clock < dsp(e)?.graphs[&b.owner.node].clock {
                    return Err(argument(if sustain {
                        "Cannot schedule new sustain in DSP clock past"
                    } else {
                        "Cannot schedule new key in DSP clock past"
                    }));
                }
                let value = if sustain { 0. } else { a[5].as_f32()? };
                b.push(
                    e,
                    Cmd::Key {
                        node,
                        reflection: a[2].as_native_int()?,
                        index: a[3].as_i32()? as u32,
                        clock,
                        value,
                        sustain,
                    },
                )
            },
        );
    }
    on(
        vm,
        e,
        BLOCK,
        &["Internal_SetAttenuation"],
        5,
        true,
        |e, vm, a| {
            let b = Block::read(e, vm, &a[0])?;
            let connection = b.member(vm, &a[1], true, true)?;
            let value = attenuation(vm, &a[2], a[3].as_i32()? as u8)?;
            b.push(
                e,
                Cmd::Attenuation {
                    connection,
                    value,
                    length: a[4].as_i32()? as u32,
                },
            )
        },
    );
    for (name, sustain) in [
        ("Internal_AddAttenuationKey", false),
        ("Internal_SustainAttenuation", true),
    ] {
        on(
            vm,
            e,
            BLOCK,
            &[name],
            if sustain { 3 } else { 5 },
            true,
            move |e, vm, a| {
                let b = Block::read(e, vm, &a[0])?;
                let connection = b.member(vm, &a[1], true, true)?;
                let clock = a[2].as_i64()? as u64;
                // 4179A0/4181B0 defer the clock check to command execution.
                let value = if sustain {
                    [0.; 4]
                } else {
                    attenuation(vm, &a[3], a[4].as_i32()? as u8)?
                };
                b.push(
                    e,
                    Cmd::AttenuationKey {
                        connection,
                        clock,
                        value,
                        sustain,
                    },
                )
            },
        );
    }
    for (name, insert) in [
        ("Internal_SetSampleProvider", false),
        ("Internal_InsertSampleProvider", true),
    ] {
        on(vm, e, BLOCK, &[name], 5, true, move |e, vm, a| {
            let b = Block::read(e, vm, &a[0])?;
            let node = b.node(vm, &a[1])?;
            let (item, index, id) = (a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?);
            // Setting a null provider clears an existing fixed slot. This
            // version takes no ownership flag and never disposes the source.
            if insert || id != 0 {
                check_provider(e, id)?;
            }
            b.push(
                e,
                Cmd::Provider {
                    node,
                    item,
                    index,
                    id,
                    destroy: false,
                    insert,
                },
            )
        });
    }
    on(
        vm,
        e,
        BLOCK,
        &["Internal_RemoveSampleProvider"],
        4,
        true,
        |e, vm, a| {
            let b = Block::read(e, vm, &a[0])?;
            let node = b.node(vm, &a[1])?;
            b.push(
                e,
                Cmd::RemoveProvider {
                    node,
                    item: a[2].as_i32()?,
                    index: a[3].as_i32()?,
                },
            )
        },
    );
}

fn request(e: &Engine, vm: &mut Runtime, v: &Value) -> R<(H, H)> {
    let owner = read(vm, v, "m_Graph")?;
    let h = read(vm, v, "m_Handle")?;
    let d = dsp(e)?;
    let g = checked(&d, vm, owner)?;
    if !d.graphs[&g].requests.contains_key(&h.node) || live_id(vm, h)?.is_none() {
        return Err(argument("Invalid Handle"));
    }
    Ok((owner, h))
}

fn install_requests(vm: &mut Runtime, e: &Shared) {
    for (name, reply) in [
        ("Internal_UpdateAudioJob", false),
        ("Internal_CreateUpdateRequest", true),
    ] {
        on(
            vm,
            e,
            BLOCK,
            &[name],
            if reply { 7 } else { 5 },
            true,
            move |e, vm, a| {
                let b = Block::read(e, vm, &a[0])?;
                let node = b.node(vm, &a[1])?;
                let i = if reply { 4 } else { 2 };
                let update = input(&a[i])?;
                let update_reflection = a[i + 1].as_native_int()?;
                let reflection = a[i + 2].as_native_int()?;
                let request = if reply {
                    let callback = if a[3].is_null() {
                        None
                    } else {
                        Some(vm.root(a[3].as_object()?)?)
                    };
                    let h = b.output(e, vm, &a[2])?;
                    set_id(vm, h, 0)?;
                    let fence = schedule::external_fence(e)?;
                    dsp(e)?
                        .graphs
                        .get_mut(&b.owner.node)
                        .unwrap()
                        .requests
                        .insert(
                            h.node,
                            graph::Request {
                                node,
                                callback,
                                update: 0,
                                error: false,
                                fence,
                            },
                        );
                    Some(h)
                } else {
                    None
                };
                b.push(
                    e,
                    Cmd::Update {
                        node,
                        request,
                        update,
                        update_reflection,
                        reflection,
                    },
                )
            },
        );
    }
    on(
        vm,
        e,
        REQUEST,
        &["Internal_GetUpdateJobData"],
        1,
        true,
        |e, vm, a| {
            let (o, h) = request(e, vm, &a[0])?;
            let update = dsp(e)?.graphs[&o.node].requests[&h.node].update;
            Ok(Some(Value::NativeInt(update as isize)))
        },
    );
    on(
        vm,
        e,
        REQUEST,
        &["Internal_HasError"],
        1,
        true,
        |e, vm, a| {
            let (o, h) = request(e, vm, &a[0])?;
            let error = dsp(e)?.graphs[&o.node].requests[&h.node].error;
            Ok(math::boolean(error))
        },
    );
    on(
        vm,
        e,
        REQUEST,
        &["Internal_GetDSPNode"],
        2,
        true,
        |e, vm, a| {
            let (o, h) = request(e, vm, &a[0])?;
            let node = dsp(e)?.graphs[&o.node].requests[&h.node].node;
            write(vm, &a[1], node, Some(o))?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        REQUEST,
        &["Internal_GetFence"],
        2,
        true,
        |e, vm, a| {
            let (o, h) = request(e, vm, &a[0])?;
            let id = dsp(e)?.graphs[&o.node].requests[&h.node].fence;
            let handle = schedule::handle(e, vm, id)?;
            math::put(vm, &a[1], handle)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        REQUEST,
        &["Internal_Dispose"],
        1,
        true,
        |e, vm, a| {
            let (o, h) = request(e, vm, &a[0])?;
            let r = {
                let mut d = dsp(e)?;
                let r = d
                    .graphs
                    .get_mut(&o.node)
                    .unwrap()
                    .requests
                    .remove(&h.node)
                    .unwrap();
                d.handles.flush(vm, h)?;
                r
            };
            schedule::signal_fence(e, r.fence)?;
            free_memory(e, vm, r.update)?;
            Ok(None)
        },
    );
}

fn context(e: &Engine, vm: &mut Runtime, p: usize) -> R<(usize, H)> {
    let d = dsp(e)?;
    let g = *d
        .node_graphs
        .get(&p)
        .ok_or_else(|| argument("Invalid Handle"))?;
    let graph = d
        .graphs
        .get(&g)
        .ok_or_else(|| argument("Invalid Graph Handle"))?;
    let h = graph
        .nodes
        .iter()
        .flatten()
        .find(|n| n.handle.node == p)
        .ok_or_else(|| argument("Invalid Handle"))?
        .handle;
    if live_id(vm, h)?.is_none() {
        return Err(argument("Invalid Handle"));
    }
    Ok((g, h))
}

pub(in crate::native::bind::dsp) fn release_arrays(e: &Engine, vm: &mut Runtime, node: H) -> R<()> {
    let mut d = dsp(e)?;
    let addresses: Vec<_> = d
        .legacy_allocations
        .iter()
        .filter_map(|(&p, &h)| (h == node).then_some(p))
        .collect();
    for p in addresses {
        d.legacy_allocations.remove(&p);
        vm.release_domain_storage(p)?;
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    install_edits(vm, e);
    install_requests(vm, e);
    on(
        vm,
        e,
        RESOURCE,
        &["Internal_AllocateArray"],
        2,
        true,
        |e, vm, a| {
            let (_, node) = context(e, vm, input(&a[0])?)?;
            let len =
                usize::try_from(a[1].as_i32()?).map_err(|_| argument("Invalid array size"))?;
            let p = vm.allocate_domain_storage(len.max(1), 8)?;
            dsp(e)?.legacy_allocations.insert(p, node);
            Ok(Some(Value::NativeInt(p as isize)))
        },
    );
    on(
        vm,
        e,
        RESOURCE,
        &["Internal_FreeArray"],
        2,
        true,
        |e, vm, a| {
            let (_, node) = context(e, vm, input(&a[0])?)?;
            let p = input(&a[1])?;
            let mut d = dsp(e)?;
            if d.legacy_allocations.get(&p) != Some(&node) {
                return Err(argument("Invalid resource array"));
            }
            d.legacy_allocations.remove(&p);
            vm.release_domain_storage(p)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        "Unity.Experimental.Audio.ExecuteContextInternal",
        &["Internal_PostEvent"],
        4,
        true,
        |e, vm, a| {
            let (g, node) = context(e, vm, input(&a[0])?)?;
            let hash = a[1].as_i64()?;
            let size =
                usize::try_from(a[3].as_i32()?).map_err(|_| argument("Invalid event size"))?;
            let bytes = payload(vm, &a[2], size)?;
            dsp(e)?
                .graphs
                .get_mut(&g)
                .unwrap()
                .events
                .push_back(Event::Node { node, hash, bytes });
            Ok(None)
        },
    );
}
