//! Solar calendar arithmetic and the inherited Calendar dispatch contract.
//! Callback-facing wrappers call real managed overrides and retain their roots.
use super::*;
#[cfg(test)]
mod tests;
mod solar;

const CALENDAR: &str = "System.Globalization.Calendar";
const GREGORIAN: &str = "System.Globalization.GregorianCalendar";
const READ_ONLY: u32 = 0xfb70_0001;
const CALENDAR_TYPE: u32 = 0xfcbd_b001;
const TWO_DIGIT_YEAR: u32 = 0xfcbd_b002;
const NATIVE_DEPTH: u32 = 0xfcbd_b0ff;

fn parameter(vm: &mut Runtime, name: &str) -> Trap {
    vm.completion_parameter_error("System.ArgumentOutOfRangeException", name)
}

fn get(vm: &Runtime, value: &Value, token: u32, default: i32) -> Result<i32> {
    let value = vm.deref(value)?;
    let ObjectData::Instance { ty, fields } =
        vm.heap.get(value.as_object()?)? else {
            return Err(invalid("Calendar requires instance storage"));
        };
    fields.get(&field(ty,
                            token)).map(Value::as_i32).transpose().map(|v|
            v.unwrap_or(default))
}

fn put(vm: &mut Runtime, value: &Value, token: u32, number: i32)
    -> Result<()> {
    let value = vm.deref(value)?;
    let ObjectData::Instance { ty, fields } =
        vm.heap.get_mut(value.as_object()?)? else {
            return Err(invalid("Calendar requires instance storage"));
        };
    fields.insert(field(ty, token), Value::I32(number));
    Ok(())
}

fn writable(vm: &Runtime, value: &Value) -> Result<()> {
    if get(vm, value, READ_ONLY, 0)? != 0 {
        return Err(managed("System.InvalidOperationException",
                    "Instance is read-only."));
    }
    Ok(())
}

impl Runtime {
    pub(crate) fn calendar_two_digit_year(&mut self, calendar: &Value, year: i32)
        -> VmResult<i32> {
        calendar_scope(self, &[calendar.clone()], |vm| {
            Ok(virtual_call(vm, calendar, "ToFourDigitYear", &["System.Int32"],
                "System.Int32", &[Value::I32(year)])?.as_i32()?)
        })
    }

    pub(crate) fn calendar_clone_virtual(&mut self, calendar: &Value)
        -> VmResult<Value> {
        calendar_scope(self, &[calendar.clone()],
            |vm|
                {
                    virtual_call(vm, calendar, "Clone", &[], "System.Object",
                        &[])
                })
    }

    pub(crate) fn calendar_date_part(&mut self, calendar: &Value, name: &str,
        time: &Value) -> VmResult<i32> {
        if !matches!(name, "GetYear" | "GetMonth" | "GetDayOfMonth" |
                    "GetDayOfWeek" | "GetEra" | "GetDayOfYear") {
            return Err(invalid("Unsupported Calendar date-part bridge name").into());
        }
        let returned =
            if name == "GetDayOfWeek" {
                "System.DayOfWeek"
            } else { "System.Int32" };
        let roots = [calendar.clone(), time.clone()];
        calendar_scope(self, &roots,
            |vm|
                {
                    Ok(virtual_call(vm, calendar, name, &["System.DateTime"],
                                        returned, &[time.clone()])?.as_i32()?)
                })
    }

    pub(crate) fn calendar_to_datetime(&mut self, calendar: &Value,
        components: &[Value]) -> VmResult<Value> {
        if components.len() != 8 {
            return Err(invalid("Calendar.ToDateTime bridge requires eight components").into());
        }
        if matches!(self.deref(calendar)?, Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException",
                        "calendar"));
        }
        let mut roots = vec![calendar.clone()];
        roots.extend_from_slice(components);
        calendar_scope(self, &roots,
            |vm|
                {
                    virtual_call(vm, calendar, "ToDateTime",
                        &["System.Int32"; 8], "System.DateTime", components)
                })
    }

    pub(crate) fn gregorian_calendar_clone(&mut self, value: &Value,
        readonly: bool) -> Result<Value> {
        let value = self.deref(value)?;
        let object = value.as_object()?;
        let _root = self.heap.root(object)?;
        let actual = self.value_type(&value)?;
        let calendar = self.builtin_type(CALENDAR);
        if !self.type_assignable(&actual, &calendar)? {
            return Err(invalid("Calendar clone requires an actual Calendar instance"));
        }
        self.heap.check_allocation_budget(self.heap.get(object)?)?;
        let ObjectData::Instance { ty, fields } =
            self.heap.get(object)? else {
                return Err(invalid("Calendar clone storage"));
            };
        let mut fields = fields.clone();
        fields.insert(field(ty, READ_ONLY), Value::I32(i32::from(readonly)));
        let ty = ty.clone();
        Ok(Value::Object(self.heap.allocate(ObjectData::Instance {
                            ty,
                            fields,
                        })?))
    }

    pub(crate) fn gregorian_calendar_type(&mut self, value: &Value)
        -> Result<Option<i32>> {
        let value = self.deref(value)?;
        if matches!(value, Value::Null) { return Ok(None); }
        let actual = self.value_type(&value)?;
        let gregorian = self.builtin_type(GREGORIAN);
        if !self.type_assignable(&actual, &gregorian)? { return Ok(None); }
        Ok(Some(get(self, &value, CALENDAR_TYPE, 1)?))
    }
}

fn signature(vm: &mut Runtime, name: &str) -> TypeSig {
    match name {
        "System.Void" => TypeSig::Void,
        "System.Boolean" => TypeSig::Bool,
        "System.Int32" => TypeSig::I4,
        "System.Double" => TypeSig::R8,
        "System.Object" => TypeSig::Object,
        "System.Int32[]" => TypeSig::SzArray(Box::new(TypeSig::I4)),
        _ => {
            let ty = vm.builtin_type(name);
            if matches!(name, "System.DateTime" | "System.DayOfWeek" |
                    "System.Globalization.CalendarWeekRule" |
                    "System.Globalization.CalendarAlgorithmType" |
                    "System.Globalization.GregorianCalendarTypes") {
                TypeSig::ValueType(ty.token)
            } else { TypeSig::Class(ty.token) }
        }
    }
}

fn virtual_call(vm: &mut Runtime, receiver: &Value, name: &str,
    parameters: &[&str], returned: &str, arguments: &[Value])
    -> VmResult<Value> {
    let method =
        ExternalMethod {
            owner: vm.builtin_type(CALENDAR),
            name: name.into(),
            assembly: usize::MAX,
            method_args: Vec::new(),
            method_token: None,
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: parameters.iter().map(|name|
                            signature(vm, name)).collect(),
                return_type: signature(vm, returned),
                calling_convention: 0,
                sentinel: None,
            },
        };
    let target = vm.virtual_target(CallTarget::External(std::sync::Arc::new(method)), receiver)?;
    let mut values = vec![receiver.clone()];
    values.extend_from_slice(arguments);
    vm.invoke_target(target,
                values)?.ok_or_else(||
            invalid("Calendar callback returned void").into())
}

fn year(vm: &mut Runtime, value: i32) -> VmResult<()> {
    if !(1..=9999).contains(&value) { return Err(parameter(vm, "year")); }
    Ok(())
}
fn month(vm: &mut Runtime, value: i32) -> VmResult<()> {
    if !(1..=12).contains(&value) { return Err(parameter(vm, "month")); }
    Ok(())
}
fn era(vm: &mut Runtime, value: i32) -> VmResult<()> {
    if !matches!(value, 0 | 1) { return Err(parameter(vm, "era")); }
    Ok(())
}
fn ticks(vm: &Runtime, value: &Value) -> Result<i64> {
    let record = vm.time_record(value)?;
    if vm.base_type_name(&record.ty)? != "System.DateTime" {
        return Err(invalid("Calendar argument requires DateTime"));
    }
    check_date(vm.time_get(value, TICKS)?)
}

fn checked_result(vm: &mut Runtime, receiver: &Value, result: i64)
    -> VmResult<Value> {
    let low =
        virtual_call(vm, receiver, "get_MinSupportedDateTime", &[],
                "System.DateTime", &[])?;
    let high =
        virtual_call(vm, receiver, "get_MaxSupportedDateTime", &[],
                "System.DateTime", &[])?;
    if result < ticks(vm, &low)? || result > ticks(vm, &high)? {
        return Err(managed("System.ArgumentException",
                        "Result is outside this calendar's supported range.").into());
    }
    Ok(vm.time_value("System.DateTime", check_date(result)?, 0, 0))
}

fn add_milliseconds(vm: &mut Runtime, receiver: &Value, time: &Value,
    value: f64, scale: f64) -> VmResult<Value> {
    let rounded = value * scale + if value >= 0.0 { 0.5 } else { -0.5 };
    let limit = 315_537_897_600_000.0;
    if !(rounded > -limit && rounded < limit) {
        return Err(parameter(vm, "value"));
    }
    let result = ticks(vm, time)? + (rounded as i64) * 10_000;
    checked_result(vm, receiver, result)
}

fn add_months(vm: &mut Runtime, receiver: &Value, time: &Value, months: i32)
    -> VmResult<Value> {
    if !(-120_000..=120_000).contains(&months) {
        return Err(parameter(vm, "months"));
    }
    let original = ticks(vm, time)?;
    let (y, m, d) = date_parts(original)?;
    let total = i64::from(y - 1) * 12 + i64::from(m - 1) + i64::from(months);
    if !(0..9999 * 12).contains(&total) {
        return Err(managed("System.ArgumentOutOfRangeException",
                        "Year, month and day are outside the supported range.").into());
    }
    let y = (total / 12 + 1) as i32;
    let m = (total % 12 + 1) as i32;
    let result = date_ticks(y, m, d.min(month_days(y, m)?))? + original % DAY;
    checked_result(vm, receiver, result)
}

fn week_parts(vm: &mut Runtime, receiver: &Value, time: &Value)
    -> VmResult<(i32, i32)> {
    let day =
        virtual_call(vm, receiver, "GetDayOfYear", &["System.DateTime"],
                            "System.Int32", &[time.clone()])?.as_i32()?.wrapping_sub(1);
    let weekday =
        virtual_call(vm, receiver, "GetDayOfWeek", &["System.DateTime"],
                        "System.DayOfWeek", &[time.clone()])?.as_i32()?;
    Ok((day, weekday.wrapping_sub(day % 7)))
}

fn week_minimum(vm: &mut Runtime, receiver: &Value, first: i32, full: i32)
    -> VmResult<i32> {
    let minimum =
        virtual_call(vm, receiver, "get_MinSupportedDateTime", &[],
                "System.DateTime", &[])?;
    let day =
        virtual_call(vm, receiver, "GetDayOfYear", &["System.DateTime"],
                            "System.Int32", &[minimum])?.as_i32()?.wrapping_sub(1);
    let minimum =
        virtual_call(vm, receiver, "get_MinSupportedDateTime", &[],
                "System.DateTime", &[])?;
    let weekday =
        virtual_call(vm, receiver, "GetDayOfWeek", &["System.DateTime"],
                        "System.DayOfWeek", &[minimum])?.as_i32()?;
    let january = weekday.wrapping_sub(day % 7);
    let offset = first.wrapping_add(7).wrapping_sub(january) % 7;
    if offset == 0 || offset >= full { return Ok(1); }
    let before =
        virtual_call(vm, receiver, "get_DaysInYearBeforeMinSupportedYear",
                            &[], "System.Int32", &[])?.as_i32()?.wrapping_sub(1);
    let january_before = january.wrapping_sub(1).wrapping_sub(before % 7);
    let initial = first.wrapping_sub(january_before).wrapping_add(14) % 7;
    let day =
        before.wrapping_sub(initial).wrapping_add(if initial >= full {
                7
            } else { 0 });
    Ok(day / 7 + 1)
}

fn week(vm: &mut Runtime, receiver: &Value, time: &Value, rule: i32,
    first: i32) -> VmResult<i32> {
    if !(0..=6).contains(&first) {
        return Err(parameter(vm, "firstDayOfWeek"));
    }
    if !(0..=2).contains(&rule) { return Err(parameter(vm, "rule")); }
    let mut current = time.clone();
    // Ordinary Gregorian inputs need at most one previous-year calculation.
    // A hostile managed override cannot turn this into unbounded native recursion.
    for _ in 0..12 {
        let (day, january) = week_parts(vm, receiver, &current)?;
        if rule == 0 {
            let offset = january.wrapping_sub(first).wrapping_add(14) % 7;
            return Ok(day.wrapping_add(offset) / 7 + 1);
        }
        let full = if rule == 1 { 7 } else { 4 };
        let mut offset = first.wrapping_sub(january).wrapping_add(14) % 7;
        if offset != 0 && offset >= full { offset -= 7; }
        let index = day.wrapping_sub(offset);
        if index >= 0 { return Ok(index / 7 + 1); }
        let minimum =
            virtual_call(vm, receiver, "get_MinSupportedDateTime", &[],
                    "System.DateTime", &[])?;
        let previous =
            i128::from(ticks(vm, &current)?) -
                (i128::from(day) + 1) * i128::from(DAY);
        if previous < i128::from(ticks(vm, &minimum)?) {
            return week_minimum(vm, receiver, first, full);
        }
        let previous =
            i64::try_from(previous).map_err(|_|
                        invalid("Calendar week callback overflow"))?;
        current =
            vm.time_value("System.DateTime", check_date(previous)?, 0, 0);
    }
    Err(Error::ResourceLimit("Calendar week callbacks exceed twelve previous-year transitions".into()).into())
}

fn shape(vm: &mut Runtime, method: &ExternalMethod, args: &[Value])
    -> VmResult<Vec<String>> {
    let owner = vm.base_type_name(&method.owner)?;
    if !method.owner.is_builtin() || !method.owner.generic_args.is_empty() ||
            !(matches!(owner.as_str(), CALENDAR | GREGORIAN |
                    "System.ICloneable") || solar::is_name(&owner)) {
        return Err(unsupported(method));
    }
    let count = method.signature.params.len();
    let mut p = Vec::new();
    let returned =
        match (method.name.as_str(), count) {
            (".ctor", 0) => "System.Void",
            (".ctor", 1) if owner == GREGORIAN => {
                p.push("System.Globalization.GregorianCalendarTypes");
                "System.Void"
            }
            ("ReadOnly", 1) if owner != "System.ICloneable" => {
                p.push(CALENDAR);
                CALENDAR
            }
            ("Clone", 0) => "System.Object",
            ("get_IsReadOnly", 0) => "System.Boolean",
            ("get_MinSupportedDateTime" | "get_MaxSupportedDateTime", 0) =>
                "System.DateTime",
            ("get_AlgorithmType", 0) =>
                "System.Globalization.CalendarAlgorithmType",
            ("get_CalendarType", 0) if owner == GREGORIAN =>
                "System.Globalization.GregorianCalendarTypes",
            ("set_CalendarType", 1) if owner == GREGORIAN => {
                p.push("System.Globalization.GregorianCalendarTypes");
                "System.Void"
            }
            ("get_TwoDigitYearMax" | "get_DaysInYearBeforeMinSupportedYear",
                0) => "System.Int32",
            ("set_TwoDigitYearMax", 1) => {
                p.push("System.Int32");
                "System.Void"
            }
            ("ToFourDigitYear", 1) => {
                p.push("System.Int32");
                "System.Int32"
            }
            ("get_Eras", 0) => "System.Int32[]",
            ("GetDayOfMonth" | "GetDayOfYear" | "GetYear" | "GetMonth" |
                "GetEra" | "GetHour" | "GetMinute" | "GetSecond", 1) => {
                p.push("System.DateTime");
                "System.Int32"
            }
            ("GetMilliseconds", 1) => {
                p.push("System.DateTime");
                "System.Double"
            }
            ("GetDayOfWeek", 1) => {
                p.push("System.DateTime");
                "System.DayOfWeek"
            }
            ("GetDaysInMonth", 2 | 3) => {
                p.resize(count, "System.Int32");
                "System.Int32"
            }
            ("GetDaysInYear" | "GetMonthsInYear" | "GetLeapMonth", 1 | 2) => {
                p.resize(count, "System.Int32");
                "System.Int32"
            }
            ("IsLeapYear", 1 | 2) | ("IsLeapMonth", 2 | 3) |
                ("IsLeapDay", 3 | 4) => {
                p.resize(count, "System.Int32");
                "System.Boolean"
            }
            ("ToDateTime", 7 | 8) => {
                p.resize(count, "System.Int32");
                "System.DateTime"
            }
            ("AddMilliseconds", 2) => {
                p.extend(["System.DateTime", "System.Double"]);
                "System.DateTime"
            }
            ("AddDays" | "AddHours" | "AddMinutes" | "AddSeconds" | "AddWeeks"
                | "AddMonths" | "AddYears", 2) => {
                p.extend(["System.DateTime", "System.Int32"]);
                "System.DateTime"
            }
            ("GetWeekOfYear", 3) => {
                p.extend(["System.DateTime",
                            "System.Globalization.CalendarWeekRule",
                            "System.DayOfWeek"]);
                "System.Int32"
            }
            _ => return Err(unsupported(method)),
        };
    if owner == "System.ICloneable" && method.name != "Clone" {
        return Err(unsupported(method));
    }
    let parameters =
        p.iter().map(|name|
                        {
                            let sig = signature(vm, name);
                            vm.resolve_sig(usize::MAX, &sig, &[], &[])
                        }).collect::<Result<Vec<_>>>()?;
    let sig = signature(vm, returned);
    let result = vm.resolve_sig(usize::MAX, &sig, &[], &[])?;
    if !vm.async_signature_shape(method, args, method.name != "ReadOnly", 0,
                &parameters, &result) {
        return Err(unsupported(method));
    }
    Ok(p.into_iter().map(str::to_string).collect())
}

pub(super) fn call(vm: &mut Runtime, method: &ExternalMethod, args: &[Value])
    -> VmResult<Option<Value>> {
    let parameters = shape(vm, method, args)?;
    calendar_scope(vm, args, |vm| execute(vm, method, args, &parameters))
}

fn calendar_scope<T>(vm: &mut Runtime, args: &[Value],
    action: impl FnOnce(&mut Runtime) -> VmResult<T>) -> VmResult<T> {
    let owner = vm.builtin_type(CALENDAR);
    let key = field(&owner, NATIVE_DEPTH);
    let thread = vm.thread_id;
    let previous =
        vm.thread_statics.get(&thread).and_then(|values|
                                values.get(&key)).map(Value::as_i32).transpose()?.unwrap_or(0);
    if !(0..12).contains(&previous) {
        return Err(Error::ResourceLimit("Calendar native callback depth exceeds twelve".into()).into());
    }
    let inherited = vm.reflection_interpreted_enter()?;
    let roots = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    vm.thread_statics.entry(thread).or_default().insert(key.clone(),
        Value::I32(previous + 1));
    let result = action(vm);
    if previous == 0 {
        vm.thread_statics.entry(thread).or_default().remove(&key);
    } else {
        vm.thread_statics.entry(thread).or_default().insert(key,
            Value::I32(previous));
    }
    vm.transient_roots.truncate(roots);
    vm.reflection_interpreted_exit(inherited);
    result
}

fn execute(vm: &mut Runtime, method: &ExternalMethod, args: &[Value],
    parameters: &[String]) -> VmResult<Option<Value>> {
    let name = method.name.as_str();
    if name == "ReadOnly" {
        if matches!(args[0], Value::Null) {
            return Err(vm.completion_parameter_error("System.ArgumentNullException",
                        "calendar"));
        }
        let actual = vm.value_type(&args[0])?;
        let calendar = vm.builtin_type(CALENDAR);
        if !vm.type_assignable(&actual, &calendar)? {
            return Err(invalid("Calendar.ReadOnly requires an actual Calendar instance").into());
        }
        if get(vm, &args[0], READ_ONLY, 0)? != 0 {
            return Ok(Some(args[0].clone()));
        }
        return Ok(Some(vm.gregorian_calendar_clone(&args[0], true)?));
    }
    let receiver = &args[0];
    let receiver_value = vm.deref(receiver)?;
    if matches!(receiver_value, Value::Null) {
        return Err(managed("System.NullReferenceException",
                        "Null Calendar receiver.").into());
    }
    let actual = vm.value_type(&receiver_value)?;
    let calendar = vm.builtin_type(CALENDAR);
    if !vm.type_assignable(&actual, &calendar)? {
        return Err(invalid("Calendar receiver type mismatch").into());
    }
    if !vm.type_assignable(&actual, &method.owner)? {
        return Err(Error::Unsupported("Calendar method owner is incompatible with its receiver.".into()).into());
    }
    let a = &args[1..];
    if name == "Clone" &&
            vm.base_type_name(&method.owner)? == "System.ICloneable" {
        return Ok(Some(virtual_call(vm, receiver, "Clone", &[],
                            "System.Object", &[])?));
    }
    if name == "Clone" {
        return Ok(Some(vm.gregorian_calendar_clone(receiver, false)?));
    }
    if name == "get_IsReadOnly" {
        return Ok(Some(Value::I32(i32::from(get(vm, receiver, READ_ONLY, 0)?
                                != 0))));
    }
    if name == ".ctor" && vm.base_type_name(&method.owner)? == CALENDAR {
        put(vm, receiver, READ_ONLY, 0)?;
        put(vm, receiver, TWO_DIGIT_YEAR, -1)?;
        return Ok(None);
    }
    let gregorian = vm.gregorian_calendar_type(receiver)?.is_some();
    let solar = if gregorian { None } else { solar::Kind::receiver(vm, receiver)? };
    if !gregorian && solar.is_none() && actual.is_builtin() {
        return Err(Error::Unsupported("A different builtin Calendar requires its own implementation.".into()).into());
    }
    let wrapper =
        match name {
            "GetDaysInMonth" | "IsLeapMonth" => Some(2),
            "GetDaysInYear" | "GetMonthsInYear" | "GetLeapMonth" |
                "IsLeapYear" => Some(1),
            "IsLeapDay" => Some(3),
            "ToDateTime" => Some(7),
            _ => None,
        };
    if wrapper == Some(a.len()) {
        let mut values = a.to_vec();
        values.push(Value::I32(0));
        let returned =
            if name.starts_with("Is") {
                "System.Boolean"
            } else if name == "ToDateTime" {
                "System.DateTime"
            } else { "System.Int32" };
        return Ok(Some(virtual_call(vm, receiver, name,
                            &vec!["System.Int32"; values.len()], returned, &values)?));
    }
    if let Some(kind) = solar {
        return solar::execute(vm, kind, method, args, parameters);
    }
    if !gregorian &&
            !matches!(name, "get_MinSupportedDateTime" |
                    "get_MaxSupportedDateTime" | "get_AlgorithmType" |
                    "get_DaysInYearBeforeMinSupportedYear" |
                    "get_TwoDigitYearMax" | "set_TwoDigitYearMax" |
                    "ToFourDigitYear" | "GetHour" | "GetMinute" | "GetSecond" |
                    "GetMilliseconds" | "GetWeekOfYear" | "AddMilliseconds" |
                    "AddDays" | "AddHours" | "AddMinutes" | "AddSeconds" |
                    "AddWeeks" | "GetLeapMonth") {
        return Err(Error::Unsupported("Abstract Calendar arithmetic requires the receiver's managed override.".into()).into());
    }
    let result =
        match name {
            ".ctor" => {
                let kind = if a.is_empty() { 1 } else { a[0].as_i32()? };
                if !(1..=12).contains(&kind) {
                    return Err(parameter(vm, "type"));
                }
                put(vm, receiver, CALENDAR_TYPE, kind)?;
                put(vm, receiver, TWO_DIGIT_YEAR, 2049)?;
                put(vm, receiver, READ_ONLY, 0)?;
                return Ok(None);
            }
            "get_CalendarType" =>
                Value::I32(get(vm, receiver, CALENDAR_TYPE, 1)?),
            "set_CalendarType" | "set_TwoDigitYearMax" => {
                writable(vm, receiver)?;
                let value = a[0].as_i32()?;
                let (token, range) =
                    if name == "set_CalendarType" {
                        (CALENDAR_TYPE, 1..=12)
                    } else { (TWO_DIGIT_YEAR, 99..=9999) };
                if gregorian && !range.contains(&value) {
                    return Err(parameter(vm, "value"));
                }
                put(vm, receiver, token, value)?;
                return Ok(None);
            }
            "get_TwoDigitYearMax" =>
                Value::I32(get(vm, receiver, TWO_DIGIT_YEAR,
                            if gregorian { 2049 } else { -1 })?),
            "ToFourDigitYear" => {
                let value = a[0].as_i32()?;
                if value < 0 || gregorian && value > 9999 {
                    return Err(parameter(vm, "year"));
                }
                if value < 100 {
                    let century =
                        virtual_call(vm, receiver, "get_TwoDigitYearMax", &[],
                                            "System.Int32", &[])?.as_i32()? / 100;
                    let end =
                        virtual_call(vm, receiver, "get_TwoDigitYearMax", &[],
                                            "System.Int32", &[])?.as_i32()? % 100;
                    Value::I32(century.wrapping_sub(i32::from(value >
                                            end)).wrapping_mul(100).wrapping_add(value))
                } else { Value::I32(value) }
            }
            "get_MinSupportedDateTime" =>
                vm.time_value("System.DateTime", 0, 0, 0),
            "get_MaxSupportedDateTime" =>
                vm.time_value("System.DateTime", MAX_DATE, 0, 0),
            "get_AlgorithmType" => Value::I32(i32::from(gregorian)),
            "get_DaysInYearBeforeMinSupportedYear" => Value::I32(365),
            "get_Eras" =>
                Value::Object(vm.make_array(TypeHandle::builtin(8),
                            vec![Value::I32(1)])?),
            "GetEra" => { ticks(vm, &a[0])?; Value::I32(1) }
            "GetYear" | "GetMonth" | "GetDayOfMonth" | "GetDayOfYear" |
                "GetDayOfWeek" | "GetHour" | "GetMinute" | "GetSecond" |
                "GetMilliseconds" => {
                let value = ticks(vm, &a[0])?;
                let (y, m, d) = date_parts(value)?;
                if name == "GetMilliseconds" {
                    Value::F64((value / 10_000 % 1000) as f64)
                } else {
                    Value::I32(match name {
                            "GetYear" => y,
                            "GetMonth" => m,
                            "GetDayOfMonth" => d,
                            "GetDayOfYear" =>
                                (value / DAY - days_before_year(y) + 1) as i32,
                            "GetDayOfWeek" => ((value / DAY + 1) % 7) as i32,
                            "GetHour" => (value / HOUR % 24) as i32,
                            "GetMinute" => (value / MINUTE % 60) as i32,
                            _ => (value / SECOND % 60) as i32,
                        })
                }
            }
            "GetDaysInMonth" => {
                era(vm, a[2].as_i32()?)?;
                month(vm, a[1].as_i32()?)?;
                year(vm, a[0].as_i32()?)?;
                Value::I32(month_days(a[0].as_i32()?, a[1].as_i32()?)?)
            }
            "GetLeapMonth" if !gregorian => {
                if virtual_call(vm, receiver, "IsLeapYear",
                                        &["System.Int32"; 2], "System.Boolean", a)?.as_i32()? == 0 {
                    Value::I32(0)
                } else {
                    let months =
                        virtual_call(vm, receiver, "GetMonthsInYear",
                                        &["System.Int32"; 2], "System.Int32", a)?.as_i32()?;
                    let mut found = 0;
                    for m in 1..=months {
                        if virtual_call(vm, receiver, "IsLeapMonth",
                                                &["System.Int32"; 3], "System.Boolean",
                                                &[a[0].clone(), Value::I32(m), a[1].clone()])?.as_i32()? !=
                                0 {
                            found = m;
                            break;
                        }
                    }
                    Value::I32(found)
                }
            }
            "GetDaysInYear" | "GetMonthsInYear" | "GetLeapMonth" |
                "IsLeapYear" => {
                era(vm, a[1].as_i32()?)?;
                year(vm, a[0].as_i32()?)?;
                Value::I32(match name {
                        "GetDaysInYear" =>
                            if leap(a[0].as_i32()?) { 366 } else { 365 },
                        "GetMonthsInYear" => 12,
                        "GetLeapMonth" => 0,
                        _ => i32::from(leap(a[0].as_i32()?)),
                    })
            }
            "IsLeapMonth" => {
                era(vm, a[2].as_i32()?)?;
                year(vm, a[0].as_i32()?)?;
                month(vm, a[1].as_i32()?)?;
                Value::I32(0)
            }
            "IsLeapDay" => {
                let (y, m, d) =
                    (a[0].as_i32()?, a[1].as_i32()?, a[2].as_i32()?);
                month(vm, m)?;
                era(vm, a[3].as_i32()?)?;
                year(vm, y)?;
                if d < 1 ||
                        d >
                            virtual_call(vm, receiver, "GetDaysInMonth",
                                            &["System.Int32", "System.Int32"], "System.Int32",
                                            &a[..2])?.as_i32()? {
                    // The exception message evaluates this virtual call again.
                    virtual_call(vm, receiver, "GetDaysInMonth",
                            &["System.Int32", "System.Int32"], "System.Int32",
                            &a[..2])?;
                    return Err(parameter(vm, "day"));
                }
                let is_leap =
                    virtual_call(vm, receiver, "IsLeapYear", &["System.Int32"],
                                        "System.Boolean", &a[..1])?.as_i32()? != 0;
                Value::I32(i32::from(is_leap && m == 2 && d == 29))
            }
            "ToDateTime" => {
                era(vm, a[7].as_i32()?)?;
                if !(0..=999).contains(&a[6].as_i32()?) {
                    return Err(parameter(vm, "millisecond"));
                }
                let result =
                    date_ticks(a[0].as_i32()?, a[1].as_i32()?, a[2].as_i32()?)?
                        + clock_ticks(&a[3..7])?;
                vm.time_value("System.DateTime", result, 0, 0)
            }
            "AddMonths" => add_months(vm, receiver, &a[0], a[1].as_i32()?)?,
            "AddYears" | "AddWeeks" => {
                let amount =
                    a[1].as_i32()?.wrapping_mul(if name == "AddYears" {
                            12
                        } else { 7 });
                virtual_call(vm, receiver,
                        if name == "AddYears" { "AddMonths" } else { "AddDays" },
                        &["System.DateTime", "System.Int32"], "System.DateTime",
                        &[a[0].clone(), Value::I32(amount)])?
            }
            "AddMilliseconds" | "AddDays" | "AddHours" | "AddMinutes" |
                "AddSeconds" => {
                let amount =
                    if parameters[1] == "System.Double" {
                        let Value::F64(number) =
                            a[1] else {
                                return Err(invalid("Calendar double argument").into());
                            };
                        number
                    } else { f64::from(a[1].as_i32()?) };
                let scale =
                    match name {
                        "AddDays" => 86_400_000.0,
                        "AddHours" => 3_600_000.0,
                        "AddMinutes" => 60_000.0,
                        "AddSeconds" => 1000.0,
                        _ => 1.0,
                    };
                add_milliseconds(vm, receiver, &a[0], amount, scale)?
            }
            "GetWeekOfYear" =>
                Value::I32(week(vm, receiver, &a[0], a[1].as_i32()?,
                            a[2].as_i32()?)?),
            _ => return Err(unsupported(method)),
        };
    Ok(Some(result))
}
