// SPDX-License-Identifier: MPL-2.0
//! PC profile setting rules adapted from AAAA1111-Lab/CrySirror e96a9d7f.
//! Only a read-only PC seed goes through this filter. Local banks stay intact.
use super::*;
use crate::adapter::native_system_data::NativeSystemData;

fn base_name(key: &str) -> &str {
    let base = key.split_once('[').map_or(key, |(base, _)| base).trim();
    base.strip_prefix('#').unwrap_or(base)
}

fn config_names(programs: &BTreeMap<String, Arc<Program>>) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for (path, program) in programs {
        let config_file = path.split(['/', '\\']).any(|part| {
            let lower = part.to_ascii_lowercase();
            lower == "config" || lower == "config.s" || lower.starts_with("config_")
        });
        // Label aliases can share a PC. Any ConfigValueInit alias opens the
        // block, and the next distinct label ends it.
        let mut labels = BTreeMap::new();
        if !config_file {
            for (label, &pc) in &program.labels {
                let init = label.to_ascii_lowercase().contains("configvalueinit");
                *labels.entry(pc).or_insert(false) |= init;
            }
            if !labels.values().any(|&v| v) {
                continue;
            }
        }
        let mut in_config = config_file;
        for (pc, ins) in program.code.iter().enumerate() {
            if let Some(&init) = labels.get(&pc) {
                in_config = init;
            }
            if in_config && ins.op == "svar" {
                for arg in ins.args.iter().skip(1) {
                    let name = base_name(arg);
                    if !name.is_empty() {
                        names.insert(name.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    names
}

fn is_protected_progress_svar(bare: &str) -> bool {
    bare == "runcount"
        || bare.contains("clear")
        || bare.contains("open")
        || bare.contains("unlock")
        || bare.starts_with("systemvoiceenable")
}

fn is_generic_setting_svar(bare: &str) -> bool {
    bare.ends_with("volume")
        || bare.contains("volume_")
        || bare.ends_with("_vol")
        || bare.ends_with("mute")
        || bare.contains("mute_")
        || bare.starts_with("autoplay")
        || (bare.starts_with("autosave") && !bare.ends_with("filecount"))
        || bare.starts_with("mousegesture")
        || bare.starts_with("swipeenable")
        || (bare.starts_with("config")
            && (bare.contains("page") || bare.contains("scroll") || bare.contains("select")))
        || matches!(
            bare,
            "skipmode"
                | "keepskip"
                | "keepskipmodevalue"
                | "keepautoplay"
                | "keepautomodevalue"
                | "clickvoicestop"
                | "effectspeed"
                | "syseffectspeed"
                | "readtextcolor"
                | "selectedcolor"
                | "displaylocation"
                | "displaymusic"
                | "cursorautomove"
                | "cursorhidetime"
                | "interfacehide"
                | "interfacedesign"
                | "spacemode"
                | "sceneskipmenu"
                | "sceneskiplogenable"
                | "logjumpenable"
                | "logjumpinterval"
                | "voicescrollindex"
                | "backupconfigscroll"
                | "musicvoiceplayvolumedown"
        )
}

pub(super) fn filter(native: &mut NativeSystemData, programs: &BTreeMap<String, Arc<Program>>) {
    let settings = config_names(programs);
    let keep = |key: &str| {
        // NativeSystemData already normalizes names to ASCII lowercase.
        let name = base_name(key);
        is_protected_progress_svar(name)
            || !(settings.contains(name) || is_generic_setting_svar(name))
    };
    native.values.retain(|name, _| keep(name));
    native.arrays.retain(|name, _| keep(name));
    native.array_types.retain(|name, _| keep(name));
    native.array_shapes.retain(|name, _| keep(name));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_arrays_and_inline_blocks_are_filtered_without_losing_progress() {
        let config = "avg/Config_1/panel.s";
        let start = "startup.s";
        let programs = BTreeMap::from([
            (config.to_owned(), Arc::new(Program::parse_text(config,
                "@@Init\n\t\\svar,int,#Slider[2],#ClearFlag_A,#SystemVoiceEnable[2]\n").unwrap())),
            (start.to_owned(), Arc::new(Program::parse_text(start,
                "@@ConfigValueInit\n@@Alias\n\t\\svar,int,#Setting\n@@Story\n\t\\svar,int,#Scene\n").unwrap())),
        ]);
        let mut data = NativeSystemData {
            values: [
                "#slider[0]",
                "#slider[1]",
                "#setting",
                "#clearflag_a",
                "#systemvoiceenable[0]",
                "#scene",
                "#mastervolume",
                "#autoplayvoicewait",
                "#runcount",
                "#skipmode",
                "#autosavefilecount",
            ]
            .into_iter()
            .map(|k| (k.to_owned(), Value::Int(1)))
            .collect(),
            arrays: BTreeMap::new(),
            array_types: BTreeMap::new(),
            array_shapes: BTreeMap::new(),
            flog: vec![],
            llog: vec![],
        };
        for k in ["#slider", "#systemvoiceenable"] {
            data.arrays.insert(k.into(), 2);
            data.array_types.insert(k.into(), "int".into());
            data.array_shapes.insert(k.into(), vec![2]);
        }
        filter(&mut data, &programs);
        assert_eq!(
            data.values.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "#autosavefilecount",
                "#clearflag_a",
                "#runcount",
                "#scene",
                "#systemvoiceenable[0]"
            ]
        );
        for key in ["#slider", "#systemvoiceenable"] {
            let expected = key != "#slider";
            assert_eq!(data.arrays.contains_key(key), expected);
            assert_eq!(data.array_types.contains_key(key), expected);
            assert_eq!(data.array_shapes.contains_key(key), expected);
        }
    }
}
