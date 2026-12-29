// SPDX-License-Identifier: MPL-2.0
use super::*;
use crysirror_guest_x64::il2cpp::InvokeArg;

#[test]
#[ignore = "requires an installed Win64 IL2CPP player retaining PlayerLoop.GetCurrent and Set"]
fn original_guest_player_loop_snapshot() -> Res<()> {
    let (_vm, bridge, coverage) = crate::player_il2cpp::installed::boot()?;
    let g = &bridge.guest;
    let lp = bridge.player_loop.as_ref().expect("PlayerLoop ABI");
    let (get, set) = {
        let mut m = bridge.machine.borrow_mut();
        let c = g.class(&mut m, lp.api, "PlayerLoop")?.unwrap();
        (
            g.method_in_hierarchy(&mut m, c, "GetCurrentPlayerLoopInternal", 0)?
                .unwrap(),
            g.method_in_hierarchy(&mut m, c, "SetPlayerLoopInternal", 1)?
                .unwrap(),
        )
    };
    for sig in [
        "GetCurrentPlayerLoopInternal()",
        "SetPlayerLoopInternal(UnityEngine.LowLevel.PlayerLoopSystemInternal[])",
    ] {
        let name = format!("{}.PlayerLoop::{sig}", lp.api);
        assert!(bridge.has_direct_handler(&name), "{name}");
        assert!(!coverage.unconverted.contains(&name));
    }
    let current = || -> Res<u64> {
        match bridge.invoke_guest_reentrant(get, 0, &[])? {
            Outcome::Returned(a) if a != 0 => Ok(a),
            result => panic!("GetCurrentPlayerLoopInternal {result:?}"),
        }
    };
    let original = current()?;
    let (hold, src, n) = {
        let mut m = bridge.machine.borrow_mut();
        let hold = g.retain(&mut m, original)?;
        let (src, n, stride) = g.array(&mut m, original)?;
        let schedule = lp.read_schedule(&mut m, original)?;
        assert!(schedule.entries.iter().any(|s| s.name == "Update"));
        assert!(schedule.entries.iter().any(|s| s.name == "FixedUpdate"));
        assert_eq!(n as i32, schedule.entries[0].children + 1);
        eprintln!(
            "{} nodes, stride {stride}, condition offset {}",
            n, lp.layout.condition
        );
        m.w64(src + lp.layout.condition, 0x1234)?;
        (hold, src, n)
    };
    assert_eq!(
        bridge.invoke_guest_reentrant(set, 0, &[InvokeArg::Object(original)])?,
        Outcome::Returned(0)
    );
    {
        let mut m = bridge.machine.borrow_mut();
        m.w64(src + lp.layout.condition, 0)?;
        m.w32(src + lp.layout.children, 0)?;
        assert!(
            lp.set(&mut m, original, false).is_err(),
            "invalid replacement"
        );
    }
    let copy = current()?;
    assert_ne!(copy, original);
    {
        let mut m = bridge.machine.borrow_mut();
        let schedule = lp.read_schedule(&mut m, copy)?;
        assert_eq!(schedule.entries[0].condition_fn, 0x1234);
        assert_eq!(schedule.entries[0].children as u64 + 1, n);
        let (ptr, _, _) = g.array(&mut m, copy)?;
        m.w32(ptr + lp.layout.children, 0)?;
    }
    let fresh = current()?;
    assert_ne!(fresh, copy);
    {
        let mut m = bridge.machine.borrow_mut();
        assert_eq!(lp.read_schedule(&mut m, fresh)?.entries.len() as u64, n);
        lp.set(&mut m, 0, false)?;
        g.release(&mut m, hold)?;
    }
    assert!(lp.custom.borrow().is_none());
    Ok(())
}
