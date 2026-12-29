//! Native input-query policy composed from engine-owned modal TextField/UI.
//! Text/IME admission, focus, editing, painting and events belong to shared UI.
use super::*;
mod choice;
mod color;
pub(super) use color::ColorDialog;
mod file;
pub(super) use file::FilePending;
mod font;
mod list;
pub(super) use choice::ChoiceDialog;
use crysirror_core::service::EngineQuery;
pub(super) struct TextDialog {
    root: u32,
    field: u32,
    button: u32,
    cancel: Option<u32>,
    font: Option<font::FontPicker>,
    list: Option<list::ListPicker>,
}
impl QlieVm {
    pub(super) fn dialog_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool> {
        if op == "sl" {
            return self.list_dialog(h, m, a);
        }
        if op == "f" {
            return self.font_dialog(h, m, a);
        }
        if op == "c" {
            return self.color_dialog_method(h, m, a);
        }
        if matches!(op, "o" | "s") {
            return self.file_dialog_method(h, m, op, a);
        }
        if matches!(op, "d1" | "d2" | "d3" | "sd1" | "sd2" | "sd3") {
            return self.choice_dialog_method(h, m, op, a);
        }
        ensure!(op == "t", "unsupported QLIE desktop dialog \\{op}");
        if self.dialog.is_none() {
            ensure!((4..=5).contains(&a.len()), "QLIE text input dialog ABI");
            let root = 0x40000000;
            let field = root + 3;
            let button = root + 4;
            let cancel = (a.len() == 5).then(|| root + 5);
            let width = (self.config.canvas[0] as f32 - 32.).min(640.).max(64.);
            let height = (self.config.canvas[1] as f32 - 32.).min(256.).max(64.);
            let x = (self.config.canvas[0] as f32 - width) / 2.;
            let y = (self.config.canvas[1] as f32 - height) / 2.;
            let ok_x = if cancel.is_some() { width - 296. } else { width - 156. };
            let mut widgets = vec![
                json!({"op":"put","widget":{"id":root,"rect":[x,y,width,height],"kind":"panel","modal":true,"z":i32::MAX,"color":[36,40,48,255],"keyboard_focusable":false}}),
                json!({"op":"put","widget":{"id":root+1,"parent":root,"rect":[20,12,width-40.,32],"kind":"label","text":a[1].text(),"font":"default","text_size":24,"keyboard_focusable":false}}),
                json!({"op":"put","widget":{"id":root+2,"parent":root,"rect":[20,58,width-40.,54],"kind":"label","text":a[2].text(),"font":"default","text_size":22,"keyboard_focusable":false}}),
                json!({"op":"put","widget":{"id":field,"parent":root,"rect":[20,118,width-40.,44],"kind":"text_field","text":a[0].text(),"font":"default","text_size":24,"max_length":4096}}),
                json!({"op":"put","widget":{"id":button,"parent":root,"rect":[ok_x,height-68.,136,44],"kind":"button","text":a[3].text(),"font":"default","text_size":22}}),
            ];
            if let Some(cancel) = cancel {
                widgets.push(json!({"op":"put","widget":{"id":cancel,"parent":root,"rect":[width-156.,height-68.,136,44],"kind":"button","text":a[4].text(),"font":"default","text_size":22}}));
            }
            widgets.push(json!({"op":"focus","id":field}));
            self.submit(h, json!({"ui":widgets}))?;
            self.dialog = Some(TextDialog {
                root,
                field,
                button,
                cancel,
                font: None,
                list: None,
            });
            return Ok(false);
        }
        let d = self.dialog.as_ref().unwrap();
        let events: serde_json::Value = serde_json::from_slice(
            &h.query_engine(self.client, EngineQuery::UiSubtreeEvents(d.root))?,
        )?;
        let mut done = None;
        for event in events.as_array().context("QLIE text input event receipt")? {
            let widget = event["widget"]["id"]
                .as_u64()
                .or_else(|| event["widget"].as_u64());
            if (widget == Some(d.field as u64) && event["kind"] == "submit")
                || (widget == Some(d.button as u64) && event["kind"] == "activate")
            {
                done = Some(true);
                break;
            }
            if (widget == Some(d.field as u64) && event["kind"] == "cancel")
                || (d.cancel.is_some_and(|cancel| widget == Some(cancel as u64))
                    && event["kind"] == "activate")
            {
                done = Some(false);
                break;
            }
        }
        let Some(accepted) = done else {
            return Ok(false);
        };
        let widget: serde_json::Value =
            serde_json::from_slice(&h.query_engine(self.client, EngineQuery::UiWidget(d.field))?)?;
        let value = if accepted {
            widget["text"]
                .as_str()
                .context("QLIE engine text field value")?
                .to_owned()
        } else {
            String::new()
        };
        let root = d.root;
        self.submit(h, json!({"ui":[{"op":"remove","id":root}]}))?;
        self.dialog = None;
        m.result_text(0, value);
        m.result(0, Value::Int(i32::from(accepted)));
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        path::VfsPath,
        service::{FileSystem, HostServices},
        state::Command,
        Error,
    };

    struct Host;
    impl FileSystem for Host {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
            Ok(())
        }
    }
    impl HostServices for Host {
        fn now_ms(&self) -> u64 {
            0
        }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
            Ok(())
        }
        fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> crysirror_core::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn text_input_accepts_a_cancel_button() {
        let program = Arc::new(crate::program::Program::parse("startup.s", b"@@top\n").unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program)]),
            "startup.s",
        )
        .unwrap();
        let config = Config {
            script: "startup.s".into(),
            canvas: [800, 600],
            assets: BTreeMap::new(),
            parameters: Vec::new(),
            executable: None,
            loose_overrides: Vec::new(),
            pc_system_data_path: None,
        };
        let mut vm = QlieVm::new(ClientId(1), config).unwrap();
        let mut host = Host;
        let arguments = [
            Value::Text(String::new()),
            Value::Text(String::new()),
            Value::Text("PIN".into()),
            Value::Text("OK".into()),
            Value::Text("Cancel".into()),
        ];
        assert!(!vm.dialog_method(&mut host, &mut machine, "t", &arguments).unwrap());
        assert!(vm.dialog.as_ref().is_some_and(|d| d.cancel.is_some()));
        vm.dialog = None;
    }

    #[test]
    fn choice_dialog_does_not_focus_buttons() {
        #[derive(Default)]
        struct RecordingHost {
            batches: Vec<serde_json::Value>,
        }
        impl FileSystem for RecordingHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
                Ok(())
            }
        }
        impl HostServices for RecordingHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, data: &[u8]) -> crysirror_core::Result<()> {
                self.batches.push(serde_json::from_slice(data).unwrap());
                Ok(())
            }
        }

        let program = Arc::new(crate::program::Program::parse("startup.s", b"@@top\n").unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program)]),
            "startup.s",
        )
        .unwrap();
        let config = Config {
            script: "startup.s".into(),
            canvas: [800, 600],
            assets: BTreeMap::new(),
            parameters: Vec::new(),
            executable: None,
            loose_overrides: Vec::new(),
            pc_system_data_path: None,
        };
        let mut vm = QlieVm::new(ClientId(1), config).unwrap();
        let mut host = RecordingHost::default();
        let arguments = [
            Value::Text("message".into()),
            Value::Text(String::new()),
            Value::Text("OK".into()),
        ];
        assert!(!vm.dialog_method(&mut host, &mut machine, "d1", &arguments).unwrap());
        assert!(vm.choice.is_some());
        let has_focus = host
            .batches
            .iter()
            .flat_map(|batch| batch["ui"].as_array().into_iter().flatten())
            .any(|command| command["op"] == "focus");
        assert!(!has_focus, "choice dialog must not focus button widgets");
        vm.choice = None;
    }
}
