// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn single_and_double_static_members_match_coreclr() {
    // Output of FloatScalar.Main on .NET 8.0.5. Each row covers both widths.
    let oracle = [
        ("Classification", 4357283398489974357i64),
        ("Sign", -3399037093779116311i64),
        ("ILogB", -7901550424316529701i64),
        ("BitIncrement", 3765733532509216201i64),
        ("BitDecrement", 3637868210599498577i64),
        ("ScaleB", -4562718412551219951i64),
        ("DegreesToRadians", -7729788534556018569i64),
        ("RadiansToDegrees", 240585719870978731i64),
        ("Abs", -5628380685990007447i64),
        ("Min", -3809780359546277095i64),
        ("Max", -8610619070751121175i64),
        ("MinNumber", -6670713664669616823i64),
        ("MaxNumber", 6975191697835090713i64),
        ("MinMagnitude", -2873726270386393127i64),
        ("MaxMagnitude", 8900070913798546473i64),
        ("MinMagnitudeNumber", -5734659575509732855i64),
        ("MaxMagnitudeNumber", 6039137608675206745i64),
        ("CopySign", -7424753428914616871i64),
        ("Clamp", 5716095956437660097i64),
        ("Ieee754Remainder", 2682790320940183623i64),
        ("Lerp", 7288277957868529925i64),
        ("FusedMultiplyAdd", 8134442122658962347i64),
    ];
    let image = include_bytes!("../../tests/fixtures/FloatScalar.dll.bytes");
    for (policy, mut vm) in [
        ("standalone", Runtime::new()),
        ("embedded", Runtime::with_game_config(Default::default())),
    ] {
        let asm = vm.load_assembly(image).unwrap();
        for (op, (name, expected)) in oracle.iter().enumerate() {
            let value = vm
                .invoke_static(asm, "FloatScalar", "Check", &[Value::I32(op as i32)])
                .unwrap_or_else(|err| panic!("{policy} {name}: {err}"));
            assert_eq!(value, Some(Value::I64(*expected)), "{policy} {name}");
        }
    }
}
