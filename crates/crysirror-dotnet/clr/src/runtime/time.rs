//! Tick-based durations, calendar dates, culture-aware parsing and formatting,
//! system time-zone conversion, and monotonic stopwatches.
use super::*;
use std::sync::OnceLock;
use std::time::{Instant, UNIX_EPOCH};
mod json;
mod calendar;
mod local;
mod parse;
pub(super) mod zone;
mod span;
#[cfg(test)]
mod span_tests;
pub(crate) mod format;
#[cfg(test)]
mod format_tests;

const TICKS: u32 = 0xfa30_0001;
const KIND: u32 = 0xfa30_0002;
const OFFSET: u32 = 0xfa30_0003;

/// TimeSpan stores exactly one native-endian Int64 tick count. The synthetic
/// kind/offset bookkeeping fields are not part of its CLR value storage.
pub(super) fn timespan_native_layout(ty: &TypeHandle) -> crate::heap::NativeValueLayout {
    use crate::heap::{NativeScalar, NativeValueKind, NativeValueLayout};
    let ticks = NativeScalar::I64.layout();
    NativeValueLayout {
        size: ticks.size,
        align: ticks.align,
        kind: NativeValueKind::Fields(vec![(field(ty, TICKS), 0, ticks)]),
    }
}
const START: u32 = 0xfa30_0011;
const RUNNING: u32 = 0xfa30_0012;
const SECOND: i64 = 10_000_000;
const MINUTE: i64 = SECOND * 60;
const HOUR: i64 = MINUTE * 60;
const DAY: i64 = HOUR * 24;
const MAX_DATE: i64 = 3_155_378_975_999_999_999;
const UNIX_TICKS: i64 = 621_355_968_000_000_000;
const FILE_TICKS: i64 = 504_911_232_000_000_000;

pub(super) fn is_time_value(name: &str) -> bool {
    matches!(
        name,
        "System.TimeSpan" | "System.DateTime" | "System.DateTimeOffset"
    )
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn overflow() -> Error {
    managed(
        "System.OverflowException",
        "time interval exceeds its tick range",
    )
}
fn format_error() -> Error {
    managed(
        "System.FormatException",
        "invalid invariant time representation",
    )
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("time library method {} {:?}", e.name, e.signature)).into()
}
fn leap(y: i32) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}
fn month_days(y: i32, m: i32) -> Result<i32> {
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) {
        return Err(range("year or month is outside the Gregorian range"));
    }
    Ok(match m {
        2 => {
            if leap(y) {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    })
}
fn days_before_year(y: i32) -> i64 {
    let y = i64::from(y - 1);
    y * 365 + y / 4 - y / 100 + y / 400
}
fn date_ticks(y: i32, m: i32, d: i32) -> Result<i64> {
    if !(1..=month_days(y, m)?).contains(&d) {
        return Err(range("day is outside this month"));
    }
    let mut days = days_before_year(y) + i64::from(d - 1);
    for month in 1..m {
        days += i64::from(month_days(y, month)?);
    }
    Ok(days * DAY)
}
fn date_parts(ticks: i64) -> Result<(i32, i32, i32)> {
    check_date(ticks)?;
    let days = ticks / DAY;
    let (mut lo, mut hi) = (1, 10000);
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if days_before_year(mid) <= days {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let (mut remaining, mut month) = (days - days_before_year(lo), 1);
    while remaining >= i64::from(month_days(lo, month)?) {
        remaining -= i64::from(month_days(lo, month)?);
        month += 1;
    }
    Ok((lo, month, remaining as i32 + 1))
}
fn check_date(t: i64) -> Result<i64> {
    if (0..=MAX_DATE).contains(&t) {
        Ok(t)
    } else {
        Err(range("date is outside years 1 through 9999"))
    }
}
fn hash_ticks(t: i64) -> i32 {
    t as i32 ^ (t >> 32) as i32
}
pub(super) fn timestamp() -> Result<i64> {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let now = crate::platform::instant_now()?;
    Ok(now
        .saturating_duration_since(*EPOCH.get_or_init(|| now))
        .as_nanos()
        .min(i64::MAX as u128) as i64)
}
pub(super) fn utc_now() -> Result<i64> {
    let ticks = match crate::platform::system_time_now()?.duration_since(UNIX_EPOCH) {
        Ok(d) => i128::from(UNIX_TICKS) + (d.as_nanos() / 100) as i128,
        Err(e) => i128::from(UNIX_TICKS) - (e.duration().as_nanos() / 100) as i128,
    };
    check_date(i64::try_from(ticks).map_err(|_| range("system clock outside DateTime range"))?)
}
fn interval(value: f64, scale: i64) -> Result<i64> {
    if value.is_nan() {
        return Err(managed(
            "System.ArgumentException",
            "duration cannot be NaN",
        ));
    }
    let ticks = value * scale as f64;
    if !ticks.is_finite() || ticks > i64::MAX as f64 || ticks < i64::MIN as f64 {
        return Err(overflow());
    }
    if ticks == i64::MAX as f64 {
        Ok(i64::MAX)
    } else {
        Ok(ticks as i64)
    }
}
fn span_text(ticks: i64, format: &str) -> Result<String> {
    if !matches!(format, "" | "c" | "t" | "T" | "g" | "G") {
        return Err(Error::Unsupported(
            "only invariant TimeSpan c/g/G formats are implemented".into(),
        ));
    }
    let n = i128::from(ticks).abs();
    let days = n / i128::from(DAY);
    let hours = n / i128::from(HOUR) % 24;
    let minutes = n / i128::from(MINUTE) % 60;
    let seconds = n / i128::from(SECOND) % 60;
    let fraction = n % i128::from(SECOND);
    let sign = if ticks < 0 { "-" } else { "" };
    let mut out = if format == "G" {
        format!("{sign}{days}:{hours:02}:{minutes:02}:{seconds:02}")
    } else if format == "g" {
        if days != 0 {
            format!("{sign}{days}:{hours}:{minutes:02}:{seconds:02}")
        } else {
            format!("{sign}{hours}:{minutes:02}:{seconds:02}")
        }
    } else if days != 0 {
        format!("{sign}{days}.{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{sign}{hours:02}:{minutes:02}:{seconds:02}")
    };
    if fraction != 0 || format == "G" {
        let f = format!("{fraction:07}");
        out.push('.');
        out.push_str(if format == "g" {
            f.trim_end_matches('0')
        } else {
            &f
        });
    }
    Ok(out)
}
fn parse_span(text: &str, exact: Option<&str>) -> Result<i64> {
    if exact.is_some_and(|f| !matches!(f, "c" | "t" | "T" | "g" | "G")) {
        if exact.is_some_and(|f| f.len() <= 1) {
            return Err(format_error());
        }
        return Err(Error::Unsupported(
            "only invariant TimeSpan c/g/G parsing is implemented".into(),
        ));
    }
    let constant = matches!(exact, Some("c" | "t" | "T"));
    let localized = matches!(exact, Some("g" | "G"));
    // The legacy constant parser skips only spaces/tabs. The general parser
    // accepts surrounding whitespace and tries both invariant day separators.
    let s = if constant {
        text.trim_matches([' ', '\t'])
    } else {
        text.trim()
    };
    let (negative, s) = if let Some(s) = s.strip_prefix('-') {
        (true, s)
    } else {
        (false, s)
    };
    if s.is_empty() || s.starts_with('+') || !s.is_ascii() {
        return Err(format_error());
    }
    let number = |s: &str| -> Result<i128> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format_error());
        }
        s.parse().map_err(|_| overflow())
    };
    let mut fields: Vec<&str> = s.split(':').collect();
    let colon_days = fields.len() == 4;
    let dot_days = fields[0].contains('.');
    if (constant && colon_days) || (localized && dot_days) {
        return Err(format_error());
    }
    if exact == Some("G") && (!colon_days || !fields[3].contains('.') || fields[3].starts_with('.'))
    {
        return Err(format_error());
    }
    let mut days = 0i128;
    let mut explicit_days = false;
    if fields.len() == 1 {
        days = number(s)?;
        explicit_days = true;
        fields = vec!["0", "0", "0"];
    } else if let Some((d, h)) = fields[0].split_once('.') {
        days = number(d)?;
        explicit_days = true;
        fields[0] = h;
    } else if fields.len() == 4 {
        days = number(fields.remove(0))?;
        explicit_days = true;
    }
    if fields.len() != 2 && fields.len() != 3 {
        return Err(format_error());
    }
    let mut hours = number(fields[0])?;
    let mut minutes = number(fields[1])?;
    let mut seconds = 0;
    let mut fraction = 0;
    if fields.len() == 3 {
        if let Some((s, f)) = fields[2].split_once('.') {
            // Both standard parsers preserve the old h:m:.fraction form.
            // Only constant format also permits an empty fraction after '.'.
            seconds = if s.is_empty() { 0 } else { number(s)? };
            if f.is_empty() {
                if !constant {
                    return Err(format_error());
                }
            } else {
                let value = number(f)?;
                if f.len() > 7 {
                    if constant {
                        return Err(format_error());
                    }
                    if value != 0 {
                        // General parsing preserves the framework's unusual
                        // overprecision rule: a leading zero permits decimal
                        // rounding, whereas eight nonzero-leading digits fail.
                        if !f.starts_with('0') || value > 0x0fff_ffff {
                            return Err(overflow());
                        }
                        let zeroes = f.bytes().take_while(|b| *b == b'0').count();
                        if zeroes <= 7 {
                            let divisor = 10i128.pow((f.len() - 7) as u32);
                            fraction = (value + divisor / 2) / divisor;
                        }
                    }
                } else {
                    fraction = value * 10i128.pow(7 - f.len() as u32);
                }
            }
        } else {
            seconds = number(fields[2])?;
        }
    }
    if (hours > 23 || minutes > 59 || seconds > 59)
        && fields.len() == 3
        && !explicit_days
        && !constant
        && exact != Some("G")
        && !fields[2].contains('.')
    {
        days = hours;
        hours = minutes;
        minutes = seconds;
        seconds = 0;
    }
    if hours > 23 || minutes > 59 || seconds > 59 {
        return Err(overflow());
    }
    let total = days
        .checked_mul(i128::from(DAY))
        .and_then(|n| {
            n.checked_add(
                hours * i128::from(HOUR)
                    + minutes * i128::from(MINUTE)
                    + seconds * i128::from(SECOND)
                    + fraction,
            )
        })
        .ok_or_else(overflow)?;
    let total = if negative { -total } else { total };
    i64::try_from(total).map_err(|_| overflow())
}

impl Runtime {
    /// A `System.DateTime` (`kind`: 0 unspecified, 1 UTC, 2 local) or
    /// `System.TimeSpan` (`kind` 0) value of `ticks`.
    pub fn new_time_value(&mut self, name: &str, ticks: i64, kind: i32) -> Value {
        self.time_value(name, ticks, kind, 0)
    }

    /// (ticks, kind) of a DateTime or TimeSpan value.
    pub fn time_value_parts(&self, value: &Value) -> Result<(i64, i32)> {
        Ok((self.time_get(value, TICKS)?, self.time_get(value, KIND)? as i32))
    }

    /// `DateTime.ToUniversalTime().Ticks`: local and unspecified values are
    /// wall times of the local zone.
    pub fn datetime_utc_ticks(&mut self, value: &Value) -> Result<i64> {
        let (ticks, kind) = self.time_value_parts(value)?;
        if kind == 1 {
            return Ok(ticks);
        }
        let minutes = self.local_offset_for_wall(ticks)?;
        Ok(ticks - i64::from(minutes) * 600_000_000)
    }

    /// Allocate a managed box containing one System.TimeSpan with the given tick count.
    pub fn boxed_timespan_ticks(&mut self, ticks: i64) -> Result<Value> {
        let ty = self.builtin_type("System.TimeSpan");
        self.box_for_type(Self::time_value_type(ty.clone(), ticks, 0, 0), &ty)
    }

    /// Inspect an exact managed TimeSpan box. Null and other live objects yield None.
    pub fn unbox_timespan_ticks(&self, value: &Value) -> Result<Option<i64>> {
        match value {
            Value::Null => Ok(None),
            Value::Object(object) => match self.heap.get(*object)? {
                ObjectData::Boxed { ty, .. } if ty.is_builtin() && self.base_type_name(ty)? == "System.TimeSpan" => {
                    self.timespan_ticks(value).map(Some)
                }
                _ => Ok(None),
            },
            _ => Err(invalid("expected an object reference or null")),
        }
    }

    fn time_record(&self, value: &Value) -> Result<StructValue> {
        match self.deref(value)? {
            Value::Struct(s)
                if s.ty.is_builtin() && is_time_value(&self.base_type_name(&s.ty)?) =>
            {
                Ok(*s)
            }
            Value::Object(o) => match self.heap.get(o)? {
                ObjectData::Boxed { value, .. } => self.time_record(value),
                _ => Err(invalid("time value is not boxed value storage")),
            },
            _ => Err(invalid("value is not a time record")),
        }
    }
    fn time_get(&self, value: &Value, token: u32) -> Result<i64> {
        let s = self.time_record(value)?;
        match s.fields.get(&field(&s.ty, token)) {
            None => Ok(0),
            Some(Value::I64(n)) => Ok(*n),
            Some(Value::I32(n)) => Ok(i64::from(*n)),
            _ => Err(invalid("malformed time field")),
        }
    }
    pub(crate) fn timespan_ticks(&self, value: &Value) -> Result<i64> {
        let s = self.time_record(value)?;
        if self.base_type_name(&s.ty)? != "System.TimeSpan" {
            return Err(invalid("value is not TimeSpan"));
        }
        self.time_get(value, TICKS)
    }
    pub(crate) fn time_value(&mut self, name: &str, ticks: i64, kind: i32, offset: i32) -> Value {
        let ty = self.builtin_type(name);
        Self::time_value_type(ty, ticks, kind, offset)
    }
    fn time_value_type(ty: TypeHandle, ticks: i64, kind: i32, offset: i32) -> Value {
        let mut s = StructValue::new(ty);
        s.fields.insert(field(&s.ty, TICKS), Value::I64(ticks));
        s.fields.insert(field(&s.ty, KIND), Value::I32(kind));
        s.fields.insert(field(&s.ty, OFFSET), Value::I32(offset));
        Value::Struct(Box::new(s))
    }
    pub(crate) fn time_default(&self, ty: TypeHandle) -> Value {
        Self::time_value_type(ty, 0, 0, 0)
    }
    pub(crate) fn time_invariant_provider(&self, value: &Value) -> Result<bool> {
        self.globalization_is_invariant_culture(&self.deref(value)?)
    }
    fn date_format_request(&mut self,request:format::Request<'_>,allocate:bool)->VmResult<i32>{
        match request {
            format::Request::Write(_,_)|format::Request::Refresh(_)=>Err(invalid("date formatter requires a span destination").into()),
            format::Request::Pattern(_,_)=>Ok(0),
            format::Request::Text(owner,property,index,text)=>{*text=self.globalization_live_date_text(&owner,property,index)?;Ok(0)},
            format::Request::StringLength(count)=>{self.heap.check_string_allocation(count)?;Ok(0)},
            format::Request::Admit(count)=>{
                if allocate{self.heap.check_string_allocation(count)?;}
                self.steps=self.steps.checked_add(count as u64).ok_or_else(||Error::ResourceLimit("date formatting work overflow".into()))?;
                if self.config.max_steps.is_some_and(|n|self.steps>n){return Err(Error::ResourceLimit("date formatting execution budget".into()).into());}
                Ok(0)
            },
            format::Request::Work(count)=>self.date_format_request(format::Request::Admit(count),false),
            format::Request::Temporary(count,utf8)=>{
                self.heap.check_array_allocation_for_type(&TypeHandle::builtin(if utf8{5}else{3}),count,1,&Value::I32(0))?;
                Ok(0)
            },
            format::Request::LocalOffset(ticks, kind) => {
                Ok(self.local_offset_for_wall_prefer(ticks, kind == 3)?)
            },
            format::Request::CurrentLocalOffset => {
                Ok(self.local_offset_for_utc(utc_now()?)?)
            },
            format::Request::Calendar(calendar,name,ticks,kind)=>{
                let time=self.time_value("System.DateTime",ticks,kind.min(2),i32::from(kind==3));
                let value=self.calendar_date_part(&calendar,name,&time)?;
                let invalid_parameter=match name {
                    "GetEra" if !(0..=1).contains(&value)=>Some("era"),
                    "GetMonth" if !(1..=13).contains(&value)=>Some("month"),
                    "GetDayOfWeek" if !(0..=6).contains(&value)=>Some("dayofweek"),
                    _=>None,
                };
                if let Some(parameter)=invalid_parameter{return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException",parameter));}
                Ok(value)
            }
        }
    }
    fn date_format_span_request(&mut self,request:format::Request<'_>,destination:&Value,pattern:&Value)->VmResult<i32>{
        match request {
            format::Request::Pattern(index,unit)=>{
                let address=self.span_element_address(pattern,index as i32)?;
                *unit=self.read_byref(&address)?.as_i32()? as u16;Ok(0)
            },
            format::Request::Write(start,text)=>{
                let values=text.iter().map(|unit|Value::I32(i32::from(*unit))).collect::<Vec<_>>();
                self.span_write_values(destination,start,&values)?;Ok(0)
            },
            format::Request::Refresh(output)=>{
                for (index,unit) in output.iter_mut().enumerate(){
                    let address=self.span_element_address(destination,index as i32)?;
                    *unit=self.read_byref(&address)?.as_i32()? as u16;
                }
                Ok(0)
            },
            other=>self.date_format_request(other,false),
        }
    }
    fn time_format_date(&mut self,ticks:i64,pattern:&[u16],kind:i32,offset:Option<i32>,data:&format::DateFormat)->VmResult<Vec<u16>>{
        let _calendar_root=data.calendar.as_ref().map(|value|self.heap.root(value.as_object()?)).transpose()?;
        let _info_root=data.owner.as_ref().map(|value|self.heap.root(value.as_object()?)).transpose()?;
        self.date_format_request(format::Request::Admit(pattern.len()),false)?;
        format::render(ticks,pattern,kind,offset,data,|request|self.date_format_request(request,true))
    }
    fn time_provider(&self, value: &Value) -> Result<()> {
        if self.time_invariant_provider(value)? {
            Ok(())
        } else {
            Err(Error::Unsupported(
                "time formatting supports only null/invariant providers".into(),
            ))
        }
    }
    fn time_string(&self, value: &Value) -> Result<String> {
        Ok(String::from_utf16_lossy(&self.string_value(value)?))
    }
    pub(crate) fn time_intrinsic_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<(FieldHandle, TypeHandle)>> {
        let n = self.base_type_name(owner)?;
        let value = match (n.as_str(), name) {
            ("System.TimeSpan", "Zero") => self.time_value("System.TimeSpan", 0, 0, 0),
            ("System.TimeSpan", "MinValue") => self.time_value("System.TimeSpan", i64::MIN, 0, 0),
            ("System.TimeSpan", "MaxValue") => self.time_value("System.TimeSpan", i64::MAX, 0, 0),
            ("System.DateTime" | "System.DateTimeOffset", "MinValue") => {
                self.time_value(&n, 0, 0, 0)
            }
            ("System.DateTime" | "System.DateTimeOffset", "MaxValue") => {
                self.time_value(&n, MAX_DATE, 0, 0)
            }
            ("System.DateTime" | "System.DateTimeOffset", "UnixEpoch") => self.time_value(
                &n,
                UNIX_TICKS,
                if n == "System.DateTime" { 1 } else { 0 },
                0,
            ),
            ("System.Threading.Timeout", "InfiniteTimeSpan") => {
                self.time_value("System.TimeSpan", -10_000, 0, 0)
            }
            ("System.Diagnostics.Stopwatch", "Frequency") => Value::I64(1_000_000_000),
            ("System.Diagnostics.Stopwatch", "IsHighResolution") => Value::I32(1),
            _ => return Ok(None),
        };
        let expected = match (n.as_str(), name) {
            ("System.Diagnostics.Stopwatch", "Frequency") => TypeHandle::builtin(10),
            ("System.Diagnostics.Stopwatch", _) => TypeHandle::builtin(2),
            ("System.Threading.Timeout", _) => self.builtin_type("System.TimeSpan"),
            _ => owner.clone(),
        };
        let token = match name {
            "Zero" => 0xfa30_0100,
            "MinValue" => 0xfa30_0101,
            "MaxValue" => 0xfa30_0102,
            "UnixEpoch" => 0xfa30_0103,
            "InfiniteTimeSpan" => 0xfa30_0104,
            "Frequency" => 0xfa30_0105,
            _ => 0xfa30_0106,
        };
        let key = field(owner, token);
        self.statics.entry(key.clone()).or_insert(value);
        Ok(Some((key, expected)))
    }
    pub(crate) fn time_virtual_target(
        &self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(e) = target else {
            return Ok(None);
        };
        let actual_name = self.base_type_name(actual)?;
        if !actual.is_builtin()
            || !(is_time_value(&actual_name) || actual_name == "System.TimeZoneInfo")
            || !e.owner.is_builtin()
            || !e.signature.has_this
        {
            return Ok(None);
        }
        let declared = self.base_type_name(&e.owner)?;
        if !matches!(
            declared.as_str(),
            "System.Object" | "System.ValueType" | "System.IComparable" | "System.IFormattable" | "System.IEquatable`1"
        ) || !matches!(
            e.name.as_str(),
            "ToString" | "GetHashCode" | "Equals" | "CompareTo"
        ) {
            return Ok(None);
        }
        let mut forwarded = e.clone();
        std::sync::Arc::make_mut(&mut forwarded).owner = actual.clone();
        Ok(Some(CallTarget::External(forwarded)))
    }
    pub(crate) fn time_equal(&self, left: &Value, right: &Value) -> Result<Option<bool>> {
        let Ok(a) = self.time_record(left) else {
            return Ok(None);
        };
        let Ok(b) = self.time_record(right) else {
            return Ok(Some(false));
        };
        if a.ty != b.ty {
            return Ok(Some(false));
        }
        Ok(Some(
            self.time_comparison_ticks(left)? == self.time_comparison_ticks(right)?,
        ))
    }
    fn time_comparison_ticks(&self, value: &Value) -> Result<i64> {
        let t = self.time_get(value, TICKS)?;
        let r = self.time_record(value)?;
        if self.base_type_name(&r.ty)? == "System.DateTimeOffset" {
            t.checked_sub(self.time_get(value, OFFSET)? * MINUTE)
                .ok_or_else(|| invalid("invalid offset date"))
        } else {
            Ok(t)
        }
    }
    pub(crate) fn time_hash(&self, value: &Value) -> Result<Option<i32>> {
        if self.time_record(value).is_err() {
            return Ok(None);
        }
        Ok(Some(hash_ticks(self.time_comparison_ticks(value)?)))
    }
    pub(crate) fn time_text(&mut self, value: &Value) -> VmResult<Option<Vec<u16>>> {
        if let Value::Object(object) = value {
            if let ObjectData::Boxed { ty, value } = self.heap.get(*object)? {
                if ty.is_builtin() && ty.generic_args.is_empty() && self.base_type_name(ty)? == "System.DateTimeKind" {
                    let text=match value.as_i32()? {0=>"Unspecified".into(),1=>"Utc".into(),2=>"Local".into(),number=>number.to_string()};
                    return Ok(Some(text.encode_utf16().collect()));
                }
            }
        }
        let Ok(r)=self.time_record(value) else{return Ok(None);};
        let name=self.base_type_name(&r.ty)?;
        let ticks=self.time_get(value,TICKS)?;
        if name=="System.TimeSpan"{return Ok(Some(span_text(ticks,"c")?.encode_utf16().collect()));}
        let mut kind=self.time_get(value,KIND)? as i32;
        if name=="System.DateTime" && kind==2 && self.time_get(value,OFFSET)?!=0 {kind=3;}
        let offset=if name=="System.DateTimeOffset"{Some(self.time_get(value,OFFSET)? as i32)}else{None};
        let data=self.globalization_date_format(&Value::Null)?;
        Ok(Some(self.time_format_date(ticks,&[],kind,offset,&data)?))
    }
    pub(crate) fn resource_invariant_culture(&mut self) -> Result<Value> {
        self.globalization_invariant_culture()
    }
    pub(crate) fn time_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let name = match self.base_type_name(&e.owner) {
            Ok(n) => n,
            Err(x) => return Some(Err(x.into())),
        };
        if self.timespan_parse_interface(e) {
            return Some(self.timespan_text_call(e, args));
        }
        if let Some(offset_type) = self.datetime_parse_interface(e) {
            return Some(self.datetime_parse_call(e, args, offset_type));
        }
        if name == "System.TimeZoneInfo" {
            return Some(zone::call(self, e, args));
        }
        if matches!(name.as_str(),"System.Globalization.Calendar"|"System.Globalization.GregorianCalendar"
            |"System.Globalization.ThaiBuddhistCalendar"|"System.Globalization.KoreanCalendar"
            |"System.Globalization.TaiwanCalendar"|"System.Globalization.JapaneseCalendar") {
            return Some(calendar::call(self,e,args));
        }
        if name=="System.ICloneable" && e.name=="Clone" && e.signature.has_this && args.len()==1 {
            let actual=self.value_type(&args[0]).ok();
            let calendar_type=self.builtin_type("System.Globalization.Calendar");
            if actual.is_some_and(|actual|self.type_assignable(&actual,&calendar_type).unwrap_or(false)) {
                return Some(calendar::call(self,e,args));
            }
        }
        if name == "System.Globalization.CultureInfo"
            && e.name == "get_InvariantCulture"
            && args.is_empty()
        {
            return Some(
                self.resource_invariant_culture()
                    .map(Some)
                    .map_err(Into::into),
            );
        }
        if name == "System.Globalization.CultureInfo" && e.name == "get_Name" && args.len() == 1 {
            return Some((|| {
                if !self.time_invariant_provider(&args[0])? {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::Object(self.string("")?)))
            })());
        }
        if name == "System.Diagnostics.Stopwatch" {
            return Some(self.stopwatch_call(e, args));
        }
        if is_time_value(&name) {
            return Some(self.time_dispatch(e, args, &name));
        }
        if e.signature.has_this
            && !args.is_empty()
            && matches!(
                e.name.as_str(),
                "ToString" | "GetHashCode" | "Equals" | "CompareTo" | "TryFormat"
            )
            && matches!(
                name.as_str(),
                "System.Object"
                    | "System.ValueType"
                    | "System.IComparable"
                    | "System.IComparable`1"
                    | "System.IEquatable`1"
                    | "System.IFormattable"
                    | "System.ISpanFormattable"
                    | "System.IUtf8SpanFormattable"
            )
        {
            if let Ok(r) = self.time_record(&args[0]) {
                let actual = match self.base_type_name(&r.ty) {
                    Ok(n) => n,
                    Err(x) => return Some(Err(x.into())),
                };
                // The generic interfaces over the receiver's own type:
                // IComparable<T>.CompareTo(T) and IEquatable<T>.Equals(T).
                if matches!(name.as_str(), "System.IComparable`1" | "System.IEquatable`1") {
                    if e.owner.generic_args.first() != Some(&r.ty) || args.len() != 2 || e.signature.params.len() != 1 {
                        return None;
                    }
                    return Some((|| {
                        if e.name == "Equals" {
                            return Ok(Some(Value::I32(i32::from(self.time_equal(&args[0], &args[1])?.unwrap_or(false)))));
                        }
                        if e.name != "CompareTo" {
                            return Err(unsupported(e));
                        }
                        let order = if actual == "System.TimeSpan" {
                            self.timespan_ticks(&args[0])?.cmp(&self.timespan_ticks(&args[1])?)
                        } else {
                            self.time_comparison_ticks(&args[0])?.cmp(&self.time_comparison_ticks(&args[1])?)
                        };
                        Ok(Some(Value::I32(order as i32)))
                    })());
                }
                return Some(self.time_dispatch(e, args, &actual));
            }
        }
        None
    }
    fn time_dispatch(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        name: &str,
    ) -> VmResult<Option<Value>> {
        if name == "System.TimeSpan" {
            return self.timespan_call(e, args);
        }
        self.datetime_call(e, args, name == "System.DateTimeOffset")
    }
    fn timespan_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        let n = e.name.as_str();
        if matches!(n, "ToString" | "TryFormat" | "Parse" | "TryParse" | "ParseExact" | "TryParseExact") {
            return self.timespan_text_call(e, args);
        }
        let p = self.external_key(e)?.parameter_types.clone();
        let this = if e.signature.has_this && n != ".ctor" {
            self.timespan_ticks(&args[0])?
        } else {
            0
        };
        let result = match (n, args.len()) {
            (".ctor", _) => {
                let a = &args[1..];
                let ticks = if p == ["System.Int64"] {
                    a[0].as_i64()?
                } else if (3..=6).contains(&a.len()) && p.iter().all(|s| s == "System.Int32") {
                    let v = a
                        .iter()
                        .map(|x| x.as_i32().map(i128::from))
                        .collect::<Result<Vec<_>>>()?;
                    let (d, h, m, s, ms, us) = match v.len() {
                        3 => (0, v[0], v[1], v[2], 0, 0),
                        4 => (v[0], v[1], v[2], v[3], 0, 0),
                        5 => (v[0], v[1], v[2], v[3], v[4], 0),
                        _ => (v[0], v[1], v[2], v[3], v[4], v[5]),
                    };
                    i64::try_from(
                        d * i128::from(DAY)
                            + h * i128::from(HOUR)
                            + m * i128::from(MINUTE)
                            + s * i128::from(SECOND)
                            + ms * 10000
                            + us * 10,
                    )
                    .map_err(|_| range("duration constructor exceeds tick range"))?
                } else {
                    return Err(unsupported(e));
                };
                let value = self.time_value("System.TimeSpan", ticks, 0, 0);
                let Value::ByRef(r) = &args[0] else {
                    return Err(invalid("TimeSpan constructor needs byref").into());
                };
                self.write_byref(r, value)?;
                return Ok(None);
            }
            ("get_Ticks", 1) => Value::I64(this),
            ("get_Days", 1) => Value::I32((this / DAY) as i32),
            ("get_Hours", 1) => Value::I32((this / HOUR % 24) as i32),
            ("get_Minutes", 1) => Value::I32((this / MINUTE % 60) as i32),
            ("get_Seconds", 1) => Value::I32((this / SECOND % 60) as i32),
            ("get_Milliseconds", 1) => Value::I32((this / 10000 % 1000) as i32),
            ("get_Microseconds", 1) => Value::I32((this / 10 % 1000) as i32),
            ("get_Nanoseconds", 1) => Value::I32((this % 10 * 100) as i32),
            ("get_TotalDays", 1) => Value::F64(this as f64 / DAY as f64),
            ("get_TotalHours", 1) => Value::F64(this as f64 / HOUR as f64),
            ("get_TotalMinutes", 1) => Value::F64(this as f64 / MINUTE as f64),
            ("get_TotalSeconds", 1) => Value::F64(this as f64 / SECOND as f64),
            ("get_TotalMilliseconds", 1) => Value::F64(
                (this as f64 / 10000.0).clamp((i64::MIN / 10000) as f64, (i64::MAX / 10000) as f64),
            ),
            ("get_TotalMicroseconds", 1) => Value::F64(this as f64 / 10.0),
            ("get_TotalNanoseconds", 1) => Value::F64(this as f64 * 100.0),
            ("GetHashCode", 1) => Value::I32(hash_ticks(this)),
            ("Equals", 2) => Value::I32(i32::from(
                self.time_equal(&args[0], &args[1])?.unwrap_or(false),
            )),
            ("CompareTo", 2) => {
                if matches!(args[1], Value::Null) {
                    Value::I32(1)
                } else {
                    let other = self.timespan_ticks(&args[1]).map_err(|_| {
                        managed("System.ArgumentException", "comparison requires TimeSpan")
                    })?;
                    Value::I32(this.cmp(&other) as i32)
                }
            }
            ("Compare", 2) => Value::I32(
                self.timespan_ticks(&args[0])?
                    .cmp(&self.timespan_ticks(&args[1])?) as i32,
            ),
            (
                "op_Equality"
                | "op_Inequality"
                | "op_LessThan"
                | "op_GreaterThan"
                | "op_LessThanOrEqual"
                | "op_GreaterThanOrEqual",
                2,
            ) => compare_value(
                n,
                self.timespan_ticks(&args[0])?,
                self.timespan_ticks(&args[1])?,
            ),
            ("Add" | "op_Addition", 2) => self.time_value(
                "System.TimeSpan",
                self.timespan_ticks(&args[0])?
                    .checked_add(self.timespan_ticks(&args[1])?)
                    .ok_or_else(overflow)?,
                0,
                0,
            ),
            ("Subtract" | "op_Subtraction", 2) => self.time_value(
                "System.TimeSpan",
                self.timespan_ticks(&args[0])?
                    .checked_sub(self.timespan_ticks(&args[1])?)
                    .ok_or_else(overflow)?,
                0,
                0,
            ),
            ("Negate" | "op_UnaryNegation", 1) => self.time_value(
                "System.TimeSpan",
                self.timespan_ticks(&args[0])?
                    .checked_neg()
                    .ok_or_else(overflow)?,
                0,
                0,
            ),
            ("op_UnaryPlus", 1) => self.deref(&args[0])?,
            ("Duration", 1) => self.time_value(
                "System.TimeSpan",
                this.checked_abs().ok_or_else(overflow)?,
                0,
                0,
            ),
            ("FromTicks", 1) if p == ["System.Int64"] => {
                self.time_value("System.TimeSpan", args[0].as_i64()?, 0, 0)
            }
            (
                "FromDays" | "FromHours" | "FromMinutes" | "FromSeconds" | "FromMilliseconds"
                | "FromMicroseconds",
                1,
            ) if p == ["System.Double"] => {
                let scale = match n {
                    "FromDays" => DAY,
                    "FromHours" => HOUR,
                    "FromMinutes" => MINUTE,
                    "FromSeconds" => SECOND,
                    "FromMilliseconds" => 10000,
                    _ => 10,
                };
                let Value::F64(v) = args[0] else {
                    return Err(invalid("duration factory requires double").into());
                };
                let ticks = interval(v, scale)?;
                self.time_value("System.TimeSpan", ticks, 0, 0)
            }
            ("Multiply" | "Divide" | "op_Multiply" | "op_Division", 2) => {
                if (n == "op_Division" && p == ["System.TimeSpan", "System.TimeSpan"])
                    || (n == "Divide" && p == ["System.TimeSpan"])
                {
                    Value::F64(
                        self.timespan_ticks(&args[0])? as f64
                            / self.timespan_ticks(&args[1])? as f64,
                    )
                } else {
                    let (t, f) = if matches!(args[0], Value::F64(_)) {
                        (self.timespan_ticks(&args[1])?, args[0].clone())
                    } else {
                        (self.timespan_ticks(&args[0])?, args[1].clone())
                    };
                    let Value::F64(f) = f else {
                        return Err(unsupported(e));
                    };
                    if f.is_nan() {
                        return Err(
                            managed("System.ArgumentException", "factor cannot be NaN").into()
                        );
                    }
                    let value = if matches!(n, "Divide" | "op_Division") {
                        t as f64 / f
                    } else {
                        t as f64 * f
                    };
                    if value.is_nan() {
                        return Err(overflow().into());
                    }
                    let ticks = interval(value.round_ties_even(), 1)?;
                    self.time_value("System.TimeSpan", ticks, 0, 0)
                }
            }
            ("ToString", 1..=3) => {
                let fmt = if args.len() > 1 && !matches!(args[1], Value::Null) {
                    self.time_string(&args[1])?
                } else {
                    "c".into()
                };
                if args.len() == 3 {
                    self.time_provider(&args[2])?;
                }
                let text = span_text(this, &fmt)?;
                Value::Object(self.string(&text)?)
            }
            ("Parse" | "TryParse" | "ParseExact" | "TryParseExact", _) => {
                let trying = n.starts_with("Try");
                let exact = n.ends_with("Exact");
                if p.first().map(String::as_str) != Some("System.String")
                    || (exact && p.get(1).map(String::as_str) != Some("System.String"))
                {
                    return Err(unsupported(e));
                }
                let expected = if exact {
                    if trying {
                        4
                    } else {
                        3
                    }
                } else {
                    if trying {
                        2
                    } else {
                        1
                    }
                };
                if args.len() != expected && args.len() != expected + 1 {
                    return Err(unsupported(e));
                }
                if exact && args.len() == expected + 1 && args[3].as_i32()? != 0 {
                    return Err(Error::Unsupported(
                        "nonzero TimeSpanStyles are not implemented".into(),
                    )
                    .into());
                }
                let provider = if exact {
                    Some(2)
                } else if args.len() == expected + 1 {
                    Some(1)
                } else {
                    None
                };
                if let Some(i) = provider {
                    self.time_provider(&args[i])?;
                }
                let parsed = (|| {
                    if matches!(args[0], Value::Null) {
                        return Err(managed(
                            "System.ArgumentNullException",
                            "duration text is null",
                        ));
                    }
                    let fmt = if exact {
                        if matches!(args[1], Value::Null) {
                            return Err(managed(
                                "System.ArgumentNullException",
                                "duration format is null",
                            ));
                        }
                        Some(self.time_string(&args[1])?)
                    } else {
                        None
                    };
                    parse_span(&self.time_string(&args[0])?, fmt.as_deref())
                })();
                if trying {
                    let Value::ByRef(r) = args.last().unwrap() else {
                        return Err(invalid("TryParse result requires byref").into());
                    };
                    let good = parsed.is_ok();
                    let ticks = match parsed {
                        Ok(t) => t,
                        Err(Error::Unsupported(s)) => return Err(Error::Unsupported(s).into()),
                        Err(_) => 0,
                    };
                    let value = self.time_value("System.TimeSpan", ticks, 0, 0);
                    self.write_byref(r, value)?;
                    Value::I32(i32::from(good))
                } else {
                    self.time_value("System.TimeSpan", parsed?, 0, 0)
                }
            }
            _ => return Err(unsupported(e)),
        };
        Ok(Some(result))
    }
}

fn compare_value(name: &str, a: i64, b: i64) -> Value {
    Value::I32(i32::from(match name {
        "op_Equality" => a == b,
        "op_Inequality" => a != b,
        "op_LessThan" => a < b,
        "op_GreaterThan" => a > b,
        "op_LessThanOrEqual" => a <= b,
        _ => a >= b,
    }))
}

fn clock_ticks(a: &[Value]) -> Result<i64> {
    let h = a[0].as_i32()?;
    let m = a[1].as_i32()?;
    let s = a[2].as_i32()?;
    if !(0..24).contains(&h) || !(0..60).contains(&m) || !(0..60).contains(&s) {
        return Err(range("invalid hour, minute or second"));
    }
    let mut t = i64::from(h) * HOUR + i64::from(m) * MINUTE + i64::from(s) * SECOND;
    for (i, scale) in [(3, 10000), (4, 10)] {
        if let Some(value) = a.get(i) {
            let n = value.as_i32()?;
            if !(0..1000).contains(&n) {
                return Err(range("invalid subsecond component"));
            }
            t += i64::from(n) * scale;
        }
    }
    Ok(t)
}
fn checked_offset(ticks: i64) -> Result<i32> {
    if ticks % MINUTE != 0 {
        return Err(managed(
            "System.ArgumentException",
            "offset must be a whole number of minutes",
        ));
    }
    if !(-14 * HOUR..=14 * HOUR).contains(&ticks) {
        return Err(range("offset must be within fourteen hours"));
    }
    Ok((ticks / MINUTE) as i32)
}
fn offset_text(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let n = minutes.abs();
    format!("{sign}{:02}:{:02}", n / 60, n % 60)
}
// JSON's fixed ASCII date representations also use the shared tokenizer.
fn date_text(ticks:i64, requested:&str, kind:i32, offset:Option<i32>)->Result<String> {
    let text=format::render(ticks,&requested.encode_utf16().collect::<Vec<_>>(),kind,offset,&format::DateFormat::invariant(),|_|Ok(0)).map_err(|trap|match trap{Trap::Error(error)=>error,Trap::Exception(_)=>invalid("invariant JSON date formatting raised a callback")})?;
    String::from_utf16(&text).map_err(|_|invalid("invalid UTF-16 in fixed date representation"))
}

impl Runtime {
    fn date_make(
        &mut self,
        offset_type: bool,
        ticks: i64,
        kind: i32,
        offset: i32,
    ) -> Result<Value> {
        check_date(ticks)?;
        if offset_type {
            check_date(
                ticks
                    .checked_sub(i64::from(offset) * MINUTE)
                    .ok_or_else(|| range("UTC date outside range"))?,
            )?;
        }
        if !(0..=2).contains(&kind) {
            return Err(managed("System.ArgumentException", "invalid DateTimeKind"));
        }
        Ok(self.time_value(
            if offset_type {
                "System.DateTimeOffset"
            } else {
                "System.DateTime"
            },
            ticks,
            kind,
            offset,
        ))
    }
    fn datetime_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        offset_type: bool,
    ) -> VmResult<Option<Value>> {
        let n = e.name.as_str();
        if matches!(n, "Parse" | "TryParse" | "ParseExact" | "TryParseExact") {
            return self.datetime_parse_call(e, args, offset_type);
        }
        if let Some(result) = self.datetime_local_call(e, args, offset_type) {
            return result;
        }
        let p = self.external_key(e)?.parameter_types.clone();
        let calendar_constructor = n == ".ctor" && !offset_type
            && p.iter().any(|part| part == "System.Globalization.Calendar");
        if e.signature.explicit_this || e.signature.generic_arity != 0
            || e.signature.calling_convention != 0 || e.signature.sentinel.is_some()
            || !e.method_args.is_empty() || !e.owner.generic_args.is_empty()
            || args.len() != p.len() + usize::from(e.signature.has_this)
            || n == ".ctor" && (!e.signature.has_this || e.signature.return_type != TypeSig::Void) {
            return Err(unsupported(e));
        }
        if (matches!(n, "ToString" | "TryFormat") || calendar_constructor)
            && (!e.signature.has_this || e.signature.explicit_this || e.signature.generic_arity != 0
                || e.signature.calling_convention != 0 || e.signature.sentinel.is_some()
                || !e.method_args.is_empty() || !e.owner.generic_args.is_empty()
                || args.len() != p.len() + 1
                || !self.linq_signature_type_kind(e, &e.signature.return_type, 0)
                || !e.signature.params.iter().all(|sig| self.linq_signature_type_kind(e, sig, 0))) {
            return Err(unsupported(e));
        }
        let receiver = e.signature.has_this && n != ".ctor";
        let t = if receiver {
            self.time_get(&args[0], TICKS)?
        } else {
            0
        };
        let k = if receiver {
            self.time_get(&args[0], KIND)? as i32
        } else {
            0
        };
        let off = if receiver {
            self.time_get(&args[0], OFFSET)? as i32
        } else {
            0
        };
        let result = match (n, args.len()) {
            (".ctor", _) => {
                let a = &args[1..];
                if calendar_constructor {
                    let has_kind=p.last().map(String::as_str)==Some("System.DateTimeKind");
                    let calendar_index=p.len()-1-usize::from(has_kind);
                    if !e.signature.has_this||e.signature.return_type!=TypeSig::Void
                        || !matches!(calendar_index,3|6|7|8)
                        || has_kind&&calendar_index<7
                        || p[calendar_index]!="System.Globalization.Calendar"
                        || !p[..calendar_index].iter().all(|part|part=="System.Int32") {
                        return Err(unsupported(e));
                    }
                    let Value::ByRef(receiver) = &args[0] else {
                        return Err(invalid("date constructor requires byref").into());
                    };
                    let calendar=&a[calendar_index];
                    if matches!(calendar,Value::Null){return Err(self.completion_parameter_error("System.ArgumentNullException","calendar"));}
                    let kind=if has_kind {a.last().unwrap().as_i32()?}else{0};
                    if has_kind {
                        if !(0..=999).contains(&a[6].as_i32()?){return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException","millisecond"));}
                        if !(0..=2).contains(&kind){return Err(self.completion_parameter_error("System.ArgumentException","kind"));}
                    }
                    let mut components=vec![Value::I32(0);8];
                    components[..calendar_index.min(7)].clone_from_slice(&a[..calendar_index.min(7)]);
                    let result=self.calendar_to_datetime(calendar,&components)?;
                    let mut ticks=self.time_get(&result,TICKS)?;
                    if calendar_index==8 {
                        let microsecond=a[7].as_i32()?;
                        if !(0..=999).contains(&microsecond){return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException","microsecond"));}
                        ticks=ticks.checked_add(i64::from(microsecond)*10).ok_or_else(||range("date constructor exceeds tick range"))?;
                    }
                    let value=self.date_make(false,ticks,kind,0)?;
                    self.write_byref(receiver,value)?;
                    return Ok(None);
                }
                let (mut kind, mut offset) = (0, 0);
                let mut end = a.len();
                if offset_type {
                    if p.last().map(String::as_str) == Some("System.TimeSpan") {
                        offset = checked_offset(self.timespan_ticks(a.last().unwrap())?)?;
                        end -= 1;
                    } else if p == ["System.DateTime"] {
                        let dk = self.time_get(&a[0], KIND)?;
                        if dk != 1 {
                            let ticks = self.time_get(&a[0], TICKS)?;
                            offset = self.local_offset_for_wall_prefer(ticks,
                                dk == 2 && self.time_get(&a[0], OFFSET)? != 0)?;
                        }
                    } else {
                        return Err(unsupported(e));
                    }
                } else if p.last().map(String::as_str) == Some("System.DateTimeKind") {
                    kind = a.last().unwrap().as_i32()?;
                    end -= 1;
                    // Component overloads validate kind before Gregorian
                    // components; the ticks overload validates ticks first.
                    if p.first().map(String::as_str) != Some("System.Int64")
                        && !(0..=2).contains(&kind)
                    {
                        return Err(
                            managed("System.ArgumentException", "invalid DateTimeKind").into()
                        );
                    }
                }
                let ticks = if end == 1 && p[0] == "System.Int64" {
                    a[0].as_i64()?
                } else if end == 1 && p[0] == "System.DateTime" {
                    if self.time_record(&a[0])?.ty != self.builtin_type("System.DateTime") {
                        return Err(invalid("DateTimeOffset constructor requires an actual DateTime value").into());
                    }
                    let dk = self.time_get(&a[0], KIND)?;
                    if dk == 1 && offset != 0 {
                        return Err(managed(
                            "System.ArgumentException",
                            "UTC DateTime requires zero offset",
                        )
                        .into());
                    }
                    if dk == 2 && offset != self.local_offset_for_wall_prefer(
                        self.time_get(&a[0], TICKS)?, self.time_get(&a[0], OFFSET)? != 0)? {
                        return Err(self.completion_parameter_error("System.ArgumentException", "offset"));
                    }
                    self.time_get(&a[0], TICKS)?
                } else if matches!(end, 3 | 6 | 7 | 8)
                    && p[..end].iter().all(|n| n == "System.Int32")
                {
                    date_ticks(a[0].as_i32()?, a[1].as_i32()?, a[2].as_i32()?)?
                        + if end > 3 { clock_ticks(&a[3..end])? } else { 0 }
                } else {
                    return Err(unsupported(e));
                };
                let value = self.date_make(offset_type, ticks, kind, offset)?;
                let Value::ByRef(r) = &args[0] else {
                    return Err(invalid("date constructor requires byref").into());
                };
                self.write_byref(r, value)?;
                return Ok(None);
            }
            ("get_UtcNow", 0) => {
                self.date_make(offset_type, utc_now()?, if offset_type { 0 } else { 1 }, 0)?
            }
            ("get_Ticks", 1) => Value::I64(t),
            ("get_UtcTicks", 1) if offset_type => Value::I64(t - i64::from(off) * MINUTE),
            ("get_Kind", 1) if !offset_type => Value::I32(k),
            ("get_Offset", 1) if offset_type => {
                self.time_value("System.TimeSpan", i64::from(off) * MINUTE, 0, 0)
            }
            ("get_Year", 1) => Value::I32(date_parts(t)?.0),
            ("get_Month", 1) => Value::I32(date_parts(t)?.1),
            ("get_Day", 1) => Value::I32(date_parts(t)?.2),
            ("get_DayOfYear", 1) => {
                Value::I32((t / DAY - days_before_year(date_parts(t)?.0) + 1) as i32)
            }
            ("get_DayOfWeek", 1) => Value::I32(((t / DAY + 1) % 7) as i32),
            ("get_Hour", 1) => Value::I32((t / HOUR % 24) as i32),
            ("get_Minute", 1) => Value::I32((t / MINUTE % 60) as i32),
            ("get_Second", 1) => Value::I32((t / SECOND % 60) as i32),
            ("get_Millisecond", 1) => Value::I32((t / 10000 % 1000) as i32),
            ("get_Microsecond", 1) => Value::I32((t / 10 % 1000) as i32),
            ("get_Nanosecond", 1) => Value::I32((t % 10 * 100) as i32),
            ("get_TimeOfDay", 1) => self.time_value("System.TimeSpan", t % DAY, 0, 0),
            ("get_Date", 1) => {
                self.date_make(false, t - t % DAY, if offset_type { 0 } else { k },
                    if offset_type { 0 } else { off })?
            }
            ("get_DateTime", 1) if offset_type => self.date_make(false, t, 0, 0)?,
            ("get_UtcDateTime", 1) if offset_type => {
                self.date_make(false, t - i64::from(off) * MINUTE, 1, 0)?
            }
            ("SpecifyKind", 2) if !offset_type => {
                self.date_make(false, self.time_get(&args[0], TICKS)?, args[1].as_i32()?, 0)?
            }
            ("IsLeapYear", 1) if !offset_type => {
                let y = args[0].as_i32()?;
                month_days(y, 1)?;
                Value::I32(i32::from(leap(y)))
            }
            ("DaysInMonth", 2) if !offset_type => {
                Value::I32(month_days(args[0].as_i32()?, args[1].as_i32()?)?)
            }
            ("GetHashCode", 1) => Value::I32(hash_ticks(self.time_comparison_ticks(&args[0])?)),
            ("Equals", 2) => Value::I32(i32::from(
                self.time_equal(&args[0], &args[1])?.unwrap_or(false),
            )),
            ("EqualsExact", 2) if offset_type => Value::I32(i32::from(
                t == self.time_get(&args[1], TICKS)?
                    && i64::from(off) == self.time_get(&args[1], OFFSET)?,
            )),
            ("CompareTo", 2) => {
                if matches!(args[1], Value::Null) {
                    Value::I32(1)
                } else {
                    if self.time_record(&args[0])?.ty
                        != self
                            .time_record(&args[1])
                            .map_err(|_| {
                                managed("System.ArgumentException", "date comparison type mismatch")
                            })?
                            .ty
                    {
                        return Err(managed(
                            "System.ArgumentException",
                            "date comparison type mismatch",
                        )
                        .into());
                    }
                    Value::I32(
                        self.time_comparison_ticks(&args[0])?
                            .cmp(&self.time_comparison_ticks(&args[1])?)
                            as i32,
                    )
                }
            }
            ("Compare", 2) => Value::I32(
                self.time_comparison_ticks(&args[0])?
                    .cmp(&self.time_comparison_ticks(&args[1])?) as i32,
            ),
            (
                "op_Equality"
                | "op_Inequality"
                | "op_LessThan"
                | "op_GreaterThan"
                | "op_LessThanOrEqual"
                | "op_GreaterThanOrEqual",
                2,
            ) => compare_value(
                n,
                self.time_comparison_ticks(&args[0])?,
                self.time_comparison_ticks(&args[1])?,
            ),
            ("AddTicks", 2) => self.date_make(
                offset_type,
                t.checked_add(args[1].as_i64()?)
                    .ok_or_else(|| range("date addition overflow"))?,
                k,
                off,
            )?,
            ("Add" | "op_Addition", 2) => {
                let base = self.time_get(&args[0], TICKS)?;
                let kind = self.time_get(&args[0], KIND)? as i32;
                let offset = self.time_get(&args[0], OFFSET)? as i32;
                self.date_make(
                    offset_type,
                    base.checked_add(self.timespan_ticks(&args[1])?)
                        .ok_or_else(|| range("date addition overflow"))?,
                    kind,
                    offset,
                )?
            }
            ("Subtract" | "op_Subtraction", 2) => {
                if p.last().map(String::as_str) == Some("System.TimeSpan") {
                    let base = self.time_get(&args[0], TICKS)?;
                    self.date_make(
                        offset_type,
                        base.checked_sub(self.timespan_ticks(&args[1])?)
                            .ok_or_else(|| range("date subtraction overflow"))?,
                        self.time_get(&args[0], KIND)? as i32,
                        self.time_get(&args[0], OFFSET)? as i32,
                    )?
                } else {
                    self.time_value(
                        "System.TimeSpan",
                        self.time_comparison_ticks(&args[0])?
                            - self.time_comparison_ticks(&args[1])?,
                        0,
                        0,
                    )
                }
            }
            (
                "AddDays" | "AddHours" | "AddMinutes" | "AddSeconds" | "AddMilliseconds"
                | "AddMicroseconds",
                2,
            ) if p == ["System.Double"] => {
                let Value::F64(v) = args[1] else {
                    return Err(invalid("date addition requires double").into());
                };
                let scale = match n {
                    "AddDays" => DAY,
                    "AddHours" => HOUR,
                    "AddMinutes" => MINUTE,
                    "AddSeconds" => SECOND,
                    "AddMilliseconds" => 10000,
                    _ => 10,
                };
                if !v.is_finite() || v.abs() > (MAX_DATE / scale) as f64 {
                    return Err(range("date addition outside range").into());
                }
                let whole = v.trunc();
                let delta = (whole as i64)
                    .checked_mul(scale)
                    .and_then(|n| n.checked_add(((v - whole) * scale as f64) as i64))
                    .ok_or_else(|| range("date addition overflow"))?;
                self.date_make(
                    offset_type,
                    t.checked_add(delta)
                        .ok_or_else(|| range("date addition overflow"))?,
                    k,
                    off,
                )?
            }
            ("AddMonths" | "AddYears", 2) => {
                let v = args[1].as_i32()?;
                let months = if n == "AddYears" {
                    if !(-10000..=10000).contains(&v) {
                        return Err(range("years outside range").into());
                    }
                    v * 12
                } else {
                    if !(-120000..=120000).contains(&v) {
                        return Err(range("months outside range").into());
                    }
                    v
                };
                let (y, m, d) = date_parts(t)?;
                let index = (y - 1) * 12 + m - 1 + months;
                if !(0..9999 * 12).contains(&index) {
                    return Err(range("result year outside range").into());
                }
                let ny = index / 12 + 1;
                let nm = index % 12 + 1;
                let nd = d.min(month_days(ny, nm)?);
                self.date_make(offset_type, date_ticks(ny, nm, nd)? + t % DAY, k, off)?
            }
            ("ToOffset", 2) if offset_type => {
                let offset = checked_offset(self.timespan_ticks(&args[1])?)?;
                let utc = t - i64::from(off) * MINUTE;
                self.date_make(true, utc + i64::from(offset) * MINUTE, 0, offset)?
            }
            ("ToUnixTimeSeconds" | "ToUnixTimeMilliseconds", 1) if offset_type => {
                let scale = if n == "ToUnixTimeSeconds" {
                    SECOND
                } else {
                    10000
                };
                Value::I64((t - i64::from(off) * MINUTE).div_euclid(scale) - UNIX_TICKS / scale)
            }
            ("FromUnixTimeSeconds" | "FromUnixTimeMilliseconds", 1) if offset_type => {
                let scale = if n == "FromUnixTimeSeconds" {
                    SECOND
                } else {
                    10000
                };
                let ticks = args[0]
                    .as_i64()?
                    .checked_mul(scale)
                    .and_then(|n| n.checked_add(UNIX_TICKS))
                    .ok_or_else(|| range("Unix timestamp outside range"))?;
                self.date_make(true, ticks, 0, 0)?
            }
            ("TryFormat", 5) => {
                if !e.signature.has_this || e.signature.return_type != TypeSig::Bool
                    || !(p==["System.Span`1[System.Char]","System.Int32&","System.ReadOnlySpan`1[System.Char]","System.IFormatProvider"]
                        || p==["System.Span`1[System.Byte]","System.Int32&","System.ReadOnlySpan`1[System.Char]","System.IFormatProvider"])
                    || e.signature.generic_arity!=0 || !e.method_args.is_empty()
                    || !e.signature.params.iter().all(|sig|self.linq_signature_type_kind(e,sig,0)) {return Err(unsupported(e));}
                let mut fmt=self.span_char_text(&args[3])?;
                let data=if fmt.len()==1&&matches!(fmt[0],111|79|114|82|115|117){format::DateFormat::invariant()}else{self.globalization_date_format(&args[4])?};
                // GetFormat may mutate the array behind ReadOnlySpan<char>.
                fmt=self.span_char_text(&args[3])?;
                let (_,_,_,length)=self.span_parts(&args[1])?;
                let Value::ByRef(output)=&args[2] else{return Err(invalid("DateTime.TryFormat charsWritten requires byref").into());};
                self.steps=self.steps.checked_add(fmt.len() as u64).ok_or_else(||Error::ResourceLimit("date format work overflow".into()))?;
                if self.config.max_steps.is_some_and(|n|self.steps>n){return Err(Error::ResourceLimit("date format execution budget".into()).into());}
                let _calendar_root=data.calendar.as_ref().map(|value|self.heap.root(value.as_object()?)).transpose()?;
        let _info_root=data.owner.as_ref().map(|value|self.heap.root(value.as_object()?)).transpose()?;
                let format_kind=if !offset_type&&k==2&&off!=0{3}else{k};
                let (_,result)=format::try_render(t,&fmt,format_kind,if offset_type{Some(off)}else{None},&data,length as usize,p[0].contains("Byte"),|request|self.date_format_span_request(request,&args[1],&args[3]));
                let written=match result{Ok(value)=>value,Err(format::FormatFailure::Runtime(error))=>return Err(error.into()),Err(format::FormatFailure::Callback(error))=>return Err(error),Err(format::FormatFailure::InvalidChar)=>return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException","ch"))};
                self.write_byref(output,Value::I32(written.unwrap_or(0) as i32))?;
                Value::I32(i32::from(written.is_some()))
            }
            ("ToString", 1..=3) => {
                if !e.signature.has_this || !matches!(p.as_slice(), [] | [_] | [_, _])
                    || !(p.is_empty() || p == ["System.String"] || p == ["System.IFormatProvider"] || p == ["System.String", "System.IFormatProvider"])
                    || self.resolve_sig(e.assembly, &e.signature.return_type, &e.owner.generic_args, &e.method_args)? != TypeHandle::builtin(14) {
                    return Err(unsupported(e));
                }
                let fmt = if p.first().map(String::as_str) == Some("System.String") && !matches!(args[1], Value::Null) {
                    self.string_value(&args[1])?
                } else { vec![] };
                let provider = if p.last().map(String::as_str) == Some("System.IFormatProvider") { args.last().unwrap() } else { &Value::Null };
                let data = if fmt.len()==1 && matches!(fmt[0], 111 | 79 | 114 | 82 | 115 | 117) {
                    format::DateFormat::invariant()
                } else { self.globalization_date_format(provider)? };
                let format_kind=if !offset_type&&k==2&&off!=0{3}else{k};
                let text = self.time_format_date(t, &fmt, format_kind, if offset_type {Some(off)} else {None}, &data)?;
                Value::Object(self.string_utf16(text)?)
            }
            ("ToLongDateString" | "ToShortDateString" | "ToLongTimeString" | "ToShortTimeString", 1) if !offset_type && p.is_empty() && e.signature.has_this => {
                let data=self.globalization_date_format(&Value::Null)?;
                let format = match n { "ToLongDateString" => b'D', "ToShortDateString" => b'd', "ToLongTimeString" => b'T', _ => b't' };
                let format_kind=if k==2&&off!=0{3}else{k};
                let text=self.time_format_date(t,&[format as u16],format_kind,None,&data)?;
                Value::Object(self.string_utf16(text)?)
            }
            _ => return Err(unsupported(e)),
        };
        Ok(Some(result))
    }
    fn stopwatch_get(&self, object: ObjectRef, token: u32) -> Result<i64> {
        let ObjectData::Instance { ty, fields } = self.heap.get(object)? else {
            return Err(invalid("Stopwatch storage is not an object"));
        };
        match fields.get(&field(ty, token)) {
            None => Ok(0),
            Some(Value::I64(n)) => Ok(*n),
            Some(Value::I32(n)) => Ok(i64::from(*n)),
            _ => Err(invalid("Stopwatch state is invalid")),
        }
    }
    fn stopwatch_set(&mut self, object: ObjectRef, token: u32, value: i64) -> Result<()> {
        let ObjectData::Instance { ty, fields } = self.heap.get_mut(object)? else {
            return Err(invalid("Stopwatch storage is not an object"));
        };
        fields.insert(field(ty, token), Value::I64(value));
        Ok(())
    }
    fn stopwatch_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        let n = e.name.as_str();
        if n == "GetTimestamp" && args.is_empty() {
            return Ok(Some(Value::I64(timestamp()?)));
        }
        if n == "GetElapsedTime" && matches!(args.len(), 1 | 2) {
            let end = if args.len() == 1 {
                timestamp()?
            } else {
                args[1].as_i64()?
            };
            let delta = end.wrapping_sub(args[0].as_i64()?);
            return Ok(Some(self.time_value(
                "System.TimeSpan",
                (delta as f64 * 0.01) as i64,
                0,
                0,
            )));
        }
        if n == "StartNew" && args.is_empty() {
            let o = self.new_object(&e.owner)?;
            self.stopwatch_set(o, START, timestamp()?)?;
            self.stopwatch_set(o, RUNNING, 1)?;
            return Ok(Some(Value::Object(o)));
        }
        if args.len() != 1 || !e.signature.has_this {
            return Err(unsupported(e));
        }
        let o = args[0].as_object()?;
        let running = self.stopwatch_get(o, RUNNING)? != 0;
        let elapsed = self.stopwatch_get(o, TICKS)?;
        let value = match n {
            ".ctor" | "Reset" => {
                self.stopwatch_set(o, TICKS, 0)?;
                self.stopwatch_set(o, START, 0)?;
                self.stopwatch_set(o, RUNNING, 0)?;
                None
            }
            "Start" => {
                if !running {
                    self.stopwatch_set(o, START, timestamp()?)?;
                    self.stopwatch_set(o, RUNNING, 1)?;
                }
                None
            }
            "Stop" => {
                if running {
                    let delta = timestamp()?.saturating_sub(self.stopwatch_get(o, START)?);
                    self.stopwatch_set(o, TICKS, elapsed.saturating_add(delta))?;
                    self.stopwatch_set(o, RUNNING, 0)?;
                }
                None
            }
            "Restart" => {
                self.stopwatch_set(o, TICKS, 0)?;
                self.stopwatch_set(o, START, timestamp()?)?;
                self.stopwatch_set(o, RUNNING, 1)?;
                None
            }
            "get_IsRunning" => Some(Value::I32(i32::from(running))),
            "get_ElapsedTicks" | "get_ElapsedMilliseconds" | "get_Elapsed" => {
                let total = elapsed.saturating_add(if running {
                    timestamp()?.saturating_sub(self.stopwatch_get(o, START)?)
                } else {
                    0
                });
                Some(match n {
                    "get_ElapsedTicks" => Value::I64(total),
                    "get_ElapsedMilliseconds" => Value::I64(((total as f64 * 0.01) as i64) / 10000),
                    _ => self.time_value("System.TimeSpan", (total as f64 * 0.01) as i64, 0, 0),
                })
            }
            _ => return Err(unsupported(e)),
        };
        Ok(value)
    }
}
