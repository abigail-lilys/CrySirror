// SPDX-License-Identifier: MPL-2.0
//! JsonUtility writes directly to IL2CPP objects. In particular a closed
//! List<T> in the player cannot be substituted with an open CLR definition.
use super::*;
use serde_json::Value as Json;

pub(super) const FROM: &str =
    "UnityEngine.JsonUtility::FromJsonInternal(System.String,System.Object,System.Type)";

fn scalar(kind: u32, j: &Json) -> Option<Vec<u8>> {
    let i = || j.as_i64().or_else(|| j.as_u64().map(|v| v as i64));
    Some(match kind {
        2 => vec![u8::from(j.as_bool().or_else(|| i().map(|v| v != 0))?)],
        3 => j.as_str()?.encode_utf16().next()?.to_le_bytes().to_vec(),
        4 | 5 => vec![i()? as u8],
        6 | 7 => (i()? as u16).to_le_bytes().to_vec(),
        8 | 9 => (i()? as u32).to_le_bytes().to_vec(),
        10 | 11 => i()?.to_le_bytes().to_vec(),
        12 => (j.as_f64()? as f32).to_le_bytes().to_vec(),
        13 => j.as_f64()?.to_le_bytes().to_vec(),
        _ => return None,
    })
}

fn eligible(flags: u32, serialize: impl FnOnce() -> Res<bool>) -> Res<bool> {
    // Exclude static, initonly, literal and NotSerialized fields.
    if flags & 0xf0 != 0 {
        return Ok(false);
    }
    if flags & 7 == 6 {
        return Ok(true);
    }
    serialize()
}

struct Reader<'a> {
    bridge: &'a GuestBridge,
    serialize: Option<u64>,
    fields: HashMap<u64, Vec<crysirror_guest_x64::il2cpp::FieldInfo>>,
    roots: Vec<Handle>,
}

impl GuestBridge {
    pub(super) fn read_json(&self) -> Res<Out> {
        let (text, existing, class, serialize) = {
            let mut m = self.machine.borrow_mut();
            let (input, obj, ty) = (m.arg(0)?, m.arg(1)?, m.arg(2)?);
            if input == 0 {
                return Ok(Out::Ret(0));
            }
            let text = self.guest.string(&mut m, input)?;
            let class = if obj != 0 {
                self.guest.class_of(&mut m, obj)?
            } else {
                self.guest
                    .class_from_system_type(&mut m, ty)?
                    .ok_or_else(|| Stop::Error("JsonUtility needs a runtime type".into()))?
            };
            let serialize = self
                .metadata
                .name_to_class
                .get("UnityEngine.SerializeField")
                .copied();
            (text, obj, class, serialize)
        };
        if text.is_empty() {
            return Ok(Out::Ret(0));
        }
        let json = match serde_json::from_str::<Json>(&text) {
            Ok(v) => v,
            Err(e) => {
                let mut m = self.machine.borrow_mut();
                let exc = self.guest.exception_from_name_msg(
                    &mut m,
                    "System",
                    "ArgumentException",
                    &format!("JSON parse error: {e}"),
                )?;
                return self.guest.tail_raise_exception(&mut m, exc);
            }
        };
        let mut reader = Reader {
            bridge: self,
            serialize,
            fields: HashMap::new(),
            roots: Vec::new(),
        };
        let result = reader.record(class, existing, &json, 0);
        let mut m = self.machine.borrow_mut();
        for handle in reader.roots.into_iter().rev() {
            self.guest.release(&mut m, handle)?;
        }
        result.map(Out::Ret)
    }
}

impl Reader<'_> {
    fn keep(&mut self, ptr: u64) -> Res<u64> {
        if ptr == 0 {
            return Err(Stop::Error("JsonUtility: null allocation".into()));
        }
        self.roots.push(
            self.bridge
                .guest
                .retain(&mut self.bridge.machine.borrow_mut(), ptr)?,
        );
        Ok(ptr)
    }

    fn allocate(&mut self, class: u64) -> Res<u64> {
        let bridge = self.bridge;
        let (obj, ctor) = {
            let mut m = bridge.machine.borrow_mut();
            let obj = bridge.guest.new_object(&mut m, class)?;
            let ctor = bridge
                .guest
                .method_in_hierarchy(&mut m, class, ".ctor", 0)?;
            (obj, ctor)
        };
        self.keep(obj)?;
        if let Some(method) = ctor {
            if let Outcome::Threw { class, message } =
                bridge.invoke_guest_reentrant(method, obj, &[])?
            {
                return Err(Stop::Error(format!(
                    "JsonUtility constructor: {class}: {message}"
                )));
            }
        }
        Ok(obj)
    }

    fn record(&mut self, class: u64, existing: u64, json: &Json, depth: u32) -> Res<u64> {
        let obj = if existing != 0 {
            existing
        } else {
            self.allocate(class)?
        };
        self.fields_at(class, obj, obj, 0, json, depth)?;
        Ok(obj)
    }

    fn collect_fields(&mut self, class: u64) -> Res<()> {
        let b = self.bridge;
        if !self.fields.contains_key(&class) {
            let mut m = b.machine.borrow_mut();
            let mut fields = Vec::new();
            let mut current = Some(class);
            for _ in 0..64 {
                let Some(c) = current else { break };
                for f in b.guest.fields(&mut m, c)? {
                    if eligible(f.flags, || {
                        let Some(attr) = self.serialize else {
                            return Ok(false);
                        };
                        let check = Il2Cpp::export_addr(&m, "il2cpp_field_has_attribute")?;
                        Ok(m.call(check, &[f.ptr, attr])? & 0xff != 0)
                    })? {
                        fields.push(f);
                    }
                }
                current = b.guest.class_parent(&mut m, c)?;
            }
            self.fields.insert(class, fields);
        }
        Ok(())
    }

    fn fields_at(
        &mut self,
        class: u64,
        owner: u64,
        base: u64,
        header: u64,
        json: &Json,
        depth: u32,
    ) -> Res<()> {
        if depth > 64 {
            return Err(Stop::Error("JsonUtility nesting exceeds 64".into()));
        }
        let object = json
            .as_object()
            .ok_or_else(|| Stop::Error("JsonUtility expected an object".into()))?;
        self.collect_fields(class)?;
        let updates: Vec<_> = self.fields[&class]
            .iter()
            .filter_map(|field| object.get(&field.name).map(|v| (field.ty, field.offset, v)))
            .collect();
        for (ty, offset, v) in updates {
            let offset = u64::from(offset)
                .checked_sub(header)
                .ok_or_else(|| Stop::Error("invalid inline field offset".into()))?;
            self.write(ty, owner, base + offset, v, depth + 1)?;
        }
        Ok(())
    }

    fn write(&mut self, ty: u64, owner: u64, slot: u64, json: &Json, depth: u32) -> Res<()> {
        if depth > 64 {
            return Err(Stop::Error("JsonUtility nesting exceeds 64".into()));
        }
        let b = self.bridge;
        let g = &b.guest;
        let mut m = b.machine.borrow_mut();
        let kind = g.type_kind(&mut m, ty)? & 0xff;
        if let Some(bytes) = scalar(kind, json) {
            return m.write(slot, &bytes);
        }
        if json.is_null() {
            if matches!(kind, 14 | 18 | 29) {
                return g.set_reference(&mut m, owner, slot, 0);
            }
            return Ok(());
        }
        if kind == 14 {
            let string = json
                .as_str()
                .ok_or_else(|| Stop::Error("JsonUtility expected a string".into()))?;
            let value = g.new_string(&mut m, string)?;
            return g.set_reference(&mut m, owner, slot, value);
        }
        let class = g.class_from_type(&mut m, ty)?;
        if class == 0 {
            return Err(Stop::Error("JsonUtility field has no class".into()));
        }
        if kind == 17 || (kind == 21 && g.class_is_valuetype(&mut m, class)?) {
            if g.class_is_enum(&mut m, class)?
                && let Some(base) = g.class_enum_basetype(&mut m, class)?
            {
                let bytes = scalar(g.type_kind(&mut m, base)? & 0xff, json)
                    .ok_or_else(|| Stop::Error("invalid enum value".into()))?;
                return m.write(slot, &bytes);
            }
            let header = g.object_header_size(&mut m)?;
            drop(m);
            return self.fields_at(class, owner, slot, header, json, depth);
        }
        let ptr = match kind {
            29 => {
                let elem = g.class_element_class(&mut m, class)?;
                drop(m);
                self.sequence(elem, json, depth)?
            }
            21 if g.class_full_name(&mut m, class)? == "System.Collections.Generic.List`1" => {
                let data = g.fields(&mut m, class)?;
                let field = |name: &str| {
                    data.iter()
                        .find(|f| f.name == name && f.flags & 16 == 0)
                        .ok_or_else(|| Stop::Error(format!("guest List<T> missing {name}")))
                };
                let array = field("_items")?;
                let size = field("_size")?;
                let array_class = g.class_from_type(&mut m, array.ty)?;
                let elem = g.class_element_class(&mut m, array_class)?;
                drop(m);
                let list = self.allocate(class)?;
                let values = self.sequence(elem, json, depth)?;
                let mut m = b.machine.borrow_mut();
                let (_, len, _) = g.array(&mut m, values)?;
                g.set_reference(&mut m, list, list + u64::from(array.offset), values)?;
                m.write(list + u64::from(size.offset), &(len as i32).to_le_bytes())?;
                list
            }
            18 | 21 => {
                drop(m);
                self.record(class, 0, json, depth)?
            }
            _ => {
                return Err(Stop::Error(format!(
                    "unsupported JsonUtility field type {kind:#x}"
                )));
            }
        };
        g.set_reference(&mut b.machine.borrow_mut(), owner, slot, ptr)
    }

    fn sequence(&mut self, elem: u64, json: &Json, depth: u32) -> Res<u64> {
        let v = json
            .as_array()
            .ok_or_else(|| Stop::Error("JsonUtility expected an array".into()))?;
        let b = self.bridge;
        let mut m = b.machine.borrow_mut();
        let ty = b.guest.class_type(&mut m, elem)?;
        let array = b.guest.new_array(&mut m, elem, v.len() as u64)?;
        let (data, count, stride) = b.guest.array(&mut m, array)?;
        drop(m);
        self.keep(array)?;
        if count != v.len() as u64 || stride == 0 {
            return Err(Stop::Error("invalid guest JSON array layout".into()));
        }
        for (i, j) in v.iter().enumerate() {
            self.write(ty, array, data + stride * i as u64, j, depth + 1)?;
        }
        Ok(array)
    }
}

#[test]
fn numeric_fields_preserve_width_and_visibility() {
    assert_eq!(scalar(7, &Json::from(65535)), Some(vec![255, 255]));
    assert_eq!(
        scalar(8, &Json::from(-3)),
        Some((-3i32).to_le_bytes().to_vec())
    );
    assert_eq!(scalar(11, &Json::from(u64::MAX)), Some(vec![255; 8]));
    assert_eq!(
        scalar(12, &Json::from(1.25)),
        Some(1.25f32.to_le_bytes().to_vec())
    );
    assert!(eligible(6, || unreachable!()).unwrap());
    assert!(!eligible(1, || Ok(false)).unwrap());
    assert!(eligible(1, || Ok(true)).unwrap());
    for flag in [16, 32, 64, 128] {
        assert!(!eligible(flag | 6, || unreachable!()).unwrap());
    }
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_json_overwrite(&self, class: u64) {
        let obj = {
            let mut m = self.machine.borrow_mut();
            let obj = self.guest.new_object(&mut m, class).unwrap();
            m.w64(obj + 16, u64::from(3f32.to_bits()) << 32).unwrap();
            let text = self
                .guest
                .new_string(&mut m, r#"{"x":2.5,"z":-9.25,"unknown":77}"#)
                .unwrap();
            m.set(10, text);
            m.set(2, obj);
            m.set(8, 0);
            obj
        };
        let Out::Ret(ret) = self.read_json().unwrap() else {
            panic!("unexpected guest handler outcome")
        };
        assert_eq!(ret, obj);
        let mut m = self.machine.borrow_mut();
        for (i, expected) in [2.5f32, 3., -9.25].into_iter().enumerate() {
            assert_eq!(m.r32(obj + 16 + i as u64 * 4).unwrap(), expected.to_bits());
        }
        m.set(10, obj);
        m.set(2, 1);
        drop(m);
        let Out::Ret(result) = self.write_json().unwrap() else {
            panic!("expected JSON string")
        };
        let text = self
            .guest
            .string(&mut self.machine.borrow_mut(), result)
            .unwrap();
        assert!(text.contains('\n'));
        assert_eq!(
            serde_json::from_str::<Json>(&text).unwrap(),
            serde_json::json!({"x":2.5,"y":3.0,"z":-9.25})
        );
    }
}

pub(super) const TO: &str = "UnityEngine.JsonUtility::ToJsonInternal(System.Object,System.Boolean)";

impl GuestBridge {
    pub(super) fn write_json(&self) -> Res<Out> {
        let (obj, pretty, class) = {
            let mut m = self.machine.borrow_mut();
            let obj = m.arg(0)?;
            let pretty = m.arg(1)? & 255 != 0;
            if obj == 0 {
                return self.guest.new_string(&mut m, "").map(Out::Ret);
            }
            (obj, pretty, self.guest.class_of(&mut m, obj)?)
        };
        let mut visitor = Reader {
            bridge: self,
            serialize: self
                .metadata
                .name_to_class
                .get("UnityEngine.SerializeField")
                .copied(),
            fields: HashMap::new(),
            roots: Vec::new(),
        };
        let tree = visitor.object_at(class, obj, 0, 0)?;
        let text = if pretty {
            serde_json::to_string_pretty(&tree)
        } else {
            serde_json::to_string(&tree)
        }
        .map_err(|err| Stop::Error(format!("JsonUtility: {err}")))?;
        self.guest
            .new_string(&mut self.machine.borrow_mut(), &text)
            .map(Out::Ret)
    }
}

impl Reader<'_> {
    fn object_at(&mut self, class: u64, base: u64, header: u64, depth: u32) -> Res<Json> {
        if depth > 64 {
            return Err(Stop::Error(
                "JsonUtility object cycle or excessive nesting".into(),
            ));
        }
        self.collect_fields(class)?;
        let mut map = serde_json::Map::new();
        for i in 0..self.fields[&class].len() {
            let f = &self.fields[&class][i];
            let offset = u64::from(f.offset)
                .checked_sub(header)
                .ok_or_else(|| Stop::Error("invalid inline field".into()))?;
            let ty = f.ty;
            let name = f.name.clone();
            // A nonserialized framework base can be stripped on IL2CPP.
            // Unsupported object and pointer fields are not Unity serializable.
            if let Some(v) = self.value_at(ty, base + offset, depth + 1)? {
                map.insert(name, v);
            }
        }
        Ok(Json::Object(map))
    }

    fn value_at(&mut self, ty: u64, slot: u64, depth: u32) -> Res<Option<Json>> {
        if depth > 64 {
            return Err(Stop::Error("JsonUtility nesting exceeds 64".into()));
        }
        let b = self.bridge;
        let g = &b.guest;
        let mut m = b.machine.borrow_mut();
        let kind = g.type_kind(&mut m, ty)? & 255;
        let bytes = |m: &mut Machine, n: usize| m.read(slot, n);
        Ok(Some(match kind {
            2 => Json::Bool(bytes(&mut m, 1)?[0] != 0),
            3 => Json::String(String::from_utf16_lossy(&[m.r16(slot)?])),
            4 => Json::from(bytes(&mut m, 1)?[0] as i8),
            5 => Json::from(bytes(&mut m, 1)?[0]),
            6 => Json::from(m.r16(slot)? as i16),
            7 => Json::from(m.r16(slot)?),
            8 => Json::from(m.r32(slot)? as i32),
            9 => Json::from(m.r32(slot)?),
            10 => Json::from(m.r64(slot)? as i64),
            11 => Json::from(m.r64(slot)?),
            12 => Json::from(f32::from_bits(m.r32(slot)?)),
            13 => Json::from(f64::from_bits(m.r64(slot)?)),
            14 => {
                let s = m.r64(slot)?;
                Json::String(if s == 0 {
                    String::new()
                } else {
                    g.string(&mut m, s)?
                })
            }
            17 | 18 | 21 | 29 => {
                let class = g.class_from_type(&mut m, ty)?;
                if class == 0 {
                    return Err(Stop::Error("missing JsonUtility field class".into()));
                }
                if kind == 17 || (kind == 21 && g.class_is_valuetype(&mut m, class)?) {
                    if g.class_is_enum(&mut m, class)?
                        && let Some(element) = g.class_enum_basetype(&mut m, class)?
                    {
                        drop(m);
                        return self.value_at(element, slot, depth + 1);
                    }
                    let header = g.object_header_size(&mut m)?;
                    drop(m);
                    self.object_at(class, slot, header, depth)?
                } else {
                    let ptr = m.r64(slot)?;
                    if kind == 29 {
                        let element = g.class_element_class(&mut m, class)?;
                        drop(m);
                        self.items_at(ptr, element, None, depth)?
                    } else if kind == 21 {
                        if g.class_full_name(&mut m, class)? != "System.Collections.Generic.List`1"
                        {
                            return Ok(None);
                        }
                        if ptr == 0 {
                            return Ok(Some(Json::Array(Vec::new())));
                        }
                        let fields = g.fields(&mut m, class)?;
                        let address = |name: &str| {
                            fields
                                .iter()
                                .find(|f| f.name == name && f.flags & 16 == 0)
                                .map(|f| ptr + u64::from(f.offset))
                                .ok_or_else(|| Stop::Error(format!("List<T> lacks {name}")))
                        };
                        let data = m.r64(address("_items")?)?;
                        let n = m.r32(address("_size")?)?;
                        if n == 0 {
                            return Ok(Some(Json::Array(Vec::new())));
                        }
                        let storage = g.class_of(&mut m, data)?;
                        let element = g.class_element_class(&mut m, storage)?;
                        drop(m);
                        self.items_at(data, element, Some(n.into()), depth)?
                    } else if let Some(&object) = b.metadata.name_to_class.get("UnityEngine.Object")
                        && g.class_is_assignable_from(&mut m, object, class)?
                    {
                        let id = if ptr == 0 {
                            0
                        } else {
                            let header = m.r64(ptr + b.cached_ptr)?;
                            if header == 0 { 0 } else { m.r32(header + 8)? as i32 }
                        };
                        serde_json::json!({"instanceID":id})
                    } else if ptr == 0 {
                        Json::Null
                    } else {
                        drop(m);
                        self.object_at(class, ptr, 0, depth)?
                    }
                }
            }
            _ => return Ok(None),
        }))
    }

    fn items_at(&mut self, ptr: u64, element: u64, size: Option<u64>, depth: u32) -> Res<Json> {
        if ptr == 0 && size.unwrap_or_default() == 0 {
            return Ok(Json::Array(Vec::new()));
        }
        let (start, capacity, stride, ty) = {
            let b = self.bridge;
            let mut m = b.machine.borrow_mut();
            let (start, n, stride) = b.guest.array(&mut m, ptr)?;
            (start, n, stride, b.guest.class_type(&mut m, element)?)
        };
        let count = size.unwrap_or(capacity);
        if count > capacity || stride == 0 || count > i32::MAX as u64 {
            return Err(Stop::Error("invalid JsonUtility array bounds".into()));
        }
        let mut items = Vec::new();
        for i in 0..count {
            let value = self
                .value_at(ty, start + stride * i, depth + 1)?
                .ok_or_else(|| Stop::Error("unsupported JsonUtility array element".into()))?;
            items.push(value);
        }
        Ok(Json::Array(items))
    }
}
