// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::tests::vm;

fn snapshot(v: &Vm) -> Result<Vec<u8>> {
    let bytes = v.encode_save(usize::MAX, &Value::Null, 0, 20)?;
    Ok(records(&bytes, "cotomi context file")?[b"ccontext"].to_vec())
}

#[test]
fn nested_call_catch_and_local_alias_survive_a_real_return() -> Result<()> {
    // Return 42 into the suspended caller, then return the result.
    let code = [2, 0, 11, 42, 9, 0, 9, 0];
    let mut v = vm(&code)?;
    v.task.stack = vec![Value::Int(14), Value::Ref(0)];
    v.task.callers.push(Frame {
        scopes: vec![Scope {
            label: "main".into(),
            names: BTreeMap::from([("a".into(), 0)]),
            catch: Some(6),
            base: 0,
        }],
        ..Default::default()
    });
    v.task.frame = Frame {
        base: 1,
        resume: 6,
        scopes: vec![Scope {
            label: "child".into(),
            names: BTreeMap::from([("b".into(), 1)]),
            base: 1,
            catch: None,
        }],
        args: vec![],
    };
    let data = snapshot(&v)?;
    let mut restored = vm(&code)?;
    restored.restore_save(usize::MAX, &data, 100)?;
    assert_eq!(restored.task.callers[0].scopes[0].catch, Some(6));
    assert_eq!(restored.task.stack, v.task.stack);
    assert_eq!(restored.step(100)?, Effect::Next);
    assert_eq!(restored.step(100)?, Effect::Next);
    assert_eq!(restored.task.pc, 6);
    assert_eq!(restored.step(100)?, Effect::Halt);
    assert_eq!(restored.task.result, Some(Value::Int(42)));
    Ok(())
}

#[test]
fn typed_array_hash_cycle_and_alias_use_new_arena_slots() -> Result<()> {
    let mut v = vm(&[9, 1])?;
    let a = &mut v.variables;
    let Value::Table(h) = a.new_hash()? else {
        unreachable!()
    };
    let Value::Table(t) = a.new_array()? else {
        unreachable!()
    };
    a.dimension(t, &[4, 2], Value::Int(9))?;
    let k = Value::Str("numbers".into());
    a.add(h, Some("numbers".into()), Value::Table(t))?;
    a.add(h, Some("self".into()), Value::Table(h))?;
    let slot = a.lookup(h, k.clone())?;
    v.task.stack = vec![Value::Table(h), Value::Table(t), Value::Slot(slot)];
    let data = snapshot(&v)?;
    let mut loaded = vm(&[9, 1])?;
    loaded.variables.new_array()?;
    loaded.restore_save(usize::MAX, &data, 0)?;
    let Value::Table(hash) = loaded.task.stack[0] else {
        unreachable!()
    };
    let Value::Table(numbers) = loaded.task.stack[1] else {
        unreachable!()
    };
    let a = &mut loaded.variables;
    let root = a.lookup(hash, k)?;
    assert_eq!(a.slots[root], Value::Table(numbers));
    let cycle = a.lookup(hash, Value::Str("self".into()))?;
    assert_eq!(a.slots[cycle], Value::Table(hash));
    let i = a.lookup(numbers, Value::Int(3))?;
    let Value::Table(row) = a.slots[i] else {
        unreachable!()
    };
    let cell = a.lookup(row, Value::Int(1))?;
    assert_eq!(a.slots[cell], Value::Int(9));
    assert!(a.lookup(row, Value::Int(2)).is_err());
    Ok(())
}

#[test]
fn suspended_worker_rebases_time_and_rejoins_its_event() -> Result<()> {
    let mut v = vm(&[9, 1, 2, 0, 11, 33, 9, 0])?;
    for name in ["Thread", "ThreadEvent"] {
        let id = v.variables.allocate()?;
        v.variables.tables[id].class = Some(name.into());
        v.task.stack.push(Value::Table(id));
    }
    let [Value::Table(thread), Value::Table(event)] = v.task.stack[..] else {
        unreachable!()
    };
    v.events.insert(event, false);
    v.queue.push_back(Fiber {
        owner: Some(thread),
        pc: 2,
        wake: 34,
        stack: vec![Value::Table(event)],
        event_wait: Some((event, Some(51))),
        ..Default::default()
    });
    let mut data = snapshot(&v)?;
    let mut loaded = vm(&[9, 1, 2, 0, 11, 33, 9, 0])?;
    loaded.variables.new_array()?;
    loaded.restore_save(usize::MAX, &data, 1000)?;
    let [Value::Table(thread), Value::Table(event)] = loaded.task.stack[..] else {
        unreachable!()
    };
    assert_eq!(loaded.queue[0].event_wait, Some((event, Some(1031))));
    assert_eq!(loaded.queue[0].wake, 1014);
    assert_eq!(loaded.queue[0].stack, [Value::Table(event)]);
    loaded.event_call(event, "Set", &[], 1000)?;
    loaded.thread_call(thread, "GetThreadResult", &[], 1000)?;
    assert_eq!(loaded.step(1000)?, Effect::Sleep(14));
    for _ in 0..3 {
        loaded.step(1014)?;
    }
    assert_eq!(loaded.results.get(&thread), Some(&Value::Int(33)));
    let before = loaded.task.stack.clone();
    *data.last_mut().unwrap() = 128;
    assert!(loaded.restore_save(usize::MAX, &data, 0).is_err());
    assert_eq!(loaded.task.stack, before);
    assert_eq!(loaded.events[&event], true);
    Ok(())
}

#[test]
fn title_can_be_a_nested_hash_and_does_not_resume_execution() -> Result<()> {
    let mut v = vm(&[9, 1, 9, 1])?;
    let Value::Table(id) = v.variables.new_hash()? else {
        unreachable!()
    };
    let Value::Table(a) = v.variables.new_array()? else {
        unreachable!()
    };
    v.variables.add(a, None, Value::Str("label".into()))?;
    v.variables.add(id, Some("slot".into()), Value::Table(a))?;
    let data = v.encode_save(usize::MAX, &Value::Table(id), 2, 0)?;
    let mut loaded = vm(&[9, 1, 9, 1])?;
    let dst = loaded.variables.new_hash()?;
    loaded.task.stack.push(dst.clone());
    loaded.open_files.insert(8, std::io::Cursor::new(data));
    let mut pc = 0;
    loaded.load_save(8, &mut pc, Some(Value::Ref(0)), true, 0)?;
    assert_eq!(loaded.open_files[&8].position(), 0);
    assert_eq!(pc, 0);
    assert_eq!(loaded.task.stack[0], dst);
    let Value::Table(t) = dst else { unreachable!() };
    let k = loaded.variables.lookup(t, Value::Str("slot".into()))?;
    let Value::Table(t) = loaded.variables.slots[k] else {
        unreachable!()
    };
    let k = loaded.variables.lookup(t, Value::Int(0))?;
    assert_eq!(loaded.variables.slots[k], Value::Str("label".into()));
    Ok(())
}
