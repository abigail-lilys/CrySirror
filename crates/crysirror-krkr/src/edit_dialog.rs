// SPDX-License-Identifier: MPL-2.0
//! WIN32Dialog templates (wtnbgo/win32dialog d2c94f61) over engine-owned modal widgets.
//! The script handles native command IDs and constructs its own result.
mod callbacks;
mod custom;
mod common;
mod strip;
mod panels;
mod messages;
mod lists;
pub(crate) mod modeless;
pub(crate) mod resource;
pub(crate) mod color;
pub(crate) mod sheet;
pub(crate) mod placement;
pub(crate) mod controls;
pub(crate) mod blob;
use crate::natives::{Rt, this_of};
use crysirror_core::{
    service::{EngineQuery, HostServices},
    state::ClientId,
};
use crysirror_scene::ui::{UiEvent, WidgetSpec, WidgetTextAction, WidgetTextActionKind};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use serde_json::json;

struct Control {
    custom: Option<custom::Custom>,
    panel: Option<Box<panels::Panel>>,
    common:common::Common,
    strip:Option<strip::Strip>,
    longs: std::collections::BTreeMap<i64,i64>,
    scroll: controls::Scroll,
    range: controls::ranges::Range,
    id: i64,
    widget: u32,
    rect: [f32; 4],
    field: bool,
    edit: Option<messages::Edit>,
    interactive: bool,
    slider: bool,
    vertical:bool,
    tab:bool,
    draw_type:i64,
    dirty:bool,
    readonly: bool,
    enabled: bool,
    radio: bool,
    group: i32,
    choice: bool,
    list: lists::List,
    items: Vec<String>,
    selected: i64,
    checked: i64,
    serial: u32,
}
pub(crate) struct Prompt {
    updates:controls::Updates,
    message_result:i64,
    parent:Option<ObjectHandle>,
    sheet:Option<sheet::Sheet>,
    rect:[f32;4],
    restore:Option<[f32;4]>,
    root: u32,
    pub owner: ObjectHandle,
    controls: Vec<Control>,
    default: i64,
    phase: Phase,
    closed: Option<i64>,
}
enum Phase {
    Init,
    Waiting,
    Callback,
}

pub(crate) fn store_part(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let part = this_of(rt, this, "dialog template part")?;
    let data = args[0]
        .object_handle()
        .ok_or_else(|| TjsError::runtime("dialog template dictionary required"))?;
    let copy = rt.alloc_dictionary_object();
    for name in [
        "windowClass",
        "id",
        "title",
        "style",
        "x",
        "y",
        "cx",
        "cy",
        "exStyle",
        "pointsize",
        "typeface",
    ] {
        rt.set_object_member(copy, name, rt.object_member(data, name));
    }
    rt.set_object_member(part, "__templatePart", Variant::Object(copy));
    Ok(Variant::Void)
}

pub(crate) fn make_template(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let owner = this_of(rt, this, "WIN32Dialog.makeTemplate")?;
    let parts = args
        .iter()
        .map(|arg| {
            arg.object_handle()
                .map(|h| rt.object_member(h, "__templatePart"))
                .unwrap_or_default()
        })
        .collect();
    let parts = rt.alloc_array_object(parts);
    rt.set_object_member(owner, "__hasDialogTemplate", Variant::Object(parts));
    Ok(Variant::Void)
}

fn item_key(id: i64) -> String {
    format!("__editText{id}")
}

pub(crate) fn set_item_text(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let owner = this_of(rt, this, "WIN32Dialog.setItemText")?;
    let id = args[0].to_integer()?;
    let text = args[1].to_tjs_string()?;
    if let Some(c) = control(rt, owner, id) {
        if let Some(strip)=&mut c.strip{
            strip.reset(&text)?;
            c.dirty=true;
            rt.set_object_member(owner,&item_key(id),Variant::String(text));
            return Ok(Variant::Void);
        }
        if c.custom.is_some() { c.dirty=true; }
        if let Some(edit) = &mut c.edit { edit.reset(&text); }
        let widget = c.widget;
        controls::publish(rt,owner,json!({"op":"set_text","id":widget,"text":text}));
    }
    rt.set_object_member(owner, &item_key(id), Variant::String(text));
    Ok(Variant::Void)
}

fn control(rt: &mut Rt, owner: ObjectHandle, id: i64) -> Option<&mut Control> {
    modeless::find_mut(rt,owner)?
        .controls
        .iter_mut()
        .find(|c| c.id == id)
}
pub(crate) fn item(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
    name: &str,
) -> Result<Variant> {
    let owner = this_of(rt, this, "WIN32Dialog")?;
    let id = args[0].to_integer()?;
    if name == "getItemID" {
        return Ok(Variant::Integer(
            modeless::find(rt,owner)
                .and_then(|p| p.controls.iter().find(|c| i64::from(c.widget) == id))
                .map_or(0, |c| c.id),
        ));
    }
    if name == "setItemInt" {
        return set_item_text(rt, this, args);
    }
    if name == "getItemInt" {
        return Ok(Variant::Integer(
            rt.object_member(owner, &item_key(id)).to_integer()?,
        ));
    }
    let Some(c) = control(rt, owner, id) else {
        return Ok(Variant::Integer(0));
    };
    let widget = c.widget;
    let op = match name {
        "isExistentItem" => return Ok(Variant::Integer(1)),
        "getItem" => return Ok(Variant::Integer(i64::from(widget))),
        "getItemEnabled" => return Ok(Variant::Integer(i64::from(c.enabled))),
        "setItemFocus" if c.enabled && !c.readonly && c.interactive => {
            json!({"op":"focus","id":widget})
        }
        "setItemEnabled" => {
            c.enabled = args[1].is_truthy();
            c.dirty=true;
            json!({"op":"set_enabled","id":widget,"enabled":c.enabled})
        }
        "setItemPos" | "setItemSize" => {
            c.dirty=true;
            let at = if name == "setItemPos" { 0 } else { 2 };
            for j in 0..2 {
                c.rect[at + j] = args[j + 1]
                    .to_integer()?
                    .clamp(if at == 0 { -65535 } else { 1 }, 65535)
                    as f32;
            }
            json!({"op":"set_rect","id":widget,"rect":c.rect})
        }
        _ => {
            if let Some(i) = ["getItemLeft", "getItemTop", "getItemWidth", "getItemHeight"]
                .iter()
                .position(|&key| key == name)
            {
                return Ok(Variant::Integer(c.rect[i].round() as i64));
            }
            return Ok(Variant::Void);
        }
    };
    controls::publish(rt,owner,op);
    Ok(Variant::Void)
}

pub(crate) fn send_item_message(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let owner = this_of(rt, this, "WIN32Dialog.sendItemMessage")?;
    let id = args[0].to_integer()?;
    let msg = args[1].to_integer()?;
    let wp = args
        .get(2)
        .map(Variant::to_integer)
        .transpose()?
        .unwrap_or(0);
    if !matches!(msg,0xc..=0xe|0xf0|0xf1) && control(rt,owner,id).is_some_and(|c|c.custom.is_some()){
        return custom::message(rt,owner,id,msg,wp);
    }
    if msg>=0x400 && control(rt,owner,id).is_some_and(|c|c.panel.is_some()){
        return panels::message(rt,owner,id,msg,wp,args.get(3).unwrap_or(&Variant::Void));
    }
    if msg>=0x400 && control(rt,owner,id).is_some_and(|c|c.strip.is_some()){
        let lp=args.get(3).map(Variant::to_integer).transpose()?.unwrap_or(0);
        return strip::message(rt,owner,id,msg,wp,lp)
    }
    if msg>=0x400 && control(rt,owner,id).is_some_and(|c|!matches!(c.common,common::Common::None)){
        return common::message(rt,owner,id,msg,wp,args.get(3).unwrap_or(&Variant::Void));
    }
    if control(rt,owner,id).is_some_and(|c|c.tab) && matches!(msg,0x1300..=0x13ff|0x2005|0x2006){
        let lp=args.get(3).map(Variant::to_integer).transpose()?.unwrap_or(0);
        return lists::tabs::message(rt,owner,id,msg,wp,lp)
    }
    let Some(c) = control(rt, owner, id) else {
        return Ok(Variant::Integer(0));
    };
    if c.list.tree.is_some() && (0x1100..=0x11ff).contains(&msg) {
        let lp=args.get(3).map(Variant::to_integer).transpose()?.unwrap_or(0);
        return lists::tree::message(rt,owner,id,msg,wp,lp);
    }
    if c.list.view.is_some() && matches!(msg,0x1000..=0x10ff|0x2005|0x2006) {
        let lp=args.get(3).map(Variant::to_integer).transpose()?.unwrap_or(0);
        return lists::view::message(rt,owner,id,msg,wp,lp);
    }
    if matches!(msg,0xe0..=0xeb|0x400..=0x421|0x2001) && (c.slider||c.range.progress) {
        let lp=args.get(3).map(Variant::to_integer).transpose()?.unwrap_or(0);
        return controls::ranges::message(rt,owner,id,msg,wp,lp);
    }
    let widget = c.widget;
    let result = 0;
    let op = match msg {
        0xc..=0xe | 0xb0..=0xd9 | 0x303..=0x304 => {
            return messages::edit(rt,owner,id,msg,wp,args.get(3).unwrap_or(&Variant::Void));
        }
        0xf0 | 0xf2 => return Ok(Variant::Integer(c.checked)),
        0xf1 => {
            c.checked = wp.clamp(0, 2);
            c.dirty=true;
            json!({"op":"set_value","id":widget,"value":if c.checked==0{0}else{1}})
        }
        0x1304 => return Ok(Variant::Integer(c.items.len() as i64)),
        0x140..=0x1b2 if c.choice && !c.tab && c.list.view.is_none() && c.list.tree.is_none() => return lists::message(rt,owner,id,msg,wp,args.get(3)),
        _ => return Ok(Variant::Integer(0)),
    };
    controls::publish(rt,owner,op);
    Ok(Variant::Integer(result))
}

pub(crate) fn get_item_text(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let owner = this_of(rt, this, "WIN32Dialog.getItemText")?;
    Ok(Variant::String(
        rt.object_member(owner, &item_key(args[0].to_integer()?))
            .to_tjs_string()?,
    ))
}

pub(crate) fn close_template(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
) -> Result<Variant> {
    let owner = this_of(rt, this, "WIN32Dialog.close")?;
    if modeless::close(rt,owner){return Ok(Variant::Void);}
    if let Some(p) = rt
        .host_mut()
        .input_prompt
        .as_mut()
        .filter(|p| p.owner == owner)
    {
        p.closed = Some(args[0].to_integer()?);
    }
    Ok(Variant::Void)
}

pub(crate) fn open_template(rt: &mut Rt, owner: ObjectHandle) -> Result<Variant> {
    if !rt.host().can_suspend || rt.host().input_prompt.is_some() {
        return Err(TjsError::runtime("dialog requires a free modal scope"));
    }
    if modeless::find(rt,owner).is_some(){return Err(TjsError::runtime("dialog already open"));}
    build_template(rt,owner,false)?;
    rt.request_suspend();
    Ok(Variant::Void)
}

fn build_template(rt:&mut Rt,owner:ObjectHandle,modeless:bool)->Result<()>{
    let parts = rt
        .object_member(owner, "__hasDialogTemplate")
        .object_handle()
        .and_then(|h| rt.array_elements(h))
        .unwrap_or_default();
    let Some(header) = parts.first().and_then(Variant::object_handle) else {
        return Err(TjsError::runtime("missing dialog header"));
    };
    if parts.len() > 257 {
        return Err(TjsError::runtime("dialog control limit"));
    }
    let mut serial=rt.host().dialog_serial%16383+1;
    while rt.host().modeless_dialogs.values().any(|p|p.root==0x6e00_0000+serial*512) || rt.host().input_prompt.as_ref().is_some_and(|p|p.root==0x6e00_0000+serial*512){
        serial=serial%16383+1;
    }
    let root = 0x6e00_0000 + serial * 512;
    let [cw, ch] = rt.host().canvas.map(|v| v as f32);
    let number = |h, key: &str| {
        rt.object_member(h, key)
            .to_integer()
            .map(|v| v.clamp(-32768, 32767) as f32)
    };
    let units = number(header, "cx")? > 0. && number(header, "cy")? > 0.;
    let [w, h] = if units {
        [number(header, "cx")? * 2., number(header, "cy")? * 2. + 34.]
    } else {
        [640., 204f32.max(40. + parts.len() as f32 * 34.)]
    };
    let scale = (cw / (w + 40.))
        .min(ch / (h + 36.))
        .min((cw / 1280.).clamp(1., 1.5));
    let (x, y) = if units
        && rt.object_member(header, "style").to_integer()? & 0x800 == 0
        && (number(header, "x")? != 0. || number(header, "y")? != 0.)
    {
        (
            (number(header, "x")? * 2. * scale).clamp(0., (cw - w * scale).max(0.)),
            (number(header, "y")? * 2. * scale).clamp(0., (ch - h * scale).max(0.)),
        )
    } else {
        ((cw - w * scale) / 2., (ch - h * scale) / 2.)
    };
    let font = &rt.host().font;
    let size = (18. * scale).round().clamp(8., 32.) as u16;
    let title = rt.object_member(header, "title").to_tjs_string()?;
    let mut ops = vec![
        json!({"op":"put","widget":{"id":root,"rect":[0,0,cw,ch],"color":[0,0,0,115],"modal":true,"z":20000,"keyboard_focusable":false,
        "key_events":[{"buttons":crysirror_core::service::buttons::ESCAPE,"event":"cancel"}]}}),
        json!({"op":"put","widget":{"id":root+1,"parent":root,"rect":[x,y,w*scale,h*scale],"color":[246,247,250,255],"clip_children":true,"keyboard_focusable":false}}),
        json!({"op":"put","widget":{"id":root+2,"parent":root+1,"kind":"panel","rect":[0,0,w*scale,30.*scale],"text":title,"font":font,"text_size":size,
            "text_inset":[6,3],"text_color":[255,255,255,255],"color":[44,53,68,255],"keyboard_focusable":false}}),
    ];
    if modeless {
        ops[0]=json!({"op":"put","widget":{"id":root,"rect":[0,0,cw,ch],"color":[0,0,0,0],"z":19000,"keyboard_focusable":false}});
    }
    let mut controls = Vec::new();
    let mut group = 0;
    let mut focus = None;
    let mut default = 1;
    let mut initial = Vec::new();
    let mut row = 0;
    for (index, part) in parts[1..].iter().enumerate() {
        let c = part
            .object_handle()
            .ok_or_else(|| TjsError::runtime("missing control"))?;
        let id = rt.object_member(c, "id").to_integer()?;
        let class = rt
            .object_member(c, "windowClass")
            .to_tjs_string()?
            .to_ascii_lowercase();
        let mut text = rt.object_member(c, "title").to_tjs_string()?;
        let common=common::Common::new(&class,&mut text);
        let strip=strip::Strip::new(&class,&text)?;
        let class=if class=="comboboxex32"{"combobox".to_string()}else{class};
        let style = rt.object_member(c, "style").to_integer()?;
        if style & 0x20000 != 0 {
            group += 1;
        }
        let button = matches!(class.as_str(), "128" | "button");
        let mut radio = button && matches!(style & 15, 4 | 9);
        let list_view=class=="syslistview32";
        let tree=class=="systreeview32";
        let choice = tree || list_view || matches!(class.as_str(), "131" | "listbox" | "133" | "combobox" | "systabcontrol32");
        let draw_type=match class.as_str(){
            "128"|"button" if style&15==11=>4,
            "130"|"static" if style&31==13=>5,
            "131"|"listbox" if style&0x30!=0=>2,
            "133"|"combobox" if style&0x30!=0=>3,
            "systabcontrol32" if style&0x2000!=0=>101,
            "syslistview32" if style&0x400!=0=>102,
            _=>0
        };
        let combo=matches!(class.as_str(),"133"|"combobox");
        let mut custom=None;
        let kind = match class.as_str() {
            "133" | "combobox" if style&3==2 => "text_field",
            "128" | "button" if style & 15 == 7 => "label",
            "128" | "button" if radio || matches!(style & 15, 2 | 3 | 5 | 6) => "toggle",
            "131" | "listbox" | "systabcontrol32" | "syslistview32" | "systreeview32" => "label",
            "128" | "button" | "133" | "combobox" => "button",
            "129" | "edit" | "richedit" | "richedit20w" | "richedit20a" | "richedit50w" | "richedit50a" => "text_field",
            "130" | "static" | "msctls_progress32" => "label",
            "132" | "scrollbar" | "msctls_trackbar32" | "msctls_updown32" => "slider",
            "sysipaddress32" | "msctls_hotkey32" => "text_field",
            "msctls_statusbar32" | "sysheader32" | "syslink" | "toolbarwindow32" => "label",
            "sysanimate32" | "syspager" | "rebarwindow32" | "tooltips_class32" | "nativefontctl" => "label",
            "sysmonthcal32" | "sysdatetimepick32" => "button",
            _ => {
                let state=custom::Custom::new(&class,style)?;
                let kind=if state.toggle { "toggle" } else { "button" };
                radio=state.radio;
                custom=Some(state);
                kind
            }
        };
        let draw_type=if custom.is_some(){4}else{draw_type};
        if (button || custom.is_some()) && style & 15 == 1 {
            default = id;
        }
        let mut rect = if number(c, "cx")? > 0. && number(c, "cy")? > 0. {
            [
                number(c, "x")? * 2.,
                number(c, "y")? * 2. + 32.,
                number(c, "cx")? * 2.,
                number(c, "cy")? * 2.,
            ]
        } else if button && matches!(id, 1 | 2) {
            [if id == 1 { 508. } else { 384. }, h - 56., 114., 38.]
        } else {
            let y = if parts.len() <= 5
                && kind == "text_field"
                && row <= 1
                && !controls.iter().any(|c: &Control| c.field)
            {
                88.
            } else {
                40. + row as f32 * 34.
            };
            row = if y == 88. { 3 } else { row + 1 };
            [18., y, 604., 32.]
        };
        rect = rect.map(|n| n * scale);
        let drop_height=if combo {
            let height=rect[3];
            rect[3]=height.min(26.*scale);
            (height-rect[3]).max(44.).min((h*scale-rect[1]-rect[3]).max(1.))
        }else{0.};
        let widget = root + 3 + index as u32;
        let enabled = style & 0x08000000 == 0;
        let field = kind == "text_field";
        let readonly = field && style & 0x800 != 0;
        if enabled
            && !readonly
            && kind != "label"
            && (focus.is_none()
                || field
                    && !controls
                        .iter()
                        .any(|c: &Control| c.field && c.enabled && !c.readonly))
        {
            focus = Some(widget);
        }
        let color = if let Variant::Integer(rgb)=rt.object_member(c,"__swatch"){
            let [_,r,g,b]=(rgb as u32).to_be_bytes();[r,g,b,255]
        }else{match kind {
            "text_field" => [255, 255, 255, 255],
            "label" => [246, 247, 250, 255],
            _ => [211, 226, 243, 255],
        }};
        ops.push(json!({"op":"put","widget":{"id":widget,"parent":root+1,"kind":kind,"rect":rect,"clip_children":!combo && (draw_type!=0 || choice || strip.is_some()),
            "font":font,"text":if class=="systabcontrol32"||strip.is_some(){""}else{&text},"text_color":[24,31,41,255],"text_size":size,"text_inset":[6,3],
            "visible":class!="tooltips_class32","enabled":enabled,"keyboard_focusable":kind!="label" && !readonly,"keyboard_activation":matches!(kind,"button"|"toggle"),
            "read_only":readonly,"password":field && style&0x20!=0,"multiline":field && style&4!=0,"max_length":65536,
            "color":color,"slider_axis":if kind=="slider" && style&1!=0 {"vertical"}else{"horizontal"}}}));
        let edit = field.then(||messages::Edit::new(ops.last().unwrap().clone(),&text,style));
        initial.push((id, text));
        controls.push(Control {
            custom,
            panel:panels::Panel::new(&class,style),
            common,strip,
            longs: [(-16,style),(-20,rt.object_member(c,"exStyle").to_integer()?),(-12,id)].into_iter().collect(),
            scroll: controls::Scroll::new(),
            range: controls::ranges::Range::new(&class,style),
            id,
            widget,
            rect,
            field,
            edit,
            interactive: kind != "label",
            slider: kind == "slider",
            vertical:style&1!=0,
            tab:class=="systabcontrol32",
            draw_type,dirty:true,
            readonly,
            enabled,
            radio,
            group,
            choice,
            list:{
                let mut list=lists::List::new(tree||list_view||matches!(class.as_str(),"131"|"listbox"),drop_height);
                if tree {list.tree=Some(Default::default());}
                if list_view {list.view=Some(lists::view::View::new(style));}
                list
            },
            items: vec![],
            selected: -1,
            checked: 0,
            serial: 0,
        });
    }
    for (id, text) in initial {
        rt.set_object_member(owner, &item_key(id), Variant::String(text));
    }
    let host = rt.host_mut();
    host.dialog_serial = serial;
    for op in ops {
        host.ui_op(op);
    }
    if let Some(id) = focus {
        host.ui_op(json!({"op":"focus","id":id}));
    }
    let prompt = Prompt {
        updates:Default::default(),
        message_result:0,
        parent:None,
        sheet:None,
        rect:[x,y,w*scale,h*scale],restore:None,
        root,
        owner,
        controls,
        default,
        phase: Phase::Init,
        closed: None,
    };
    if modeless{host.modeless_dialogs.insert(owner,prompt);}else{host.input_prompt=Some(prompt);}
    Ok(())
}

pub(crate) fn poll(
    rt: &mut Rt,
    host: &mut dyn HostServices,
    client: ClientId,
) -> anyhow::Result<bool> {
    let Some(prompt) = &rt.host().input_prompt else {
        return Ok(true);
    };
    let (root, owner, default) = (prompt.root, prompt.owner, prompt.default);
    match prompt.phase {
        Phase::Init => return dispatch(rt, owner, "onInit", 0x110, 0),
        Phase::Callback if rt.is_suspended() => return Ok(true),
        Phase::Callback => return finish_command(rt),
        Phase::Waiting => {}
    }
    modeless::poll_children(rt,host,client,Some(owner))?;
    let events: Vec<UiEvent> =
        serde_json::from_slice(&host.query_engine(client, EngineQuery::UiSubtreeEvents(root))?)?;
    let sheet=rt.host().input_prompt.as_ref().unwrap().sheet.is_some();
    let button = if std::mem::take(&mut rt.host_mut().user_close_pending)
        || events.iter().any(|e| e.kind == "cancel")
    {
        Some(2)
    } else {
        None
    };
    let command=read_command(rt,host,client,owner,default,&events,button)?;
    if sheet && let Some(event)=events.iter().find(|e|e.kind=="activate"&&(root+300..root+305).contains(&e.widget.id)){
        return sheet::command(rt,(event.widget.id-root-300) as i64)
    }
    let Some(button)=command else{return Ok(false)};
    if sheet && button==2{return sheet::command(rt,4)}
    dispatch(rt, owner, "onCommand", 0x111, button)
}

fn read_command(rt:&mut Rt,host:&mut dyn HostServices,client:ClientId,owner:ObjectHandle,default:i64,events:&[UiEvent],mut button:Option<i64>)->anyhow::Result<Option<i64>>{
    let mut ops = vec![];
    let mut values = vec![];
    let controls = &mut modeless::find_mut(rt,owner).unwrap().controls;
    panels::hover(controls,host,client,&mut ops)?;
    let mut radio = None;
    for c in controls.iter_mut() {
        if let Some(custom)=&mut c.custom {
            let interaction=serde_json::from_slice::<Option<crysirror_scene::ui::WidgetInteraction>>(
                &host.query_engine(client,EngineQuery::UiInteraction(c.widget))?
            )?;
            if let Some(s)=interaction{c.dirty|=custom.observe(s);}
            if !c.enabled { custom.clicks = 0; }
            if button.is_none() && custom.clicks > 0 {
                custom.clicks -= 1;
                if custom.toggle {
                    c.checked=custom.next_check(c.checked);
                    if custom.radio { radio=Some((c.group,c.widget)); }
                    // Keep BST_INDETERMINATE (2) in the script state. The
                    // retained toggle accepts only a normalized value.
                    ops.push(json!({"op":"set_value","id":c.widget,"value":i64::from(c.checked!=0)}));
                }
                button=Some(c.id);
                continue;
            }
        }
        if c.field && !c.readonly && c.enabled {
            let key: Option<WidgetTextAction> = serde_json::from_slice(
                &host.query_engine(client, EngineQuery::UiTextAction(c.widget))?,
            )?;
            if let Some(k) = key.filter(|k| k.serial != c.serial) {
                c.serial = k.serial;
                if k.kind == WidgetTextActionKind::Cancel {
                    button = Some(2);
                }
                if k.kind == WidgetTextActionKind::Submit && button.is_none() {
                    button = Some(default);
                }
            }
        }
        if matches!(c.common, common::Common::Date(_)) {
            if button.is_none() && c.enabled && let Some(label) = common::calendar_input(c, events) {
                ops.push(json!({"op":"set_text","id":c.widget,"text":label}));
                values.push((c.id,label));
                button=Some(c.id);
            }
            continue;
        }
        if c.strip.is_some(){
            if button.is_none()&&c.enabled{button=strip::input(c,events);}
            continue
        }
        if c.tab {
            if button.is_none() && c.enabled && lists::tab_input(c,events){
                values.push((c.id,c.items[c.selected as usize].clone()));
                button=Some((c.id&65535)|(1<<16));
            }
            continue;
        }
        if (c.list.visible || c.list.combo()) && button.is_none() && c.enabled {
            if let Some(code)=lists::toggle(c,events){
                button=Some((c.id&65535)|(code<<16));
                continue
            }
            if lists::input(c,events){
                let text=c.items[c.selected as usize].clone();
                if c.list.combo(){ops.push(json!({"op":"set_text","id":c.widget,"text":text}))}
                values.push((c.id,text));
                button=Some((c.id&65535)|(1<<16));
            }
            continue;
        }
        if button.is_none()
            && c.interactive
            && !c.field
            && let Some(e) = events.iter().find(|e| {
                e.widget.id == c.widget && matches!(e.kind.as_str(), "activate" | "change")
            })
        {
            button = Some(c.id);
            if e.kind == "change" {
                c.checked = if c.slider {
                    c.scroll.change(e.value);
                    (e.value * 100.).round() as i64
                } else {
                    if let Some(custom) = &c.custom {
                        let next=custom.next_check(c.checked);
                        ops.push(json!({"op":"set_value","id":c.widget,"value":i64::from(next!=0)}));
                        next
                    } else { i64::from(c.radio || e.value > 0.5) }
                };
                if c.radio {
                    radio = Some((c.group, c.widget));
                }
            }
            if c.choice && !c.items.is_empty() {
                c.selected = (c.selected + 1) % c.items.len() as i64;
                let text = c.items[c.selected as usize].clone();
                values.push((c.id, text.clone()));
                ops.push(json!({"op":"set_text","id":c.widget,"text":text}));
                button = Some((c.id & 65535) | (1 << 16));
            }
        }
    }
    let navigation = modeless::find(rt,owner).is_some_and(|p|p.sheet.is_some()&&events.iter().any(|e|e.kind=="activate"&&(p.root+300..p.root+305).contains(&e.widget.id)));
    if button.is_none() && !navigation {
        for op in ops { rt.host_mut().ui_op(op); }
        callbacks::paint(rt,owner)?;
        return Ok(None)
    }
    let controls=&mut modeless::find_mut(rt,owner).unwrap().controls;
    for c in controls {
        if let Some((group, id)) = radio
            && c.radio
            && c.group == group
        {
            c.dirty |= c.custom.is_some() && c.checked != i64::from(c.widget == id);
            c.checked = i64::from(c.widget == id);
            ops.push(json!({"op":"set_value","id":c.widget,"value":c.checked}));
        }
        if c.field && !values.iter().any(|(id,_)|*id==c.id) {
            let field: WidgetSpec = serde_json::from_slice(
                &host.query_engine(client, EngineQuery::UiWidget(c.widget))?,
            )?;
            values.push((c.id, field.text));
        }
    }
    for op in ops {
        rt.host_mut().ui_op(op);
    }
    for (id, mut value) in values {
        if let Some(c)=control(rt,owner,id) && let Some(label)=c.common.commit_text(&value) {
            let widget=c.widget;
            value=label;
            controls::publish(rt,owner,json!({"op":"set_text","id":widget,"text":value}));
        }
        let old = rt.object_member(owner,&item_key(id)).to_tjs_string()?;
        if let Some(edit) = control(rt,owner,id).and_then(|c|c.edit.as_mut()) {
            edit.changed(old,&value);
        }
        rt.set_object_member(owner, &item_key(id), Variant::String(value));
    }
    Ok(button)
}

fn dispatch(
    rt: &mut Rt,
    owner: ObjectHandle,
    method: &str,
    message: i64,
    wparam: i64,
) -> anyhow::Result<bool> {
    // A script handler may itself call a suspending native. Keep the original
    // open() stack parked until that handler has finished and chosen a result.
    rt.park_suspended_call()?;
    rt.host_mut().input_prompt.as_mut().unwrap().message_result=0;
    rt.host_mut().input_prompt.as_mut().unwrap().phase = Phase::Callback;
    callbacks::invoke(rt,owner,method,message,wparam)?;
    if rt.is_suspended() {
        return Ok(true);
    }
    finish_command(rt)
}

fn finish_command(rt: &mut Rt) -> anyhow::Result<bool> {
    let prompt = rt.host().input_prompt.as_ref().unwrap();
    if prompt.closed.is_none(){callbacks::paint(rt,prompt.owner)?;}
    let prompt=rt.host().input_prompt.as_ref().unwrap();
    let (root, closed) = (prompt.root, prompt.closed);
    if let Some(result) = closed {
        // Shared UI may have consumed the key-down before VM input routing.
        // A still-held Escape must not also back out of the save/load page.
        rt.host_mut().prompt_release_mask |= crysirror_core::service::buttons::ESCAPE
            | crysirror_core::service::buttons::ENTER
            | crysirror_core::service::buttons::SPACE;
        rt.host_mut().ui_op(json!({"op":"remove","id":root}));
        let owner=rt.host().input_prompt.as_ref().unwrap().owner;
        let cancel=result==-1 && rt.object_member(owner,"__picker").is_truthy();
        modeless::forget_children(rt,owner);
        sheet::cleanup(rt);
        rt.host_mut().input_prompt = None;
        rt.restore_parked_call(if cancel{Variant::Void}else{Variant::Integer(result)})?;
        Ok(true)
    } else {
        rt.host_mut().input_prompt.as_mut().unwrap().phase = Phase::Waiting;
        rt.restore_parked_call(Variant::Void)?;
        sheet::switch(rt)?;
        Ok(false)
    }
}
