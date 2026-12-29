// SPDX-License-Identifier: MPL-2.0
use super::*;
use std::collections::HashSet;

// Bound guest-controlled port allocations, including sparse connections.
const MAX_PORTS: i32 = 65536;

impl Tables {
    fn drop_node(&mut self, id: isize) {
        if let Some(node) = self.playables.remove(&id) {
            for index in 0..node.inputs.len() {
                self.ports.remove(&(id, index));
            }
            if node.kind == Some(super::super::animation::ACP) {
                super::super::animation::release_controller_node(id);
            }
        }
    }

    pub(super) fn drop_graph(&mut self, graph: isize) {
        if let Some(g) = self.graphs.remove(&graph) {
            for (o, _) in g.outputs {
                self.outputs.remove(&o);
            }
            for node in g.playables {
                self.drop_node(node);
            }
            self.owned.retain(|_, v| *v != graph);
        }
    }

    pub(super) fn connect(
        &mut self,
        graph: isize,
        src: isize,
        port: i32,
        dst: isize,
        input: i32,
    ) -> bool {
        if src == dst || !(0..MAX_PORTS).contains(&port) || !(0..MAX_PORTS).contains(&input) {
            return false;
        }
        let (port, input) = (port as usize, input as usize);
        let (Some(s), Some(d)) = (self.playables.get(&src), self.playables.get(&dst)) else {
            return false;
        };
        if s.graph != graph
            || d.graph != graph
            || s.outputs.get(port).is_some_and(|&x| x != 0)
            || d.inputs.get(input).is_some_and(|x| x.0 != 0)
        {
            return false;
        }
        let s = self.playables.get_mut(&src).unwrap();
        if s.outputs.len() <= port {
            s.outputs.resize(port + 1, 0)
        }
        s.outputs[port] = dst;
        let d = self.playables.get_mut(&dst).unwrap();
        if d.inputs.len() <= input {
            d.inputs.resize(input + 1, (0, 0.))
        }
        d.inputs[input].0 = src;
        self.ports.insert((dst, input), port);
        true
    }

    pub(super) fn disconnect(&mut self, dst: isize, index: usize) {
        let Some(port) = self.ports.remove(&(dst, index)) else {
            return;
        };
        let Some(input) = self
            .playables
            .get_mut(&dst)
            .and_then(|p| p.inputs.get_mut(index))
        else {
            return;
        };
        let src = std::mem::take(&mut input.0);
        if let Some(out) = self
            .playables
            .get_mut(&src)
            .and_then(|p| p.outputs.get_mut(port))
        {
            *out = 0
        }
    }

    pub(super) fn resize_ports(&mut self, id: isize, n: i32, inputs: bool) -> R<()> {
        if !(0..=MAX_PORTS).contains(&n) {
            return Err(host("playable port count outside supported range"));
        }
        let n = n as usize;
        let p = self.playables.get(&id).ok_or_else(|| kinds::invalid(id))?;
        if inputs {
            for i in n..p.inputs.len() {
                self.disconnect(id, i)
            }
            self.playables
                .get_mut(&id)
                .unwrap()
                .inputs
                .resize(n, (0, 0.));
        } else {
            if n < p.outputs.len() {
                let removed: Vec<_> = self
                    .ports
                    .iter()
                    .filter_map(|(&(d, i), &port)| {
                        (port >= n && self.playables[&d].inputs[i].0 == id).then_some((d, i))
                    })
                    .collect();
                for (d, i) in removed {
                    self.disconnect(d, i)
                }
            }
            self.playables.get_mut(&id).unwrap().outputs.resize(n, 0);
        }
        Ok(())
    }

    pub(super) fn remove_nodes(&mut self, g: isize, root: isize, recursive: bool) -> R<()> {
        let mut removed = HashSet::new();
        let mut todo = vec![root];
        while let Some(h) = todo.pop() {
            if !removed.insert(h) {
                continue;
            }
            let p = self
                .playables
                .get(&h)
                .filter(|p| p.graph == g)
                .ok_or_else(|| host("invalid playable or graph mismatch"))?;
            if recursive {
                todo.extend(p.inputs.iter().map(|x| x.0).filter(|&id| id != 0))
            }
        }
        let graph = self
            .graphs
            .get_mut(&g)
            .ok_or_else(|| host("invalid PlayableGraph"))?;
        graph.playables.retain(|id| !removed.contains(id));
        for (o, _) in &graph.outputs {
            if let Some(out) = self.outputs.get_mut(o)
                && removed.contains(&out.source)
            {
                out.source = 0
            }
        }
        let edges: Vec<_> = self
            .ports
            .keys()
            .copied()
            .filter(|&(d, i)| {
                removed.contains(&d) || removed.contains(&self.playables[&d].inputs[i].0)
            })
            .collect();
        for (d, i) in edges {
            self.disconnect(d, i)
        }
        for id in removed {
            self.drop_node(id);
        }
        Ok(())
    }
}

#[test]
fn parallel_ports_and_graph_lifetimes() {
    let mut t = Tables::default();
    t.graphs.insert(11, Graph::default());
    t.graphs.insert(12, Graph::default());
    let src = add_node(&mut t, 11).unwrap();
    let dst = add_node(&mut t, 11).unwrap();
    let foreign = add_node(&mut t, 12).unwrap();
    assert!(!t.connect(11, src, 0, foreign, 0));
    assert!(!t.connect(11, src, MAX_PORTS, dst, 0));
    assert!(t.resize_ports(src, -1, false).is_err());
    assert!(t.playables[&src].outputs.is_empty());
    assert!(t.connect(11, src, 0, dst, 1));
    assert!(t.connect(11, src, 1, dst, 0));
    t.resize_ports(src, 1, false).unwrap();
    assert_eq!(t.playables[&dst].inputs[0].0, 0);
    assert_eq!(t.playables[&dst].inputs[1].0, src);
    assert!(!t.connect(11, src, 0, dst, 0));
    assert!(t.remove_nodes(12, dst, true).is_err());
    t.remove_nodes(11, dst, true).unwrap();
    assert!(t.ports.is_empty());
    assert!(t.graphs[&11].playables.is_empty());
    assert!(t.playables.contains_key(&foreign));
    t.drop_graph(12);
    assert!(t.playables.is_empty());
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // Linux 2023.2.22f1 PlayableHandleBindings, d295d0 and d29620.
    // Input edges carry the source port. The reverse query searches the
    // destination's inputs by source identity, even with parallel edges.
    for (name, from_input) in [
        ("GetOutputPortFromInputIndex", true),
        ("GetInputPortFromOutputIndex", false),
    ] {
        on(vm, e, HANDLE, &[name], 1, false, move |_, vm, a| {
            let h = handle(vm, &a[0])?;
            let t = tables()?;
            let node = t.playables.get(&h).ok_or_else(|| kinds::invalid(h))?;
            let index = usize::try_from(a[1].as_i32()?).ok();
            let port = index.and_then(|index| {
                if from_input {
                    t.ports.get(&(h, index)).copied()
                } else {
                    let target = t.playables.get(node.outputs.get(index)?)?;
                    target.inputs.iter().position(|&(src, _)| src == h)
                }
            });
            Ok(Some(Value::I32(port.map_or(-1, |i| i as i32))))
        });
    }
}

#[test]
#[ignore = "2023.2.22f1 Linux Mono CoreModule"]
fn original_playable_opposite_ports() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&std::env::var("UNITY_FRAMEWORK_VERSION")?, [64, 64], Some(24));
    bind::install(&mut vm, &e);
    let graph_ty = vm.find_type(core, GRAPH)?;
    let graph = vm.invoke_static(core, GRAPH, "Create", &[])?.unwrap();
    let boxed = vm.box_value(graph, &graph_ty)?.as_object()?;
    let _graph = vm.root(boxed)?;
    let graph = Value::ByRef(ManagedByRef::Boxed(boxed));
    let make = vm.find_method(core, GRAPH, "CreatePlayableHandle", 0)?;
    let ty = vm.find_type(core, HANDLE)?;
    let mut node = || -> anyhow::Result<_> {
        let h = vm.invoke(make.clone(), std::slice::from_ref(&graph))?.unwrap();
        let boxed = vm.box_value(h, &ty)?.as_object()?;
        Ok((vm.root(boxed)?, Value::ByRef(ManagedByRef::Boxed(boxed))))
    };
    let (_src, src) = node()?;
    let (_dst, dst) = node()?;
    let to_out = vm.find_method(core, HANDLE, "GetOutputPortFromInputIndex", 1)?;
    let to_in = vm.find_method(core, HANDLE, "GetInputPortFromOutputIndex", 1)?;
    let check = |vm: &mut Runtime, out, input, expected_in, expected_out| -> anyhow::Result<()> {
        assert_eq!(vm.invoke(to_out.clone(), &[dst.clone(), Value::I32(input)])?, Some(Value::I32(expected_out)));
        assert_eq!(vm.invoke(to_in.clone(), &[src.clone(), Value::I32(out)])?, Some(Value::I32(expected_in)));
        Ok(())
    };
    let connect = vm.find_method(core, GRAPH, "ConnectInternal", 4)?;
    let disconnect = vm.find_method(core, GRAPH, "DisconnectInternal", 2)?;
    let (Value::ByRef(s), Value::ByRef(d)) = (&src, &dst) else { unreachable!() };
    let src_handle = vm.read_byref(s)?;
    let dst_handle = vm.read_byref(d)?;
    for (out, input) in [(2, 3), (4, 1)] {
        let args = [graph.clone(), src_handle.clone(), Value::I32(out), dst_handle.clone(), Value::I32(input)];
        assert_eq!(vm.invoke(connect.clone(), &args)?, Some(Value::I32(1)));
        check(&mut vm, out, input, input, out)?;
    }
    check(&mut vm, 2, 3, 1, 2)?;
    for i in [-1, 0, i32::MAX] {
        check(&mut vm, i, i, -1, -1)?;
    }
    vm.invoke(disconnect, &[graph.clone(), dst_handle, Value::I32(1)])?;
    check(&mut vm, 2, 3, 3, 2)?;
    check(&mut vm, 4, 1, -1, -1)?;
    let destroy = vm.find_method(core, GRAPH, "Destroy", 0)?;
    vm.invoke(destroy, &[graph])?;
    assert!(vm.invoke(to_in, &[src, Value::I32(2)]).is_err());
    Ok(())
}
