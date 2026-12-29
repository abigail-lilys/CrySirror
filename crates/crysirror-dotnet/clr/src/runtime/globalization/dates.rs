//! Traced DateTimeFormatInfo state and actual IFormatProvider callbacks.
use super::*;
use crate::runtime::time::format::DateFormat;
pub(super) const DATE_INFO: &str = "System.Globalization.DateTimeFormatInfo";
const CULTURE_DATE: u32 = 0xfcbd_a000;
const INVARIANT_DATE: u32 = 0xfcbd_a001;
const F: u32 = 0xfcbd_a100;
const A: u32 = 0xfcbd_a200;
const P: u32 = 0xfcbd_a300;
const FIRST: u32 = 0xfcbd_a400;
const WEEK: u32 = 0xfcbd_a401;
const ABBR_ERA: u32 = 0xfcbd_a402;
const ERA: u32 = 0xfcbd_a403;
const CALENDAR: u32 = 0xfcbd_a404;
const NATIVE_CALENDAR: u32 = 0xfcbd_a405;
const STRINGS: &[&str] =
    &["AMDesignator", "PMDesignator", "DateSeparator", "TimeSeparator",
                "ShortDatePattern", "LongDatePattern", "ShortTimePattern",
                "LongTimePattern", "FullDateTimePattern", "MonthDayPattern",
                "YearMonthPattern"];
const ARRAYS: &[&str] =
    &["DayNames", "AbbreviatedDayNames", "ShortestDayNames", "MonthNames",
                "AbbreviatedMonthNames", "MonthGenitiveNames",
                "AbbreviatedMonthGenitiveNames"];
fn units(s: &str) -> Vec<u16> { s.encode_utf16().collect() }
fn joined(left: &[u16], right: &[u16]) -> Vec<u16> {
    let mut v = left.to_vec();
    v.push(32);
    v.extend_from_slice(right);
    v
}
fn pattern_slot(c: u16) -> Option<(u32, u32)> {
    Some(match c {
            100 => (P, F + 4),
            68 => (P + 1, F + 5),
            116 => (P + 2, F + 6),
            84 => (P + 3, F + 7),
            121 | 89 => (P + 4, F + 10),
            _ => return None,
        })
}

impl Runtime {
    fn date_string_array(&mut self, texts: &[Vec<u16>]) -> Result<Value> {
        let mark = self.transient_roots.len();
        let result =
            (||
                        {
                            let mut values = Vec::new();
                            for text in texts {
                                let value = Value::Object(self.string_utf16(text.clone())?);
                                self.transient_roots.push(value.clone());
                                values.push(value);
                            }
                            Ok(Value::Object(self.make_array(TypeHandle::builtin(14),
                                            values)?))
                        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn date_init(&mut self, receiver: &Value, name: &str, readonly: bool)
        -> Result<()> {
        let data = icu::dates::data(name)?;
        let f = data.format;
        let texts =
            [f.am, f.pm, f.date_separator, f.time_separator,
                    f.short_date.clone(), f.long_date.clone(),
                    f.short_time.clone(), f.long_time.clone(), f.full,
                    f.month_day, f.year_month.clone()];
        for (i, text) in texts.into_iter().enumerate() {
            let value = Value::Object(self.string_utf16(text)?);
            self.global_put(receiver, F + i as u32, value)?;
        }
        for (i, text) in
            [f.days, f.abbreviated_days, data.shortest_days, f.months,
                            f.abbreviated_months, f.genitive_months,
                            f.abbreviated_genitive_months].into_iter().enumerate() {
            let value = self.date_string_array(&text)?;
            self.global_put(receiver, A + i as u32, value)?;
        }
        for (i, text) in data.patterns.into_iter().enumerate() {
            let value = self.date_string_array(&text)?;
            self.global_put(receiver, P + i as u32, value)?;
        }
        for (token, text) in
            [(ERA, f.era), (ABBR_ERA, data.abbreviated_era),
                    (NAME, units(name))] {
            let value = Value::Object(self.string_utf16(text)?);
            self.global_put(receiver, token, value)?;
        }
        let native =
            match data.native_calendar {
                Some(text) => Value::Object(self.string_utf16(text)?),
                None => Value::Null,
            };
        self.global_put(receiver, NATIVE_CALENDAR, native)?;
        self.global_put(receiver, FIRST, Value::I32(data.first_day))?;
        self.global_put(receiver, WEEK, Value::I32(data.week_rule))?;
        self.global_put(receiver, READ_ONLY,
                Value::I32(i32::from(readonly)))?;
        Ok(())
    }
    fn date_new(&mut self, name: &str, readonly: bool) -> Result<Value> {
        let value = self.global_instance(DATE_INFO, &[])?;
        let _root = self.heap.root(value.as_object()?)?;
        self.date_init(&value, name, readonly)?;
        Ok(value)
    }
    fn date_invariant(&mut self) -> Result<Value> {
        if let Some(value) = self.global_static(INVARIANT_DATE) {
            return Ok(value);
        }
        let value = self.date_new("", true)?;
        self.global_set_static(DATE_INFO, INVARIANT_DATE, value.clone());
        Ok(value)
    }
    pub(crate) fn global_culture_date_format(&mut self, culture: &Value)
        -> Result<Value> {
        let value = self.global_get(culture, CULTURE_DATE)?;
        if !matches!(value,Value::Null) { return Ok(value); }
        let name = self.global_name(culture)?;
        let readonly = self.global_flag(culture, READ_ONLY)?;
        let value =
            if name.is_empty() && readonly {
                self.date_invariant()?
            } else { self.date_new(&name, readonly)? };
        self.global_put(culture, CULTURE_DATE, value.clone())?;
        Ok(value)
    }
    pub(crate) fn global_culture_set_date_format(&mut self, culture: &Value,
        value: Value) -> VmResult<()> {
        if matches!(value,Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException",
                        "value"));
        }
        if self.global_flag(culture, READ_ONLY)? {
            return Err(managed("System.InvalidOperationException",
                            "Instance is read-only.").into());
        }
        if !self.global_type(&value, DATE_INFO)? {
            return Err(invalid("CultureInfo.DateTimeFormat requires DateTimeFormatInfo").into());
        }
        Ok(self.global_put(culture, CULTURE_DATE, value)?)
    }
    pub(crate) fn global_clone_date_format(&mut self, value: &Value,
        readonly: bool) -> VmResult<Value> {
        let ObjectData::Instance { ty, fields } =
            self.heap.get(value.as_object()?)? else {
                return Err(invalid("DateTimeFormatInfo clone storage").into());
            };
        let mut fields = fields.clone();
        fields.insert(field(ty, READ_ONLY), Value::I32(i32::from(readonly)));
        let ty = ty.clone();
        let result =
            Value::Object(self.heap.allocate(ObjectData::Instance {
                            ty,
                            fields,
                        })?);
        let _root = self.heap.root(result.as_object()?)?;
        let calendar = self.date_calendar(value)?;
        let cloned =
            if readonly {
                if self.global_flag(&calendar, READ_ONLY)? {
                    calendar
                } else { self.gregorian_calendar_clone(&calendar, true)? }
            } else {
                let cloned = self.calendar_clone_virtual(&calendar)?;
                if !matches!(cloned,Value::Null) {
                    let actual = self.value_type(&cloned)?;
                    let expected =
                        self.builtin_type("System.Globalization.Calendar");
                    if !self.type_assignable(&actual, &expected)? {
                        return Err(managed("System.InvalidCastException",
                                        "Calendar.Clone returned a non-calendar object").into());
                    }
                }
                cloned
            };
        self.global_put(&result, CALENDAR, cloned)?;
        Ok(result)
    }
    pub(crate) fn global_clone_culture_date_format(&mut self,
        original: &Value, new: &Value, readonly: bool) -> VmResult<()> {
        let old = self.global_get(original, CULTURE_DATE)?;
        if !matches!(old,Value::Null) {
            let value =
                if readonly && self.global_flag(&old, READ_ONLY)? {
                    old
                } else { self.global_clone_date_format(&old, readonly)? };
            self.global_put(new, CULTURE_DATE, value)?;
        }
        Ok(())
    }
    fn date_calendar(&mut self, value: &Value) -> Result<Value> {
        let ObjectData::Instance { ty, fields } =
            self.heap.get(value.as_object()?)? else {
                return Err(invalid("DateTimeFormatInfo calendar receiver"));
            };
        if let Some(calendar) = fields.get(&field(ty, CALENDAR)) {
            return Ok(calendar.clone());
        }
        let calendar =
            self.global_instance("System.Globalization.GregorianCalendar",
                    &[(READ_ONLY,
                                    Value::I32(i32::from(self.global_flag(value,
                                                    READ_ONLY)?)))])?;
        self.global_put(value, CALENDAR, calendar.clone())?;
        Ok(calendar)
    }
    fn date_current(&mut self) -> Result<Value> {
        let culture = self.globalization_get_current_culture(false)?;
        self.global_culture_date_format(&culture)
    }
    pub(crate) fn globalization_date_info(&mut self, provider: &Value)
        -> VmResult<Value> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(provider.clone());
        let result =
            (||
                        {
                            if matches!(provider,Value::Null) {
                                return Ok(self.date_current()?);
                            }
                            if self.global_type(provider, DATE_INFO)? {
                                return Ok(provider.clone());
                            }
                            if self.global_type(provider, CULTURE)? {
                                return Ok(self.global_culture_date_format(provider)?);
                            }
                            // NumberFormatInfo is sealed and its intrinsic
                            // GetFormat(DateTimeFormatInfo) returns null. Use
                            // the same current-date fallback without forging
                            // a generic signature for that non-generic method.
                            if self.global_type(provider, NUMBER_INFO)? {
                                return Ok(self.date_current()?);
                            }
                            let scope = self.comparer_scope_enter()?;
                            let called: VmResult<Value> =
                                (||
                                            {
                                                let ty = self.builtin_type(DATE_INFO);
                                                let reflection =
                                                    Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?);
                                                self.transient_roots.push(reflection.clone());
                                                let interface = self.builtin_type("System.IFormatProvider");
                                                let type_type = self.builtin_type("System.Type");
                                                self.async_interface_call(provider.clone(), interface,
                                                            "GetFormat", &[type_type], TypeHandle::builtin(28),
                                                            &[reflection])?.ok_or_else(||
                                                        invalid("date provider returned void").into())
                                            })();
                            self.comparer_scope_exit(scope);
                            let value = called?;
                            self.transient_roots.push(value.clone());
                            if self.global_type(&value, DATE_INFO)? {
                                Ok(value)
                            } else { Ok(self.date_current()?) }
                        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn date_property_units(&self, value: &Value, token: u32)
        -> Result<Vec<u16>> {
        let text = self.global_get(value, token)?;
        if token == F + 8 && matches!(text,Value::Null) {
            return Ok(joined(&self.date_property_units(value, F + 5)?,
                        &self.date_property_units(value, F + 7)?));
        }
        self.string_value(&text)
    }
    fn date_array_units(&self, value: &Value, token: u32)
        -> Result<Vec<Vec<u16>>> {
        self.array_elements(&self.global_get(value,
                                        token)?)?.iter().map(|v|
                    if matches!(v,Value::Null) {
                        Ok(vec![])
                    } else { self.string_value(v) }).collect()
    }
    pub(crate) fn globalization_date_format(&mut self, provider: &Value)
        -> VmResult<DateFormat> {
        let value = self.globalization_date_info(provider)?;
        self.globalization_date_format_value(&value).map_err(Into::into)
    }
    /// TimeSpan uses the DateTimeFormatInfo's original locale, independently of
    /// its mutable TimeSeparator and of CultureInfo.NumberFormat overrides.
    /// Resolve the managed provider exactly once, retaining callback exceptions.
    pub(crate) fn globalization_timespan_decimal(&mut self, provider: &Value)
        -> VmResult<Vec<u16>> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(provider.clone());
        let result = (|| {
            // Reading a TimeSpan separator does not require constructing the
            // culture's calendar or implementing its date arithmetic. Honor an
            // existing/assigned DateTimeFormatInfo before using the culture's
            // original locale, including cultures with a non-Gregorian default.
            let value = if matches!(provider,Value::Null) || self.global_type(provider, NUMBER_INFO)? {
                self.globalization_get_current_culture(false)?
            } else if self.global_type(provider, DATE_INFO)? || self.global_type(provider, CULTURE)? {
                provider.clone()
            } else {
                let scope = self.comparer_scope_enter()?;
                let called: VmResult<Value> = (|| {
                    let ty = self.builtin_type(DATE_INFO);
                    let reflection = Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?);
                    self.transient_roots.push(reflection.clone());
                    let interface = self.builtin_type("System.IFormatProvider");
                    let type_type = self.builtin_type("System.Type");
                    self.async_interface_call(provider.clone(), interface,
                        "GetFormat", &[type_type], TypeHandle::builtin(28), &[reflection])?
                        .ok_or_else(|| invalid("date provider returned void").into())
                })();
                self.comparer_scope_exit(scope);
                let supplied = called?;
                self.transient_roots.push(supplied.clone());
                if self.global_type(&supplied, DATE_INFO)? { supplied }
                else { self.globalization_get_current_culture(false)? }
            };
            self.transient_roots.push(value.clone());
            let info = if self.global_type(&value, CULTURE)? {
                let date = self.global_get(&value, CULTURE_DATE)?;
                if matches!(date,Value::Null) { value } else { date }
            } else { value };
            let name = self.globalization_culture_name(&info)?;
            if name.is_empty() { Ok(vec![46]) }
            else { Ok(icu::numbers::format(&name)?.strings[2].clone()) }
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn globalization_date_format_value(&mut self, value: &Value)
        -> Result<DateFormat> {
        let _owner_root = self.heap.root(value.as_object()?)?;
        // Builtin calendars also carry mutable state (notably
        // TwoDigitYearMax); retaining the actual object avoids silently
        // replacing that state with an invariant Gregorian default.
        let calendar = Some(self.date_calendar(value)?);
        Ok(DateFormat {
                calendar,
                owner: Some(value.clone()),
                am: self.date_property_units(value, F)?,
                pm: self.date_property_units(value, F + 1)?,
                date_separator: self.date_property_units(value, F + 2)?,
                time_separator: self.date_property_units(value, F + 3)?,
                short_date: self.date_property_units(value, F + 4)?,
                long_date: self.date_property_units(value, F + 5)?,
                short_time: self.date_property_units(value, F + 6)?,
                long_time: self.date_property_units(value, F + 7)?,
                full: self.date_property_units(value, F + 8)?,
                month_day: self.date_property_units(value, F + 9)?,
                year_month: self.date_property_units(value, F + 10)?,
                days: self.date_array_units(value, A)?,
                abbreviated_days: self.date_array_units(value, A + 1)?,
                months: self.date_array_units(value, A + 3)?,
                abbreviated_months: self.date_array_units(value, A + 4)?,
                genitive_months: self.date_array_units(value, A + 5)?,
                abbreviated_genitive_months: self.date_array_units(value,
                        A + 6)?,
                era: self.date_property_units(value, ERA)?,
            })
    }
    pub(crate) fn globalization_live_date_text(&self, value: &Value,
        property: &str, index: usize) -> Result<Vec<u16>> {
        if property == "Era" { return self.date_property_units(value, ERA); }
        if let Some(position) =
                STRINGS.iter().position(|name| *name == property) {
            return self.date_property_units(value, F + position as u32);
        }
        if let Some(position) =
                ARRAYS.iter().position(|name| *name == property) {
            let array = self.global_get(value, A + position as u32)?;
            let values = self.array_elements(&array)?;
            let value =
                values.get(index).ok_or_else(||
                            invalid("live date formatting name index"))?;
            return if matches!(value,Value::Null) {
                    Ok(Vec::new())
                } else { self.string_value(value) };
        }
        Err(invalid("unknown live date formatting property"))
    }
    fn date_writable(&self, value: &Value) -> Result<()> {
        if self.global_flag(value, READ_ONLY)? {
            Err(managed("System.InvalidOperationException",
                    "Instance is read-only."))
        } else { Ok(()) }
    }
    fn date_patterns(&mut self, value: &Value, format: u16)
        -> VmResult<Vec<Vec<u16>>> {
        if let Some((array, current)) = pattern_slot(format) {
            let current = self.date_property_units(value, current)?;
            let mut patterns = self.date_array_units(value, array)?;
            if patterns.first() != Some(&current) {
                if let Some(position) =
                        patterns.iter().position(|p| p == &current) {
                    patterns.swap(0, position);
                } else { patterns.insert(0, current); }
            }
            return Ok(patterns);
        }
        let single =
            match format {
                109 | 77 => Some(self.date_property_units(value, F + 9)?),
                111 | 79 =>
                    Some(units("yyyy'-'MM'-'dd'T'HH':'mm':'ss.fffffffK")),
                114 | 82 =>
                    Some(units("ddd, dd MMM yyyy HH':'mm':'ss 'GMT'")),
                115 => Some(units("yyyy'-'MM'-'dd'T'HH':'mm':'ss")),
                117 => Some(units("yyyy'-'MM'-'dd HH':'mm':'ss'Z'")),
                _ => None,
            };
        if let Some(pattern) = single { return Ok(vec![pattern]); }
        let (date, time) =
            match format {
                102 => (68, 116),
                70 | 85 => (68, 84),
                103 => (100, 116),
                71 => (100, 84),
                _ =>
                    return Err(self.completion_parameter_error("System.ArgumentException",
                                "format")),
            };
        let dates = self.date_patterns(value, date)?;
        let times = self.date_patterns(value, time)?;
        let mut out = Vec::new();
        for date in dates {
            for time in &times { out.push(joined(&date, time)); }
        }
        Ok(out)
    }
    pub(super) fn global_date_call(&mut self, e: &ExternalMethod,
        args: &[Value], owner: &str, p: &[&str], r: &str)
        -> VmResult<Option<Value>> {
        if !e.owner.generic_args.is_empty() { return Err(unsupported(e)); }
        if !e.signature.has_this {
            if owner != DATE_INFO { return Err(unsupported(e)); }
            return Ok(Some(match e.name.as_str() {
                            "get_InvariantInfo" if p.is_empty() && r == DATE_INFO =>
                                self.date_invariant()?,
                            "get_CurrentInfo" if p.is_empty() && r == DATE_INFO =>
                                self.date_current()?,
                            "GetInstance" if
                                p == ["System.IFormatProvider"] && r == DATE_INFO =>
                                self.globalization_date_info(&args[0])?,
                            "ReadOnly" if p == [DATE_INFO] && r == DATE_INFO => {
                                if matches!(args[0],Value::Null) {
                                    return Err(self.completion_parameter_error("System.ArgumentNullException",
                                                "dtfi"));
                                }
                                if self.global_flag(&args[0], READ_ONLY)? {
                                    args[0].clone()
                                } else { self.global_clone_date_format(&args[0], true)? }
                            }
                            _ => return Err(unsupported(e)),
                        }));
        }
        if !self.global_type(&args[0], DATE_INFO)? {
            return Err(unsupported(e));
        }
        let value = &args[0];
        let n = e.name.as_str();
        if owner == "System.IFormatProvider" && n != "GetFormat" ||
                owner == "System.ICloneable" && n != "Clone" {
            return Err(unsupported(e));
        }
        if n == ".ctor" && owner == DATE_INFO && p.is_empty() &&
                r == "System.Void" {
            self.date_init(value, "", false)?;
            return Ok(None);
        }
        if n == "GetFormat" && p == ["System.Type"] && r == "System.Object" {
            return Ok(Some(if !matches!(args[1],Value::Null) &&
                                self.reflected_type(&args[1]).is_ok_and(|ty|
                                        ty.is_builtin() &&
                                            self.base_type_name(&ty).is_ok_and(|name|
                                                    name == DATE_INFO)) {
                            value.clone()
                        } else { Value::Null }));
        }
        if n == "Clone" && p.is_empty() && r == "System.Object" {
            return Ok(Some(self.global_clone_date_format(value, false)?));
        }
        if owner != DATE_INFO { return Err(unsupported(e)); }
        if let Some(property) = n.strip_prefix("get_") {
            if p.is_empty() && r == "System.String" {
                if property == "NativeCalendarName" {
                    let native = self.global_get(value, NATIVE_CALENDAR)?;
                    if matches!(native,Value::Null) {
                        return Err(Error::Unsupported("native Gregorian calendar label is not supplied by this globalization provider".into()).into());
                    }
                    return Ok(Some(native));
                }
                if let Some(index) =
                        STRINGS.iter().position(|name| *name == property) {
                    return Ok(Some(Value::Object(self.string_utf16(self.date_property_units(value,
                                                    F + index as u32)?)?)));
                }
                let text =
                    match property {
                        "RFC1123Pattern" =>
                            Some("ddd, dd MMM yyyy HH':'mm':'ss 'GMT'"),
                        "SortableDateTimePattern" =>
                            Some("yyyy'-'MM'-'dd'T'HH':'mm':'ss"),
                        "UniversalSortableDateTimePattern" =>
                            Some("yyyy'-'MM'-'dd HH':'mm':'ss'Z'"),
                        _ => None,
                    };
                if let Some(text) = text {
                    return Ok(Some(Value::Object(self.string(text)?)));
                }
            }
            if p.is_empty() && r == "System.String[]" {
                if let Some(index) =
                        ARRAYS.iter().position(|name| *name == property) {
                    let values =
                        self.array_elements(&self.global_get(value,
                                            A + index as u32)?)?;
                    return Ok(Some(Value::Object(self.make_array(TypeHandle::builtin(14),
                                            values)?)));
                }
            }
            if property == "IsReadOnly" && p.is_empty() &&
                    r == "System.Boolean" {
                return Ok(Some(Value::I32(i32::from(self.global_flag(value,
                                            READ_ONLY)?))));
            }
            if p.is_empty() &&
                    (property == "FirstDayOfWeek" && r == "System.DayOfWeek" ||
                            property == "CalendarWeekRule" &&
                                r == "System.Globalization.CalendarWeekRule") {
                return Ok(Some(self.global_get(value,
                                    if property == "FirstDayOfWeek" { FIRST } else { WEEK })?));
            }
            if property == "Calendar" && p.is_empty() &&
                    r == "System.Globalization.Calendar" {
                return Ok(Some(self.date_calendar(value)?));
            }
        }
        if let Some(property) = n.strip_prefix("set_") {
            if property == "Calendar" &&
                        p == ["System.Globalization.Calendar"] && r == "System.Void"
                {
                self.date_writable(value)?;
                if matches!(args[1],Value::Null) {
                    return Err(self.completion_parameter_error("System.ArgumentNullException",
                                "value"));
                }
                if self.global_get(value, CALENDAR)? == args[1] {
                    return Ok(None);
                }
                match self.gregorian_calendar_type(&args[1])? {
                    Some(1) => (),
                    Some(_) =>
                        return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException",
                                    "value")),
                    None =>
                        return Err(Error::Unsupported("DateTimeFormatInfo requires an implemented optional calendar for this culture".into()).into()),
                }
                let fresh = self.date_new(&self.global_name(value)?, false)?;
                let _root = self.heap.root(fresh.as_object()?)?;
                for token in
                    [F + 2, F + 4, F + 5, F + 9, F + 10, A, A + 1, A + 2, A + 3,
                            A + 4, A + 5, A + 6, P, P + 1, P + 4, ABBR_ERA, ERA,
                            NATIVE_CALENDAR] {
                    self.global_put(value, token,
                            self.global_get(&fresh, token)?)?;
                }
                self.global_put(value, F + 8, Value::Null)?;
                self.global_put(value, CALENDAR, args[1].clone())?;
                return Ok(None);
            }
            if let Some(index) =
                    STRINGS.iter().position(|name| *name == property) {
                if p == ["System.String"] && r == "System.Void" {
                    self.date_writable(value)?;
                    if matches!(args[1],Value::Null) {
                        return Err(self.completion_parameter_error("System.ArgumentNullException",
                                    "value"));
                    }
                    self.global_put(value, F + index as u32, args[1].clone())?;
                    if matches!(index,5|7) {
                        self.global_put(value, F + 8, Value::Null)?;
                    }
                    return Ok(None);
                }
            }
            if let Some(index) =
                    ARRAYS.iter().position(|name| *name == property) {
                if p == ["System.String[]"] && r == "System.Void" {
                    self.date_writable(value)?;
                    if matches!(args[1],Value::Null) {
                        return Err(self.completion_parameter_error("System.ArgumentNullException",
                                    "value"));
                    }
                    let values = self.array_elements(&args[1])?;
                    let length = if index < 3 { 7 } else { 13 };
                    if values.len() != length {
                        return Err(self.completion_parameter_error("System.ArgumentException",
                                    "value"));
                    }
                    if values[..if index < 3 {
                                            7
                                        } else { 12 }].iter().any(|v| matches!(v,Value::Null)) {
                        return Err(self.completion_parameter_error("System.ArgumentNullException",
                                    "value"));
                    }
                    self.global_put(value, A + index as u32, args[1].clone())?;
                    return Ok(None);
                }
            }
            if r == "System.Void" &&
                    (property == "FirstDayOfWeek" && p == ["System.DayOfWeek"]
                            ||
                            property == "CalendarWeekRule" &&
                                p == ["System.Globalization.CalendarWeekRule"]) {
                self.date_writable(value)?;
                let n = args[1].as_i32()?;
                if !(0..=if property == "FirstDayOfWeek" {
                                        6
                                    } else { 2 }).contains(&n) {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException",
                                "value"));
                }
                self.global_put(value,
                        if property == "FirstDayOfWeek" { FIRST } else { WEEK },
                        Value::I32(n))?;
                return Ok(None);
            }
        }
        let result =
            match n {
                "GetDayName" | "GetAbbreviatedDayName" | "GetShortestDayName"
                    if p == ["System.DayOfWeek"] && r == "System.String" => {
                    let index = args[1].as_i32()?;
                    if !(0..=6).contains(&index) {
                        return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException",
                                    "dayofweek"));
                    }
                    let token =
                        A +
                            match n {
                                "GetDayName" => 0,
                                "GetAbbreviatedDayName" => 1,
                                _ => 2,
                            };
                    self.array_elements(&self.global_get(value,
                                                token)?)?[index as usize].clone()
                }
                "GetMonthName" | "GetAbbreviatedMonthName" if
                    p == ["System.Int32"] && r == "System.String" => {
                    let index = args[1].as_i32()?;
                    if !(1..=13).contains(&index) {
                        return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException",
                                    "month"));
                    }
                    self.array_elements(&self.global_get(value,
                                                A +
                                                    if n == "GetMonthName" {
                                                        3
                                                    } else { 4 })?)?[(index - 1) as usize].clone()
                }
                "GetEraName" | "GetAbbreviatedEraName" if
                    p == ["System.Int32"] && r == "System.String" => {
                    if !(0..=1).contains(&args[1].as_i32()?) {
                        return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException",
                                    "era"));
                    }
                    self.global_get(value,
                            if n == "GetEraName" { ERA } else { ABBR_ERA })?
                }
                "GetEra" if p == ["System.String"] && r == "System.Int32" => {
                    if matches!(args[1],Value::Null) {
                        return Err(self.completion_parameter_error("System.ArgumentNullException",
                                    "eraName"));
                    }
                    let text = self.string_value(&args[1])?;
                    let mut found = false;
                    for token in [ERA, ABBR_ERA] {
                        let name = self.date_property_units(value, token)?;
                        if !name.is_empty() &&
                                self.globalization_ordinal_ignore_case_units(&text, &name)?
                            {
                            found = true;
                        }
                    }
                    if matches!(text.as_slice(),[65|97,68|100]) {
                        found = true;
                    }
                    Value::I32(if found { 1 } else { -1 })
                }
                "GetAllDateTimePatterns" if
                    r == "System.String[]" &&
                        (p.is_empty() || p == ["System.Char"]) => {
                    let mut out = Vec::new();
                    if p.is_empty() {
                        for c in "dDfFgGmMoOrRstTuUyY".bytes() {
                            out.extend(self.date_patterns(value, c as u16)?);
                        }
                    } else {
                        out = self.date_patterns(value, args[1].as_i32()? as u16)?;
                    }
                    self.date_string_array(&out)?
                }
                "SetAllDateTimePatterns" if
                    p == ["System.String[]", "System.Char"] &&
                        r == "System.Void" => {
                    self.date_writable(value)?;
                    if matches!(args[1],Value::Null) {
                        return Err(self.completion_parameter_error("System.ArgumentNullException",
                                    "patterns"));
                    }
                    let patterns = self.array_elements(&args[1])?;
                    if patterns.is_empty() {
                        return Err(self.completion_parameter_error("System.ArgumentException",
                                    "patterns"));
                    }
                    for (i, pattern) in patterns.iter().enumerate() {
                        if matches!(pattern,Value::Null) {
                            return Err(self.completion_parameter_error("System.ArgumentNullException",
                                        &format!("patterns[{i}]")));
                        }
                    }
                    let Some((array, current)) =
                        pattern_slot(args[2].as_i32()? as
                                u16) else {
                            return Err(self.completion_parameter_error("System.ArgumentException",
                                        "format"));
                        };
                    self.global_put(value, array, args[1].clone())?;
                    self.global_put(value, current, patterns[0].clone())?;
                    if current == F + 5 || current == F + 7 {
                        self.global_put(value, F + 8, Value::Null)?;
                    }
                    return Ok(None);
                }
                _ => return Err(unsupported(e)),
            };
        Ok(Some(result))
    }
}
