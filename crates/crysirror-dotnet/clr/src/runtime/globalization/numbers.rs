//! Managed NumberFormatInfo state and shared UTF-16 numeric presentation.
use super::*;
#[cfg(test)]
#[path = "numbers_dev33_tests.rs"]
mod dev33_tests;

pub(super) const NUMBER_INFO: &str = "System.Globalization.NumberFormatInfo";
const CULTURE_NUMBER: u32 = 0xfcbf_a000;
const INVARIANT_NUMBER: u32 = 0xfcbf_a001;
const STRINGS: u32 = 0xfcbf_a100;
const INTEGERS: u32 = 0xfcbf_a200;
const GROUPS: u32 = 0xfcbf_a300;
const DIGITS: u32 = 0xfcbf_a400;
pub(super) const STRING_NAMES: [&str; 14] = ["PositiveSign", "NegativeSign", "NumberDecimalSeparator", "NumberGroupSeparator", "CurrencySymbol", "CurrencyDecimalSeparator", "CurrencyGroupSeparator", "PercentSymbol", "PerMilleSymbol", "PercentDecimalSeparator", "PercentGroupSeparator", "NaNSymbol", "PositiveInfinitySymbol", "NegativeInfinitySymbol"];
const INTEGER_NAMES: [&str; 9] = ["NumberDecimalDigits", "NumberNegativePattern", "CurrencyDecimalDigits", "CurrencyPositivePattern", "CurrencyNegativePattern", "PercentDecimalDigits", "PercentPositivePattern", "PercentNegativePattern", "DigitSubstitution"];
const GROUP_NAMES: [&str; 3] = ["NumberGroupSizes", "CurrencyGroupSizes", "PercentGroupSizes"];
pub(super) const NUMBER_NEGATIVE: [&str; 5] = ["(n)", "-n", "- n", "n-", "n -"];
pub(super) const CURRENCY_POSITIVE: [&str; 4] = ["$n", "n$", "$ n", "n $"];
pub(super) const CURRENCY_NEGATIVE: [&str; 17] = ["($n)", "-$n", "$-n", "$n-", "(n$)", "-n$", "n-$", "n$-", "-n $", "-$ n", "n $-", "$ n-", "$ -n", "n- $", "($ n)", "(n $)", "$- n"];
pub(super) const PERCENT_POSITIVE: [&str; 4] = ["n %", "n%", "%n", "% n"];
pub(super) const PERCENT_NEGATIVE: [&str; 12] = ["-n %", "-n%", "-%n", "%-n", "%n-", "n-%", "n%-", "-% n", "n %-", "% n-", "% -n", "n- %"];

#[derive(Clone, Debug)]
pub(crate) struct NumberFormat {
    pub(super) strings: Vec<Vec<u16>>,
    pub(super) integers: [i32; 9],
    pub(super) groups: [Vec<i32>; 3],
    pub(super) native_digits: Vec<Vec<u16>>,
}

/// A span or a builder's temporary text does not allocate a managed string.
/// Keep its admission separate from the real ToString allocation.
#[derive(Clone, Copy, Debug)]
pub(crate) enum NumberFormatTarget {
    String,
    Span(usize),
    Buffer,
}

enum NumberPart<'a> {
    Ascii(&'a [u8]),
    Text(&'a str),
    Symbol(usize),
    Literal(u8),
}

fn number_size_overflow() -> Error {
    Error::ResourceLimit("numeric formatted output size overflow".into())
}

fn number_output_storage(count: usize) -> Result<Vec<u16>> {
    let bytes = count.checked_mul(std::mem::size_of::<u16>()).ok_or_else(number_size_overflow)?;
    if bytes > isize::MAX as usize { return Err(number_size_overflow()); }
    let mut text = Vec::new();
    text.try_reserve_exact(count)
        .map_err(|_| managed("System.OutOfMemoryException", "numeric formatted output"))?;
    Ok(text)
}

impl NumberFormat {
    pub(crate) fn invariant() -> Self {
        Self { strings: ["+", "-", ".", ",", "¤", ".", ",", "%", "‰", ".", ",", "NaN", "Infinity", "-Infinity"].iter().map(|s| s.encode_utf16().collect()).collect(),
            integers: [2, 1, 2, 0, 0, 2, 0, 0, 1], groups: [vec![3], vec![3], vec![3]],
            native_digits: (b'0'..=b'9').map(|n| vec![n as u16]).collect() }
    }
    pub(crate) fn parse_symbols(&self) -> Vec<String> {
        self.strings.iter().map(|s| String::from_utf16_lossy(s)).collect()
    }
    pub(crate) fn standard_format(&self, format: &str) -> String {
        if format.len() == 1 {
            let slot = match format.as_bytes()[0].to_ascii_uppercase() { b'F' | b'N' => Some(0), b'C' => Some(2), b'P' => Some(5), _ => None };
            if let Some(slot) = slot { return format!("{format}{}", self.integers[slot]); }
        }
        format.to_owned()
    }
    fn visit_grouped(&self, digits: &str, group: usize, separator: usize,
        emit: &mut impl FnMut(NumberPart<'_>) -> Result<()>) -> Result<()> {
        let sizes = &self.groups[group];
        if sizes.is_empty() || sizes[0] == 0 { return emit(NumberPart::Ascii(digits.as_bytes())); }
        let mut cuts = vec![];
        cuts.try_reserve_exact(digits.len())
            .map_err(|_| managed("System.OutOfMemoryException", "numeric group positions"))?;
        let mut end = digits.len();
        let mut at = 0;
        loop {
            let size = sizes[at] as usize;
            if size == 0 || end <= size { break; }
            end -= size; cuts.push(end);
            if at + 1 < sizes.len() { at += 1; }
        }
        cuts.reverse();
        let mut start = 0;
        for end in cuts {
            emit(NumberPart::Ascii(&digits.as_bytes()[start..end]))?;
            emit(NumberPart::Symbol(separator))?;
            start = end;
        }
        emit(NumberPart::Ascii(&digits.as_bytes()[start..]))
    }
    /// The same segment sequence drives length admission and materialization.
    /// No symbol expansion or whole-profile UTF-8 copy happens while counting.
    fn visit_output(&self, invariant: &str, format: &str,
        mut emit: impl FnMut(NumberPart<'_>) -> Result<()>) -> Result<()> {
        match invariant { "NaN" => return emit(NumberPart::Symbol(11)), "Infinity" => return emit(NumberPart::Symbol(12)), "-Infinity" => return emit(NumberPart::Symbol(13)), _ => {} }
        let code = format.as_bytes().first().copied().unwrap_or(b'G').to_ascii_uppercase();
        if matches!(code, b'X' | b'B') { return emit(NumberPart::Ascii(invariant.as_bytes())); }
        let negative = invariant.starts_with('-') || invariant.starts_with('(');
        let mut raw = invariant.trim_start_matches('-').trim_start_matches('(').trim_end_matches(')').to_owned();
        if code == b'C' { raw = raw.trim_start_matches('¤').to_owned(); }
        if code == b'P' { raw = raw.trim_end_matches(" %").to_owned(); }
        raw = raw.replace(',', "");
        let exponent = raw.find(['E', 'e']);
        let (mantissa, exponent) = match exponent { Some(at) => (&raw[..at], &raw[at..]), None => (raw.as_str(), "") };
        let (whole, fraction) = match mantissa.split_once('.') { Some((a,b)) => (a, Some(b)), None => (mantissa, None) };
        let (group, decimal, separator) = match code { b'C' => (1,5,6), b'P' => (2,9,10), _ => (0,2,3) };
        let pattern = match (code,negative) {
            (b'C',false)=>CURRENCY_POSITIVE[self.integers[3] as usize], (b'C',true)=>CURRENCY_NEGATIVE[self.integers[4] as usize],
            (b'P',false)=>PERCENT_POSITIVE[self.integers[6] as usize], (b'P',true)=>PERCENT_NEGATIVE[self.integers[7] as usize],
            (b'N',true)=>NUMBER_NEGATIVE[self.integers[1] as usize], (_,true)=>"-n", _=>"n",
        };
        for token in pattern.bytes() {
            match token {
                b'n' => {
                    if matches!(code,b'N'|b'C'|b'P') { self.visit_grouped(whole,group,separator,&mut emit)?; }
                    else { emit(NumberPart::Ascii(whole.as_bytes()))?; }
                    if let Some(fraction) = fraction {
                        emit(NumberPart::Symbol(decimal))?;
                        emit(NumberPart::Ascii(fraction.as_bytes()))?;
                    }
                    if !exponent.is_empty() {
                        emit(NumberPart::Literal(exponent.as_bytes()[0]))?;
                        let mut rest = &exponent[1..];
                        if rest.starts_with('+') { emit(NumberPart::Symbol(0))?; rest=&rest[1..]; }
                        else if rest.starts_with('-') { emit(NumberPart::Symbol(1))?; rest=&rest[1..]; }
                        emit(NumberPart::Ascii(rest.as_bytes()))?;
                    }
                }
                b'-' => emit(NumberPart::Symbol(1))?,
                b'$' => emit(NumberPart::Symbol(4))?,
                b'%' => emit(NumberPart::Symbol(7))?,
                n => emit(NumberPart::Literal(n))?,
            }
        }
        Ok(())
    }
}

impl Runtime {
    /// Work is charged before fallible staging allocation. Only a real String
    /// result checks managed string/object admission; a short span returns None.
    pub(crate) fn number_format_output(
        &mut self, profile: Option<&NumberFormat>, invariant: &str, format: &str,
        utf8: bool, target: NumberFormatTarget,
        charge: impl FnOnce(&mut Runtime, usize) -> VmResult<()>,
    ) -> VmResult<Option<Vec<u16>>> {
        let mut count = 0usize;
        let mut symbol_lengths = [None; 14];
        let mut measure = |part: NumberPart<'_>| -> Result<()> {
            let size = match part {
                NumberPart::Ascii(bytes) => bytes.len(),
                NumberPart::Text(text) => if utf8 { text.len() } else { text.encode_utf16().count() },
                NumberPart::Literal(_) => 1,
                NumberPart::Symbol(at) => {
                    if let Some(size) = symbol_lengths[at] { size }
                    else {
                        let units = &profile.ok_or_else(|| invalid("numeric symbol profile"))?.strings[at];
                        let size = if utf8 {
                            char::decode_utf16(units.iter().copied()).try_fold(0usize, |size, scalar| {
                                size.checked_add(scalar.unwrap_or(char::REPLACEMENT_CHARACTER).len_utf8())
                                    .ok_or_else(number_size_overflow)
                            })?
                        } else { units.len() };
                        symbol_lengths[at] = Some(size);
                        size
                    }
                }
            };
            count = count.checked_add(size).ok_or_else(number_size_overflow)?;
            Ok(())
        };
        if let Some(profile) = profile { profile.visit_output(invariant, format, &mut measure)?; }
        else { measure(NumberPart::Text(invariant))?; }
        charge(self, count)?;
        if matches!(target, NumberFormatTarget::String) { self.heap.check_string_allocation(count)?; }
        if matches!(target, NumberFormatTarget::Span(capacity) if count > capacity) { return Ok(None); }
        let mut output = number_output_storage(count)?;
        let mut emit = |part: NumberPart<'_>| -> Result<()> {
            match part {
                NumberPart::Ascii(bytes) => output.extend(bytes.iter().copied().map(u16::from)),
                NumberPart::Text(text) if utf8 => output.extend(text.bytes().map(u16::from)),
                NumberPart::Text(text) => output.extend(text.encode_utf16()),
                NumberPart::Literal(byte) => output.push(u16::from(byte)),
                NumberPart::Symbol(at) => {
                    let units = &profile.ok_or_else(|| invalid("numeric symbol profile"))?.strings[at];
                    if utf8 {
                        // Each NFI field has its own UTF-8 replacement boundary.
                        // Adjacent high/low surrogates from two fields never join.
                        let mut buffer = [0; 4];
                        for scalar in char::decode_utf16(units.iter().copied()) {
                            output.extend(scalar.unwrap_or(char::REPLACEMENT_CHARACTER)
                                .encode_utf8(&mut buffer).bytes().map(u16::from));
                        }
                    } else { output.extend_from_slice(units); }
                }
            }
            Ok(())
        };
        if let Some(profile) = profile { profile.visit_output(invariant, format, &mut emit)?; }
        else { emit(NumberPart::Text(invariant))?; }
        debug_assert_eq!(output.len(), count);
        Ok(Some(output))
    }
    fn number_string_array(&mut self, values: &[Vec<u16>]) -> Result<Value> {
        let mark=self.transient_roots.len();
        let result=(||{let mut elements=vec![];for text in values {let value=Value::Object(self.string_utf16(text.clone())?);self.transient_roots.push(value.clone());elements.push(value);}Ok(Value::Object(self.make_array(TypeHandle::builtin(14),elements)?))})();
        self.transient_roots.truncate(mark);result
    }
    fn number_initialize(&mut self, value:&Value, data:&NumberFormat, readonly:bool)->Result<()> {
        let _root=self.heap.root(value.as_object()?)?;
        self.global_put(value,READ_ONLY,Value::I32(i32::from(readonly)))?;
        for (at,text) in data.strings.iter().enumerate(){let text=Value::Object(self.string_utf16(text.clone())?);self.global_put(value,STRINGS+at as u32,text)?;}
        for (at,n) in data.integers.iter().enumerate(){self.global_put(value,INTEGERS+at as u32,Value::I32(*n))?;}
        for (at,group) in data.groups.iter().enumerate(){let group=Value::Object(self.make_array(TypeHandle::builtin(8),group.iter().copied().map(Value::I32).collect())?);self.global_put(value,GROUPS+at as u32,group)?;}
        let digits=self.number_string_array(&data.native_digits)?;self.global_put(value,DIGITS,digits)
    }
    fn number_new(&mut self, name:&str, readonly:bool)->Result<Value>{
        let data=if name.is_empty(){NumberFormat::invariant()}else{icu::numbers::format(name)?};
        let value=self.global_instance(NUMBER_INFO,&[])?;self.number_initialize(&value,&data,readonly)?;Ok(value)
    }
    fn number_invariant(&mut self)->Result<Value>{
        if let Some(value)=self.global_static(INVARIANT_NUMBER){return Ok(value);}
        let value=self.number_new("",true)?;self.global_set_static(NUMBER_INFO,INVARIANT_NUMBER,value.clone());Ok(value)
    }
    pub(super) fn global_culture_number_format(&mut self,culture:&Value)->Result<Value>{
        let cached=self.global_get(culture,CULTURE_NUMBER)?;if !matches!(cached,Value::Null){return Ok(cached);}
        let name=self.global_name(culture)?;let readonly=self.global_flag(culture,READ_ONLY)?;
        let value=if name.is_empty()&&readonly{self.number_invariant()?}else{self.number_new(&name,readonly)?};
        self.global_put(culture,CULTURE_NUMBER,value.clone())?;Ok(value)
    }
    pub(super) fn global_culture_set_number_format(&mut self,culture:&Value,value:Value)->VmResult<()> {
        if matches!(value,Value::Null){return Err(self.completion_parameter_error("System.ArgumentNullException","value"));}
        self.number_writable(culture)?;
        if !self.global_type(&value,NUMBER_INFO)?{return Err(invalid("CultureInfo.NumberFormat value type").into());}
        Ok(self.global_put(culture,CULTURE_NUMBER,value)?)
    }
    fn number_clone(&mut self,value:&Value,readonly:bool)->Result<Value>{
        let ObjectData::Instance{ty,fields}=self.heap.get(value.as_object()?)?else{return Err(invalid("NumberFormatInfo clone"));};
        let mut fields=fields.clone();fields.insert(field(ty,READ_ONLY),Value::I32(i32::from(readonly)));
        let ty=ty.clone();
        Ok(Value::Object(self.heap.allocate(ObjectData::Instance{ty,fields})?))
    }
    pub(super) fn global_clone_culture_number_format(&mut self,original:&Value,new:&Value,readonly:bool)->Result<()> {
        let old=self.global_get(original,CULTURE_NUMBER)?;
        if !matches!(old,Value::Null){let copy=self.number_clone(&old,readonly)?;self.global_put(new,CULTURE_NUMBER,copy)?;}
        Ok(())
    }
    fn number_current(&mut self)->Result<Value>{let culture=self.globalization_get_current_culture(false)?;self.global_culture_number_format(&culture)}
    pub(crate) fn globalization_number_info(&mut self,provider:&Value)->VmResult<Value>{
        let mark=self.transient_roots.len();self.transient_roots.push(provider.clone());
        let result=(||{
            if matches!(provider,Value::Null){return Ok(self.number_current()?);}
            if self.global_type(provider,NUMBER_INFO)?{return Ok(provider.clone());}
            if self.global_type(provider,CULTURE)?{return Ok(self.global_culture_number_format(provider)?);}
            let scope=self.comparer_scope_enter()?;
            let called:VmResult<Value>=(||{let ty=self.builtin_type(NUMBER_INFO);let reflection=Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?);self.transient_roots.push(reflection.clone());
                let interface=self.builtin_type("System.IFormatProvider");let type_type=self.builtin_type("System.Type");
                self.async_interface_call(provider.clone(),interface,"GetFormat",&[type_type],TypeHandle::builtin(28),&[reflection])?.ok_or_else(||invalid("number provider returned void").into())})();
            self.comparer_scope_exit(scope);
            let value=called?;
            self.transient_roots.push(value.clone());
            if self.global_type(&value,NUMBER_INFO)?{Ok(value)}else{Ok(self.number_current()?)}
        })();self.transient_roots.truncate(mark);result
    }
    pub(crate) fn number_format_profile(&mut self,provider:&Value)->VmResult<NumberFormat>{
        let value=self.globalization_number_info(provider)?;
        let strings=(0..14).map(|at|self.string_value(&self.global_get(&value,STRINGS+at)?)).collect::<Result<Vec<_>>>()?;
        let mut integers=[0;9];for(at,n)in integers.iter_mut().enumerate(){*n=self.global_get(&value,INTEGERS+at as u32)?.as_i32()?;}
        let mut groups:[Vec<i32>;3]=[vec![],vec![],vec![]];for(at,g)in groups.iter_mut().enumerate(){*g=self.array_elements(&self.global_get(&value,GROUPS+at as u32)?)?.iter().map(Value::as_i32).collect::<Result<_>>()?;}
        // Numeric formatting deliberately ignores NativeDigits. The setter
        // retains its input array, so callers may later mutate it to nulls.
        let native_digits=Vec::new();
        Ok(NumberFormat{strings,integers,groups,native_digits})
    }
    pub(crate) fn format_float_provider(&mut self,number:f64,single:bool,format:&str,provider:&Value)->VmResult<Vec<u16>>{
        self.format_float_provider_output(number,single,format,provider,false,NumberFormatTarget::Buffer,|_,_|Ok(()))?
            .ok_or_else(||invalid("unbounded numeric output was truncated").into())
    }
    pub(crate) fn format_float_provider_output(&mut self,number:f64,single:bool,format:&str,provider:&Value,utf8:bool,target:NumberFormatTarget,charge:impl FnOnce(&mut Runtime,usize)->VmResult<()>)->VmResult<Option<Vec<u16>>>{
        let profile = self.number_format_profile(provider)?;
        if number.is_finite() && crate::runtime::custom_format::is_custom(format) {
            use crate::runtime::custom_format::{self, Decimal};
            let [point, group, sign, percent] = [2, 3, 1, 7].map(|i| String::from_utf16_lossy(&profile.strings[i]));
            let decimal = Decimal::from_f64(number, if single { 7 } else { 15 });
            let text = custom_format::format(&decimal, format, (&point, &group, &sign, &percent));
            return self.number_format_output(None, &text, format, utf8, target, |vm, count| {
                vm.global_work(count)?;
                charge(vm, count)
            });
        }
        let standard = profile.standard_format(format);
        let invariant=numeric_types::format_float(number,single,&standard)?;
        self.number_format_output(Some(&profile),&invariant,format,utf8,target,|vm,count|{vm.global_work(count)?;charge(vm,count)})
    }
    fn number_writable(&self,value:&Value)->Result<()> {if self.global_flag(value,READ_ONLY)?{Err(managed("System.InvalidOperationException","Instance is read-only."))}else{Ok(())}}
    pub(super) fn global_number_call(&mut self,e:&ExternalMethod,args:&[Value],owner:&str,p:&[&str],r:&str)->VmResult<Option<Value>>{
        if !e.owner.generic_args.is_empty()||!matches!(owner,NUMBER_INFO|"System.ICloneable"|"System.IFormatProvider"){return Err(unsupported(e));}
        if !e.signature.has_this {
            if owner!=NUMBER_INFO{return Err(unsupported(e));}
            return match (e.name.as_str(),p,r){
                ("get_InvariantInfo",[],NUMBER_INFO)=>Ok(Some(self.number_invariant()?)),
                ("get_CurrentInfo",[],NUMBER_INFO)=>Ok(Some(self.number_current()?)),
                ("GetInstance",["System.IFormatProvider"],NUMBER_INFO)=>self.globalization_number_info(&args[0]).map(Some),
                ("ReadOnly",[NUMBER_INFO],NUMBER_INFO)=>{if matches!(args[0],Value::Null){return Err(self.completion_parameter_error("System.ArgumentNullException","nfi"));}if !self.global_type(&args[0],NUMBER_INFO)?{return Err(invalid("ReadOnly requires NumberFormatInfo").into());}Ok(Some(if self.global_flag(&args[0],READ_ONLY)?{args[0].clone()}else{self.number_clone(&args[0],true)?}))},
                _=>Err(unsupported(e)),
            };
        }
        if !self.global_type(&args[0],NUMBER_INFO)?{return Err(unsupported(e));}
        match (e.name.as_str(),p,r){
            (".ctor",[],"System.Void")if owner==NUMBER_INFO=>{self.number_initialize(&args[0],&NumberFormat::invariant(),false)?;return Ok(None);},
            ("get_IsReadOnly",[],"System.Boolean")if owner==NUMBER_INFO=>return Ok(Some(Value::I32(i32::from(self.global_flag(&args[0],READ_ONLY)?)))),
            ("Clone",[],"System.Object")if owner!= "System.IFormatProvider"=>return self.number_clone(&args[0],false).map(Some).map_err(Into::into),
            ("GetFormat",["System.Type"],"System.Object")if owner!="System.ICloneable"=>{let matched=!matches!(args[1],Value::Null)&&self.reflected_type(&args[1])?==self.builtin_type(NUMBER_INFO);return Ok(Some(if matched{args[0].clone()}else{Value::Null}));},
            _=>{},
        }
        if owner!=NUMBER_INFO{return Err(unsupported(e));}
        let(set,name)=if let Some(name)=e.name.strip_prefix("get_"){(false,name)}else if let Some(name)=e.name.strip_prefix("set_"){(true,name)}else{return Err(unsupported(e));};
        if let Some(at)=STRING_NAMES.iter().position(|&n|n==name){
            if !set&&p.is_empty()&&r=="System.String"{return Ok(Some(self.global_get(&args[0],STRINGS+at as u32)?));}
            if set&&p==["System.String"]&&r=="System.Void"{
                if matches!(args[1],Value::Null){return Err(self.completion_parameter_error("System.ArgumentNullException","value"));}
                self.number_writable(&args[0])?;
                if matches!(at,2|5|9)&&self.string_value(&args[1])?.is_empty(){return Err(self.completion_parameter_error("System.ArgumentException","value"));}
                self.global_put(&args[0],STRINGS+at as u32,args[1].clone())?;return Ok(None);
            }
        }
        if let Some(at)=INTEGER_NAMES.iter().position(|&n|n==name){
            let kind=if at==8{"System.Globalization.DigitShapes"}else{"System.Int32"};
            if !set&&p.is_empty()&&r==kind{return Ok(Some(self.global_get(&args[0],INTEGERS+at as u32)?));}
            if set&&p==[kind]&&r=="System.Void"{
                if at==8{self.number_writable(&args[0])?;}
                let n=args[1].as_i32()?;let max=[99,4,99,3,16,99,3,11,2][at];
                if n<0||n>max{return Err(self.completion_parameter_error(if at==8{"System.ArgumentException"}else{"System.ArgumentOutOfRangeException"},"value"));}
                if at!=8{self.number_writable(&args[0])?;}
                self.global_put(&args[0],INTEGERS+at as u32,Value::I32(n))?;return Ok(None);
            }
        }
        if let Some(at)=GROUP_NAMES.iter().position(|&n|n==name){
            if !set&&p.is_empty()&&r=="System.Int32[]"{let values=self.array_elements(&self.global_get(&args[0],GROUPS+at as u32)?)?;return Ok(Some(Value::Object(self.make_array(TypeHandle::builtin(8),values)?)));}
            if set&&p==["System.Int32[]"]&&r=="System.Void"{
                if matches!(args[1],Value::Null){return Err(self.completion_parameter_error("System.ArgumentNullException","value"));}
                self.number_writable(&args[0])?;let values=self.array_elements(&args[1])?;
                for(i,v)in values.iter().enumerate(){let n=v.as_i32()?;if n<0||n>9||n==0&&i+1!=values.len(){return Err(self.completion_parameter_error("System.ArgumentException","value"));}}
                let copy=Value::Object(self.make_array(TypeHandle::builtin(8),values)?);self.global_put(&args[0],GROUPS+at as u32,copy)?;return Ok(None);
            }
        }
        if name=="NativeDigits"{
            if !set&&p.is_empty()&&r=="System.String[]"{let values=self.array_elements(&self.global_get(&args[0],DIGITS)?)?;return Ok(Some(Value::Object(self.make_array(TypeHandle::builtin(14),values)?)));}
            if set&&p==["System.String[]"]&&r=="System.Void"{
                self.number_writable(&args[0])?;
                if matches!(args[1],Value::Null){return Err(self.completion_parameter_error("System.ArgumentNullException","nativeDig"));}
                let values=self.array_elements(&args[1])?;if values.len()!=10{return Err(self.completion_parameter_error("System.ArgumentException","value"));}
                for(i,value)in values.iter().enumerate(){
                    if matches!(value,Value::Null){return Err(self.completion_parameter_error("System.ArgumentNullException","value"));}
                    let text=self.string_value(value)?;let mut chars=char::decode_utf16(text.iter().copied());
                    let ch=chars.next().and_then(std::result::Result::ok);
                    let valid=if let Some(ch)=ch{let n=ch as u32;chars.next().is_none()&&((0xe000..=0xf8ff).contains(&n)||(0xf0000..=0xffffd).contains(&n)||(0x100000..=0x10fffd).contains(&n)||numbers_data::decimal_digit(n)==i as i32)}else{false};
                    if !valid{return Err(self.completion_parameter_error("System.ArgumentException","value"));}
                }
                // CoreCLR retains the setter's array; only the getter clones.
                self.global_put(&args[0],DIGITS,args[1].clone())?;return Ok(None);
            }
        }
        Err(unsupported(e))
    }
}
