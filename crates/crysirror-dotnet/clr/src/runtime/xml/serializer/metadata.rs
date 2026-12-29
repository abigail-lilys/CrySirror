use super::*;
use crate::metadata::{AttributeType, AttributeValue, AttributeValueData, Constant};

const PREFIX: &str = "System.Xml.Serialization.";
#[derive(Clone, Default)]
struct MappingAttribute {
    name: Option<String>, ns: Option<String>, nullable: Option<bool>, order: Option<i32>, form: i32,
}
#[derive(Default)]
struct Attributes {
    root: Option<MappingAttribute>, element: Option<MappingAttribute>, attribute: Option<MappingAttribute>,
    array: Option<MappingAttribute>, item: Option<MappingAttribute>, enumeration: Option<MappingAttribute>,
    type_name: Option<MappingAttribute>, ignore: bool, flags: bool,
}
fn string_argument(value: &AttributeValue) -> Result<Option<String>> {
    if value.ty != AttributeType::String { return Err(malformed("XML attribute requires a string.")); }
    match &value.value {
        AttributeValueData::Scalar(Constant::String(value)) => String::from_utf16(value).map(Some).map_err(|_| malformed("Invalid XML attribute UTF-16.")),
        AttributeValueData::Scalar(Constant::Null) => Ok(None),
        _ => Err(malformed("XML attribute string encoding differs.")),
    }
}
fn bool_argument(value: &AttributeValue) -> Result<bool> {
    match (&value.ty, &value.value) {
        (AttributeType::Boolean, AttributeValueData::Scalar(Constant::Bool(value))) => Ok(*value),
        _ => Err(malformed("XML attribute requires a Boolean.")),
    }
}
fn int_argument(value: &AttributeValue) -> Result<i32> {
    match &value.value {
        AttributeValueData::Scalar(Constant::I4(value)) => Ok(*value),
        _ => Err(malformed("XML attribute requires an Int32.")),
    }
}
fn attributes(vm: &mut Runtime, ty: &TypeHandle, token: u32) -> VmResult<Attributes> {
    let rows: Vec<_> = vm.assembly(ty.assembly)?.custom_attributes_for(token).cloned().collect();
    let mut result = Attributes::default();
    let mut seen = HashSet::default();
    for row in rows {
        work(vm, 1)?;
        let target = vm.resolve_method(ty.assembly, row.constructor, &ty.generic_args, &[])?;
        let CallTarget::External(ctor) = target else { return Err(policy("user-defined DTO attributes").into()); };
        if !ctor.owner.is_builtin() { continue; }
        let name = vm.base_type_name(&ctor.owner)?;
        if name == "System.FlagsAttribute" { result.flags = true; continue; }
        if name == "System.ComponentModel.DefaultValueAttribute" {
            return Err(policy("DefaultValueAttribute").into());
        }
        let Some(kind) = name.strip_prefix(PREFIX) else { continue; };
        if !matches!(kind, "XmlRootAttribute" | "XmlElementAttribute" | "XmlAttributeAttribute" | "XmlArrayAttribute" | "XmlArrayItemAttribute" | "XmlIgnoreAttribute" | "XmlEnumAttribute" | "XmlTypeAttribute") {
            return Err(policy(kind).into());
        }
        if !seen.insert(name.clone()) { return Err(policy("multiple XML mapping attributes of one kind").into()); }
        if ctor.name != ".ctor" || !ctor.signature.has_this || ctor.signature.explicit_this
            || ctor.signature.calling_convention != 0 || ctor.signature.generic_arity != 0
            || ctor.signature.sentinel.is_some() || !ctor.signature.return_type.is_void()
            || !ctor.method_args.is_empty() || !ctor.owner.generic_args.is_empty() {
            return Err(malformed("XML attribute constructor signature differs.").into());
        }
        let shapes = match ctor.signature.params.as_slice() {
            [] => Vec::new(),
            [TypeSig::String] if kind != "XmlIgnoreAttribute" => vec![AttributeType::String],
            _ => return Err(policy("XML attribute Type constructor arguments").into()),
        };
        let decoded = crate::metadata::decode_custom_attribute(&row.value, &shapes, |serialized| {
            let actual = vm.ca_resolve_serialized(ty.assembly, serialized)?;
            let expected = vm.builtin_type("System.Xml.Schema.XmlSchemaForm");
            if actual != expected { return Err(malformed("XML attribute enum identity differs.")); }
            Ok(AttributeType::Enum {name: "System.Xml.Schema.XmlSchemaForm".into(), underlying: Box::new(AttributeType::I4)})
        }).map_err(|e| match e {Error::BadImage(message) => malformed(&message), other => other})?;
        let mut attr = MappingAttribute::default();
        if let Some(value) = decoded.fixed_arguments.first() { attr.name = string_argument(value)?; }
        let mut named = HashSet::default();
        for named_arg in decoded.named_arguments {
            if named_arg.is_field || !named.insert(named_arg.name.clone()) { return Err(malformed("XML named attribute argument differs.").into()); }
            let value = &named_arg.value;
            match named_arg.name.as_str() {
                "ElementName" if matches!(kind, "XmlRootAttribute" | "XmlElementAttribute" | "XmlArrayAttribute" | "XmlArrayItemAttribute") => attr.name = string_argument(value)?,
                "AttributeName" if kind == "XmlAttributeAttribute" => attr.name = string_argument(value)?,
                "Name" if kind == "XmlEnumAttribute" => attr.name = string_argument(value)?,
                "TypeName" if kind == "XmlTypeAttribute" => attr.name = string_argument(value)?,
                "Namespace" if !matches!(kind,"XmlIgnoreAttribute"|"XmlEnumAttribute") => attr.ns = string_argument(value)?,
                "IsNullable" if matches!(kind,"XmlRootAttribute"|"XmlElementAttribute"|"XmlArrayAttribute"|"XmlArrayItemAttribute") => attr.nullable = Some(bool_argument(value)?),
                "Order" if matches!(kind,"XmlElementAttribute"|"XmlArrayAttribute") && value.ty == AttributeType::I4 => {
                    let order = int_argument(value)?;
                    if order < 0 { return Err(managed("System.ArgumentException", "Order must be nonnegative.").into()); }
                    attr.order = Some(order);
                }
                "Form" if matches!(kind,"XmlElementAttribute"|"XmlAttributeAttribute"|"XmlArrayAttribute"|"XmlArrayItemAttribute")
                    && matches!(&value.ty,AttributeType::Enum{name,underlying} if name=="System.Xml.Schema.XmlSchemaForm" && **underlying==AttributeType::I4) => {
                    attr.form = int_argument(value)?;
                    if !(0..=2).contains(&attr.form) { return Err(mapping("Unknown XmlSchemaForm value.").into()); }
                }
                "DataType" if matches!(kind,"XmlRootAttribute"|"XmlElementAttribute"|"XmlAttributeAttribute"|"XmlArrayItemAttribute") => {
                    if string_argument(value)?.is_some_and(|s| !s.is_empty()) { return Err(policy("XML DataType overrides").into()); }
                }
                "NestingLevel" if kind == "XmlArrayItemAttribute" && value.ty == AttributeType::I4 => {
                    if int_argument(value)? != 0 { return Err(policy("nested array item mappings").into()); }
                }
                "AnonymousType" if kind == "XmlTypeAttribute" => { if bool_argument(value)? { return Err(policy("anonymous XML types").into()); } }
                "IncludeInSchema" if kind == "XmlTypeAttribute" => { bool_argument(value)?; }
                "Type" => return Err(policy("XML polymorphic Type mappings").into()),
                _ => return Err(malformed("Unknown XML attribute named member.").into()),
            }
        }
        match kind {
            "XmlRootAttribute" => result.root = Some(attr),
            "XmlElementAttribute" => result.element = Some(attr),
            "XmlAttributeAttribute" => result.attribute = Some(attr),
            "XmlArrayAttribute" => result.array = Some(attr),
            "XmlArrayItemAttribute" => result.item = Some(attr),
            "XmlEnumAttribute" => result.enumeration = Some(attr),
            "XmlTypeAttribute" => result.type_name = Some(attr),
            "XmlIgnoreAttribute" => { if !named.is_empty() { return Err(malformed("XmlIgnore has named arguments.").into()); } result.ignore = true; }
            _ => unreachable!(),
        }
    }
    Ok(result)
}
fn local_name(value: &str) -> String {
    // XmlConvert.EncodeLocalName, including protecting literal _xHHHH_ text.
    let units: Vec<_> = value.encode_utf16().collect();
    let mut out = String::new();
    for (index, &unit) in units.iter().enumerate() {
        let escape_literal = unit == b'_' as u16 && units.get(index+1).is_some_and(|v| *v==b'x' as u16 || *v==b'X' as u16)
            && units.get(index+6)==Some(&(b'_' as u16)) && units.get(index+2..index+6).is_some_and(|v|v.iter().all(|c| char::from_u32(u32::from(*c)).is_some_and(|c|c.is_ascii_hexdigit())));
        let character = char::from_u32(u32::from(unit));
        let valid = character.is_some_and(|c| c != ':' && if index == 0 {parser::name_start(c)} else {parser::name_char(c)});
        if valid && !escape_literal { out.push(character.unwrap()); } else { out.push_str(&format!("_x{unit:04X}_")); }
    }
    out
}
fn mapped_name(attr: Option<&MappingAttribute>, fallback: &str) -> String {
    local_name(attr.and_then(|a|a.name.as_deref()).filter(|n|!n.is_empty()).unwrap_or(fallback))
}
fn mapped_ns(attr: Option<&MappingAttribute>, fallback: &str) -> VmResult<String> {
    if attr.is_some_and(|a| a.form == 2) {
        if attr.and_then(|a|a.ns.as_deref()).is_some_and(|n|!n.is_empty()) { return Err(mapping("Unqualified XML mapping cannot specify a namespace.").into()); }
        return Ok(String::new());
    }
    Ok(attr.and_then(|a|a.ns.clone()).unwrap_or_else(||fallback.into()))
}
fn method(ty: &TypeHandle, token: u32) -> MethodHandle {
    MethodHandle {assembly:ty.assembly,token,type_args:(ty.generic_args.clone()).into(),method_args:(Vec::new()).into()}
}
fn scalar_name(vm: &Runtime, ty: &TypeHandle) -> Result<Option<&'static str>> {
    if !ty.is_builtin() { return Ok(None); }
    Ok(Some(match vm.base_type_name(ty)?.as_str() {
        "System.String"=>"string","System.Boolean"=>"boolean","System.Char"=>"char",
        "System.SByte"=>"byte","System.Byte"=>"unsignedByte","System.Int16"=>"short","System.UInt16"=>"unsignedShort",
        "System.Int32"=>"int","System.UInt32"=>"unsignedInt","System.Int64"=>"long","System.UInt64"=>"unsignedLong",
        "System.Single"=>"float","System.Double"=>"double","System.Decimal"=>"decimal",
        _=>return Ok(None),
    }))
}
fn type_name(vm: &mut Runtime, ty: &TypeHandle) -> VmResult<String> {
    let mut current=ty.clone();let mut arrays=0usize;let mut depth=0usize;
    let mut name=loop {
        work(vm,1)?;depth+=1;
        if depth>MAX_MAPPING_DEPTH{return Err(Error::ResourceLimit("XmlSerializer static mapping depth limit is 23".into()).into());}
        if let Some(name)=scalar_name(vm,&current)?{break name.to_owned();}
        if let Some(inner)=vm.nullable_inner(&current)?{current=inner;continue;}
        if let Some((element,_))=vm.array_types.get(&current).cloned(){
            if vm.is_vector_type(&current)&&element==TypeHandle::builtin(5){break "base64Binary".into();}
            arrays+=1;current=element;continue;
        }
        if current.is_builtin(){return Err(policy(&format!("type {}",vm.type_name(&current)?)).into());}
        let attrs=attributes(vm,&current,current.token)?;
        let name=vm.assembly(current.assembly)?.type_def(current.token)?.name.clone();
        break mapped_name(attrs.type_name.as_ref(),&name);
    };
    for _ in 0..arrays {
        vm.heap.check_string_allocation(name.encode_utf16().count().saturating_add(9))?;
        let mut chars=name.chars();let first=chars.next().map(|c|c.to_uppercase().to_string()).unwrap_or_default();
        name=format!("ArrayOf{first}{}",chars.as_str());
    }
    Ok(name)
}
fn add_node(vm:&mut Runtime,nodes:&mut Vec<Node>,ty:&TypeHandle,ns:&str)->VmResult<usize>{
    let actual_ns=if ty.is_builtin(){ns.to_owned()}else{attributes(vm,ty,ty.token)?.type_name.and_then(|a|a.ns).unwrap_or_else(||ns.into())};
    if let Some(i)=nodes.iter().position(|n|n.ty==*ty&&n.ns==actual_ns){return Ok(i);}
    let name=type_name(vm,ty)?; vm.heap.check_string_allocation(name.encode_utf16().count())?;
    reserve(vm,nodes,1)?; let i=nodes.len();
    nodes.push(Node{ty:ty.clone(),name,ns:actual_ns,kind:Kind::Pending});Ok(i)
}
fn visible(vm:&Runtime,ty:&TypeHandle)->Result<bool>{
    let mut token=ty.token; let assembly=vm.assembly(ty.assembly)?; let mut seen=HashSet::default();
    loop {
        if !seen.insert(token){return Err(Error::TypeLoad("cyclic nested XML DTO type".into()));}
        let def=assembly.type_def(token)?;
        match def.flags&7 {
            1=>return Ok(true),
            2=>{if let Some((_,parent))=assembly.nested_types.iter().find(|(child,_)|*child==token){token=*parent;}else{return Ok(false);}},
            _=>return Ok(false),
        }
    }
}
fn constant_bits(value:&Constant)->Result<u64>{
    Ok(match value{Constant::I1(v)=>*v as u8 as u64,Constant::U1(v)=>*v as u64,Constant::I2(v)=>*v as u16 as u64,Constant::U2(v)=>*v as u64,Constant::I4(v)=>*v as u32 as u64,Constant::U4(v)=>*v as u64,Constant::I8(v)=>*v as u64,Constant::U8(v)=>*v,_=>return Err(malformed("XML enum constant is not integral."))})
}
fn build_kind(vm:&mut Runtime,nodes:&mut Vec<Node>,index:usize)->VmResult<Kind>{
    let ty=nodes[index].ty.clone(); let ns=nodes[index].ns.clone();
    work(vm,1)?;
    if vm.reflection_contains_generic_parameters(&ty)? {return Err(mapping("Type contains unbound generic parameters.").into());}
    if scalar_name(vm,&ty)?.is_some(){return Ok(Kind::Scalar);}
    if let Some(inner)=vm.nullable_inner(&ty)?{return Ok(Kind::Nullable(add_node(vm,nodes,&inner,&ns)?));}
    if let Some((element,_))=vm.array_types.get(&ty).cloned(){
        if !vm.is_vector_type(&ty){return Err(policy("non-vector arrays").into());}
        if element==TypeHandle::builtin(5){return Ok(Kind::Scalar);}
        let child=add_node(vm,nodes,&element,&ns)?;
        return Ok(Kind::Array(Element{name:nodes[child].name.clone(),ns,nullable:!vm.is_value_type(&element)?||vm.nullable_inner(&element)?.is_some(),node:child}));
    }
    if ty.is_builtin(){return Err(policy(&format!("type {}",vm.type_name(&ty)?)).into());}
    if !visible(vm,&ty)?{return Err(mapping("Only public types can be processed.").into());}
    let definition=vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
    let type_attributes=attributes(vm,&ty,ty.token)?;
    if let Some(storage)=vm.enum_storage_type(&ty)?{
        let mut entries=Vec::new();
        for token in definition.fields {
            let field=vm.assembly(ty.assembly)?.field(token)?.clone();
            if field.flags&0x40==0 {continue;}
            let attrs=attributes(vm,&ty,token)?;
            if attrs.ignore{continue;}
            let name=attrs.enumeration.and_then(|a|a.name).unwrap_or(field.name);
            if name.is_empty()||name.chars().any(char::is_whitespace){return Err(policy("empty or whitespace XML enum names").into());}
            let bits=constant_bits(field.constant.as_ref().ok_or_else(||malformed("Enum has no constant."))?)?;
            reserve(vm,&mut entries,1)?;entries.push((name,bits));
        }
        return Ok(Kind::Enumeration{storage,flags:type_attributes.flags,values:entries});
    }
    if !ty.generic_args.is_empty(){return Err(policy("constructed generic DTO types").into());}
    if definition.flags&0xa0!=0||vm.is_value_type(&ty)?{return Err(policy("abstract, interface, or struct DTO types").into());}
    let custom=vm.builtin_type("System.Xml.Serialization.IXmlSerializable");
    if vm.type_assignable(&ty,&custom)?{return Err(policy("IXmlSerializable").into());}
    let enumerable=vm.builtin_type("System.Collections.IEnumerable");
    if vm.type_assignable(&ty,&enumerable)?{return Err(policy("enumerable DTO types").into());}
    let mut constructor=None;let mut private_constructor=false;
    for token in &definition.methods {
        let method=vm.assembly(ty.assembly)?.method(*token)?;
        if method.name==".ctor"&&method.signature.params.is_empty()&&method.signature.has_this {
            if method.flags&7==6 {constructor=Some(self::method(&ty,*token));}else{private_constructor=true;}
        }
    }
    let constructor=match constructor {Some(c)=>c,None if private_constructor=>return Err(policy("non-public parameterless constructors").into()),None=>return Err(mapping("Type has no parameterless constructor.").into())};
    let mut hierarchy=Vec::new();let mut current=ty.clone();let mut seen=HashSet::default();
    loop {
        if current.is_builtin(){
            if vm.base_type_name(&current)?!="System.Object"{return Err(policy("intrinsic DTO base classes").into());}
            break;
        }
        if !seen.insert(current.clone()){return Err(Error::TypeLoad("cyclic XML DTO hierarchy".into()).into());}
        reserve(vm,&mut hierarchy,1)?;hierarchy.push(current.clone());
        let def=vm.assembly(current.assembly)?.type_def(current.token)?.clone();
        let Some(base)=def.extends else{break;};current=vm.resolve_type(current.assembly,base,&current.generic_args,&[])?;
    }
    hierarchy.reverse();let mut members:Vec<Member>=Vec::new();
    let mut conditions=Vec::new();
    for declaring in hierarchy {
        let attrs=attributes(vm,&declaring,declaring.token)?;
        if attrs.type_name.as_ref().and_then(|a|a.ns.as_ref()).is_some_and(|s|s!=&ns){return Err(policy("different XML type namespaces in a DTO inheritance chain").into());}
        let def=vm.assembly(declaring.assembly)?.type_def(declaring.token)?.clone();
        for token in &def.methods {
            let m=vm.assembly(declaring.assembly)?.method(*token)?;
            if m.flags&7==6&&m.flags&0x10==0&&m.name.starts_with("ShouldSerialize")&&m.signature.params.is_empty()&&m.signature.return_type==TypeSig::Bool{
                conditions.push((m.name.trim_start_matches("ShouldSerialize").to_owned(),"ShouldSerialize methods"));
            }
        }
        let mut candidates=Vec::new();
        for token in def.fields {
            let f=vm.assembly(declaring.assembly)?.field(token)?.clone();
            if f.flags&7!=6||f.flags&0x30!=0{continue;}
            let attrs=attributes(vm,&declaring,token)?;
            if f.name.ends_with("Specified")&&f.ty==TypeSig::Bool{conditions.push((f.name.trim_end_matches("Specified").to_owned(),"Specified companion members"));}
            if attrs.ignore{continue;}
            let member_type=vm.resolve_sig(declaring.assembly,&f.ty,&declaring.generic_args,&[])?;
            reserve(vm,&mut candidates,1)?;candidates.push((f.name,member_type,Some(FieldHandle::new(declaring.assembly,token,declaring.clone())),None,None,attrs));
        }
        let properties:Vec<_>=vm.assembly(declaring.assembly)?.properties.iter().filter(|p|p.owner==declaring.token).cloned().collect();
        for p in properties {
            if !p.signature.has_this||!p.signature.params.is_empty(){continue;}
            let attrs=attributes(vm,&declaring,p.token)?;if attrs.ignore{continue;}
            let (Some(getter),Some(setter))=(p.getter,p.setter)else{continue;};
            let get=vm.assembly(declaring.assembly)?.method(getter)?;
            if get.flags&7!=6||get.flags&0x10!=0{continue;}
            let set=vm.assembly(declaring.assembly)?.method(setter)?;
            if set.flags&7!=6{return Err(mapping("Property has no public setter.").into());}
            let member_type=vm.resolve_sig(declaring.assembly,&p.signature.return_type,&declaring.generic_args,&[])?;
            if p.name.ends_with("Specified")&&member_type==TypeHandle::builtin(2){conditions.push((p.name.trim_end_matches("Specified").to_owned(),"Specified companion members"));}
            reserve(vm,&mut candidates,1)?;candidates.push((p.name,member_type,None,Some(method(&declaring,getter)),Some(method(&declaring,setter)),attrs));
        }
        for (name,member_type,field,getter,setter,attrs) in candidates {
            work(vm,1)?;
            let kinds=usize::from(attrs.attribute.is_some())+usize::from(attrs.element.is_some())+usize::from(attrs.array.is_some());
            if kinds>1{return Err(mapping("Conflicting XML member mappings.").into());}
            let array_element=vm.array_types.get(&member_type).cloned().filter(|(e,_)|*e!=TypeHandle::builtin(5));
            if attrs.array.is_some()||attrs.item.is_some(){if array_element.is_none(){return Err(mapping("XML array attributes require an array.").into());}}
            let is_attribute=attrs.attribute.is_some();
            let flat=attrs.element.is_some()&&array_element.is_some();
            let accessor=attrs.attribute.as_ref().or(attrs.element.as_ref()).or(attrs.array.as_ref());
            let member_ns=mapped_ns(accessor,if is_attribute{""}else{&ns})?;
            let node=add_node(vm,nodes,&member_type,&member_ns)?;
            let nullable_value=vm.nullable_inner(&member_type)?.is_some();
            let nullable=accessor.and_then(|a|a.nullable).unwrap_or(nullable_value);
            if nullable_value&&accessor.and_then(|a|a.nullable)==Some(false)||nullable&&!nullable_value&&vm.is_value_type(&member_type)?{
                return Err(mapping("IsNullable conflicts with the member value type.").into());
            }
            if is_attribute&&(array_element.is_some()||nullable_value||(!member_type.is_builtin()&&vm.enum_storage_type(&member_type)?.is_none())){return Err(policy("complex or nullable XML attributes").into());}
            let item=if let Some((element,_))=array_element {
                let item_attr=if flat{attrs.element.as_ref()}else{attrs.item.as_ref()};
                let item_ns=mapped_ns(item_attr,&member_ns)?;
                let child=add_node(vm,nodes,&element,&item_ns)?;
                let item_name=mapped_name(item_attr,if flat{&name}else{&nodes[child].name});
                let item_nullable=item_attr.and_then(|a|a.nullable).unwrap_or(!flat&&!vm.is_value_type(&element)?||vm.nullable_inner(&element)?.is_some());
                Some(Element{name:item_name,ns:item_ns,nullable:item_nullable,node:child})
            }else{None};
            let element=Element{name:mapped_name(accessor,&name),ns:member_ns,nullable,node};
            let member=Member{clr_name:name,ty:member_type,field,getter,setter,element,attribute:is_attribute,flat,item,order:accessor.and_then(|a|a.order)};
            if let Some(old)=members.iter_mut().find(|m|m.clr_name==member.clr_name&&m.ty==member.ty&&m.getter.is_some()&&member.getter.is_some()){
                old.getter=member.getter;old.setter=member.setter;continue;
            }
            if members.iter().any(|m|m.attribute==member.attribute&&m.element.name==member.element.name&&m.element.ns==member.element.ns){
                let inner:Trap=mapping("An XML member name is used more than once.").into();
                let inner=wrap(vm,inner,"There was an error reflecting a member.");
                return Err(wrap(vm,inner,"There was an error reflecting a type."));
            }
            reserve(vm,&mut members,1)?;members.push(member);
        }
    }
    for (member_name,reason) in conditions {
        if members.iter().any(|m|m.clr_name==member_name){return Err(policy(reason).into());}
    }
    let ordered=members.iter().any(|m|!m.attribute&&m.order.is_some());
    if ordered {
        let mut orders=HashSet::default();
        if members.iter().filter(|m|!m.attribute).any(|m|m.order.is_none()||!orders.insert(m.order.unwrap())){
            let inner:Trap=mapping("Order must be specified once for every element member.").into();return Err(wrap(vm,inner,"There was an error reflecting a type."));
        }
        members.sort_by_key(|m|if m.attribute{-1}else{m.order.unwrap()});
    }
    Ok(Kind::Object{constructor,members,ordered})
}
pub(super) fn plan(vm:&mut Runtime,ty:&TypeHandle)->VmResult<Plan>{
    vm.transient_roots.push(Value::Token(RuntimeToken::Type(ty.clone().into())));
    if vm.reflection_contains_generic_parameters(ty)?{return Err(mapping("Type contains unbound generic parameters.").into());}
    let attrs=if ty.is_builtin(){Attributes::default()}else{attributes(vm,ty,ty.token)?};
    let ns=attrs.root.as_ref().and_then(|a|a.ns.clone()).or_else(||attrs.type_name.as_ref().and_then(|a|a.ns.clone())).unwrap_or_default();
    let mut nodes=Vec::new();let root_node=add_node(vm,&mut nodes,ty,&ns)?;
    let root=Element{name:mapped_name(attrs.root.as_ref(),&nodes[root_node].name),ns,nullable:attrs.root.as_ref().and_then(|a|a.nullable).unwrap_or(!vm.is_value_type(ty)?||vm.nullable_inner(ty)?.is_some()),node:root_node};
    let mut index=0;
    while index<nodes.len(){
        let kind=build_kind(vm,&mut nodes,index)?;nodes[index].kind=kind;index+=1;
    }
    // Reject recursive type graphs before any object getters or XML output.
    let children=|index:usize|->Vec<usize>{match &nodes[index].kind{
        Kind::Nullable(inner)=>vec![*inner],Kind::Array(item)=>vec![item.node],
        Kind::Object{members,..}=>members.iter().map(|m|m.element.node).collect(),_=>Vec::new(),
    }};
    let mut colors=vec![0u8;nodes.len()];let mut heights=vec![0usize;nodes.len()];let mut stack=vec![(root_node,false)];
    while let Some((index,exit))=stack.pop(){
        work(vm,1)?;
        if exit{
            heights[index]=1+children(index).iter().map(|&child|heights[child]).max().unwrap_or(0);
            if heights[index]>MAX_MAPPING_DEPTH{return Err(Error::ResourceLimit("XmlSerializer static mapping depth limit is 23".into()).into());}
            colors[index]=2;continue;
        }
        if colors[index]==1{return Err(policy("recursive DTO type graphs").into());}
        if colors[index]==2{continue;}
        colors[index]=1;stack.push((index,true));
        let edges=children(index);
        for edge in edges.into_iter().rev(){stack.push((edge,false));}
    }
    let primitive=matches!(nodes[root.node].kind,Kind::Scalar);
    Ok(Plan{nodes,root,primitive})
}

pub(super) fn read_member(vm:&mut Runtime,receiver:&Value,member:&Member)->VmResult<Value>{
    if let Some(field)=&member.field{return Ok(vm.read_byref(&ManagedByRef::Field{object:receiver.as_object()?,field:field.clone().into()})?);}
    let method=member.getter.as_ref().ok_or_else(||invalid("XML DTO getter"))?;
    let target=vm.virtual_target(CallTarget::Managed(method.clone()),receiver)?;
    vm.invoke_target(target,vec![receiver.clone()])?.ok_or_else(||invalid("XML DTO getter returned void").into())
}
pub(super) fn write_member(vm:&mut Runtime,receiver:&Value,member:&Member,value:Value)->VmResult<()>{
    if let Some(field)=&member.field{return Ok(vm.write_byref(&ManagedByRef::Field{object:receiver.as_object()?,field:field.clone().into()},value)?);}
    let method=member.setter.as_ref().ok_or_else(||invalid("XML DTO setter"))?;
    let target=vm.virtual_target(CallTarget::Managed(method.clone()),receiver)?;
    vm.invoke_target(target,vec![receiver.clone(),value])?;Ok(())
}
