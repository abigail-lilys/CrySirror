// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
#[ignore = "compile harness/DictionaryFloat.cs with mcs and set DICTIONARY_FLOAT_DLL"]
fn dictionary_rounds_evaluation_stack_f_but_preserves_boxed_identity() -> unity_clr::Result<()> {
    for mut vm in [Runtime::new(), Runtime::with_game_config(Default::default())] {
        let asm = vm.load_file(std::path::PathBuf::from(
            std::env::var_os("DICTIONARY_FLOAT_DLL").expect("dictionary harness"),
        ))?;
        let result = vm.invoke_static(asm, "DictionaryFloat", "Run", &[Value::F32(2.)])?;
        assert_eq!(result, Some(Value::I32(0)));
    }
    Ok(())
}
