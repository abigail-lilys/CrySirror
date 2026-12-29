// SPDX-License-Identifier: MPL-2.0
//! 6000.5–7 UI Toolkit renderer submission storage. The player retains
//! guest command addresses, not copies of SerializedCommand. This layer
//! implements producer state, not camera execution of the command stream.
use super::{panel_renderer::{CLASS,PANEL},uir};
use crate::native::{Engine,R,Shared,bind::{material,physics::member,props::mono6,register},host,world};
use crysirror_dotnet::clr::{Runtime,Value,metadata::TypeSig};
use std::{collections::BTreeMap,sync::Arc};

const RENDERER:&str="UnityEngine.UIElements.UIRenderer";
const RENDERER_CLASS:i32=1931382933;
const BINDER:&str="UnityEngine.UIElements.UIAnimationBinder";
const BINDER_CLASS:i32=382093023;
const STATE:&str="UnityEngine.UIElements.CommandListState";

// CommandListManager::.ctor creates four reusable safe frames. Linux
// 6000.7 19cdf50 / 19dd830 both tail-call 199bc20. A draw references
// its frame's existing list length before that list grows.
#[derive(Debug,PartialEq)]
struct Draw {
    frame: usize,
    index: usize,
    material: Option<i32>,
    texture_slots: u32,
    force_render_type: u32,
}
#[derive(Debug,PartialEq)]
struct Commands {
    address: isize,
    count: i32,
    state: [isize;4],
}
#[derive(Default)]
struct Lists {
    frames: [Vec<Commands>;4],
    current: Vec<Draw>,
}
#[derive(Default)]
pub(super) struct Submissions {
    lists:BTreeMap<i32,Lists>,
    binders:BTreeMap<i32,i32>,
    membership:u64,
}

// 19710d4..1971301 releases the owned native binder. A standalone
// UIAnimationBinder.Create object does not belong to any panel.
pub(super) fn retire(e:&Engine,vm:&mut Runtime)->R<()> {
    let mut w=e.world()?;
    let mut device=uir(e)?;
    let data=&mut device.submissions;
    if data.membership==w.hierarchy_revision().0{return Ok(())}
    data.lists.retain(|id,_|w.obj(*id).is_ok());
    let mut removed=Vec::new();
    data.binders.retain(|id,b|{
        if w.obj(*b).is_err(){return false}
        if w.obj(*id).is_ok(){return true}
        removed.push(*b);
        false
    });
    drop(device);
    for b in removed{w.forget(vm,b)?;}
    uir(e)?.submissions.membership=w.hierarchy_revision().0;
    Ok(())
}

fn matching(vm:&Runtime,module:usize,owner:&str,name:&str,args:&[TypeSig],ret:&TypeSig)->bool {
    vm.find_method(module,owner,name,args.len())
        .and_then(|m|vm.assembly(module)?.method(m.token))
        .is_ok_and(|m|mono6::matches_call(m,args,ret)) && !vm.has_any_binding(owner,name,args.len(),true)
}

fn create(vm:&mut Runtime,e:&Engine,module:usize)->R<i32>{
    let ty=vm.find_type(module,BINDER)?;
    let o=vm.new_object(&ty)?;
    // UIAnimationBinder::.ctor only calls UnityEngine.Object::.ctor.
    material::new_asset(e,vm,o,BINDER_CLASS,"",Default::default())
}

fn animation(vm:&mut Runtime,e:&Shared,module:usize){
    use TypeSig::I;
    let Ok(panel)=vm.find_type(module,PANEL) else {return};
    if vm.find_type(module,BINDER).is_err(){return}
    if matching(vm,module,BINDER,"Create_Injected",&[],&I){
        register(vm,e,BINDER,"Create_Injected",0,true,Arc::new(move|e,vm,_|{
            let id=create(vm,e,module)?;
            Ok(Some(Value::NativeInt(e.world()?.marshal_handle(vm,id)?)))
        }));
    }
    for (name,allocate) in [("GetAnimationBinder_Injected",false),("GetOrCreateAnimationBinder_Injected",true)]{
        if !matching(vm,module,PANEL,name,&[I],&I){continue}
        let panel=panel.clone();
        register(vm,e,PANEL,name,1,true,Arc::new(move|e,vm,args|{
            let obj=mono6::component_receiver(e,vm,&panel,CLASS,&args[0])?;
            let id=e.world()?.id(&obj)?;
            // 19ce1d0 looks up the live native reference only. 19ce2d0
            // calls 1971d10, replacing it iff null or already destroyed.
            let prev=uir(e)?.submissions.binders.get(&id).copied();
            let live=prev.filter(|b|e.world().is_ok_and(|w|w.obj(*b).is_ok()));
            let binder=match live {
                Some(b)=>b,
                None if allocate=>{
                    let b=create(vm,e,module)?;
                    uir(e)?.submissions.binders.insert(id,b);
                    b
                }
                None=>return Ok(Some(Value::NativeInt(0))),
            };
            Ok(Some(Value::NativeInt(e.world()?.marshal_handle(vm,binder)?)))
        }));
    }
}

pub(super) fn install(vm:&mut Runtime,e:&Shared,module:usize,handles:bool){
    use TypeSig::{I,I4,U4,Void};
    if handles{animation(vm,e,module)}
    let Ok(state)=vm.find_type(module,STATE) else{return};
    for (owner,class) in [(PANEL,CLASS),(RENDERER,RENDERER_CLASS)]{
        let Ok(renderer)=vm.find_type(module,owner) else{continue};
        for (name,params,result) in [
            ("AddDrawCallData_Injected",vec![I,I4,I,U4,U4,I,I4,TypeSig::ByRef(Box::new(TypeSig::ValueType(state.token)))],Void),
            ("ResetDrawCallData_Injected",vec![I,I4],Void),
            ("ResetAllDrawCallData_Injected",vec![I],Void),
            ("GetDrawCallDataCount_Injected",vec![I],I4),
        ] {
            if !matching(vm,module,owner,name,&params,&result){continue}
            let (renderer,state)=(renderer.clone(),state.clone());
            register(vm,e,owner,name,params.len(),true,Arc::new(move|e,vm,a|{
                let obj=mono6::component_receiver(e,vm,&renderer,class,&a[0])?;
                let id=e.world()?.id(&obj)?;
                match name {
                    "GetDrawCallDataCount_Injected"=>{
                        let n=uir(e)?.submissions.lists.get(&id).map_or(0,|l|l.current.len());
                        return Ok(Some(Value::I32(n as i32)))
                    }
                    "ResetAllDrawCallData_Injected"=>{uir(e)?.submissions.lists.remove(&id);}
                    "ResetDrawCallData_Injected"=>{
                        let f=a[1].as_i32()? as usize;
                        if let Some(list)=uir(e)?.submissions.lists.get_mut(&id){
                            // 19cdf80 clears the index even for out-of-range frames.
                            list.current.clear();
                            if let Some(slot)=list.frames.get_mut(f){slot.clear()}
                        }
                    }
                    _=>{
                        let frame=a[1].as_i32()? as usize;
                        if frame>=4 || !mono6::valid_reference(vm,&a[7],Some(&state))? {
                            return Err(host("invalid UI Toolkit draw frame or state"));
                        }
                        let material=match a[2].as_native_int()?{
                            0=>None,
                            p=>{
                                let other=i32::try_from(p).map_err(|_|world::destroyed())?;
                                if e.world()?.obj(other)?.class!=material::CLASS_MATERIAL{return Err(host("invalid UI draw material"))}
                                Some(other)
                            }
                        };
                        let ptr=|field|member(vm,&a[7],field)?.as_native_int();
                        let command=Commands{
                            address:a[5].as_native_int()?,count:a[6].as_i32()?,
                            state:[ptr("vertexDeclPtr")?,ptr("drawRangesPtr")?,ptr("constantPropsPtr")?,ptr("stencilStatePtr")?],
                        };
                        let mut device=uir(e)?;
                        let lists=device.submissions.lists.entry(id).or_default();
                        let slot=&mut lists.frames[frame];
                        if slot.len()>=crate::MAX_OBJECTS || lists.current.len()>=crate::MAX_OBJECTS{return Err(host("UI Toolkit draw list capacity"))}
                        lists.current.push(Draw{frame,index:slot.len(),material,texture_slots:a[3].as_i32()? as u32,force_render_type:a[4].as_i32()? as u32});
                        slot.push(command);
                    }
                }
                Ok(None)
            }));
        }
    }
}
