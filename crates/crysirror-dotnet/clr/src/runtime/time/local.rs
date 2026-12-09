//! Local-time conversions keep the daylight occurrence of an ambiguous wall
//! time in DateTime's otherwise unused OFFSET bookkeeping field. The public
//! Kind remains Local, and comparison/hash continue to use the wall ticks.
use super::*;
#[cfg(test)]
mod tests;

impl Runtime {
    pub(super) fn datetime_local_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        offset_type: bool,
    ) -> Option<VmResult<Option<Value>>> {
        if !matches!(e.name.as_str(), "get_Now" | "get_Today" | "ToLocalTime"
            | "ToUniversalTime" | "get_LocalDateTime" | "ToBinary" | "FromBinary"
            | "ToFileTime" | "ToFileTimeUtc" | "FromFileTime" | "FromFileTimeUtc"
            | "op_Implicit" | "IsDaylightSavingTime") {
            return None;
        }
        Some(self.datetime_local_dispatch(e, args, offset_type))
    }

    fn datetime_local_dispatch(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        offset_type: bool,
    ) -> VmResult<Option<Value>> {
        let n = e.name.as_str();
        let p = self.external_key(e)?.parameter_types.clone();
        let returned = self.resolve_sig(e.assembly, &e.signature.return_type,
            &e.owner.generic_args, &e.method_args)?;
        let returned = self.type_name(&returned)?;
        let own_type = if offset_type { "System.DateTimeOffset" } else { "System.DateTime" };
        let static_call = matches!(n, "get_Now" | "get_Today" | "FromBinary"
            | "FromFileTime" | "FromFileTimeUtc" | "op_Implicit");
        let (expected_parameters, expected_return): (&[&str], &str) = match n {
            "get_Now" => (&[], own_type),
            "get_Today" if !offset_type => (&[], "System.DateTime"),
            "ToLocalTime" | "ToUniversalTime" => (&[], own_type),
            "get_LocalDateTime" if offset_type => (&[], "System.DateTime"),
            "ToBinary" if !offset_type => (&[], "System.Int64"),
            "FromBinary" if !offset_type => (&["System.Int64"], "System.DateTime"),
            "ToFileTime" => (&[], "System.Int64"),
            "ToFileTimeUtc" if !offset_type => (&[], "System.Int64"),
            "FromFileTime" => (&["System.Int64"], own_type),
            "FromFileTimeUtc" if !offset_type => (&["System.Int64"], "System.DateTime"),
            "op_Implicit" if offset_type => (&["System.DateTime"], own_type),
            "IsDaylightSavingTime" if !offset_type => (&[], "System.Boolean"),
            _ => return Err(unsupported(e)),
        };
        if e.signature.has_this == static_call || e.signature.explicit_this
            || e.signature.generic_arity != 0 || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some() || !e.method_args.is_empty()
            || !e.owner.generic_args.is_empty() || p != expected_parameters
            || returned != expected_return || args.len() != p.len() + usize::from(!static_call)
            || !self.linq_signature_type_kind(e, &e.signature.return_type, 0)
            || !e.signature.params.iter().all(|sig| self.linq_signature_type_kind(e, sig, 0)) {
            return Err(unsupported(e));
        }
        if !static_call || n == "op_Implicit" {
            let actual = self.time_record(&args[0])?;
            let expected = self.builtin_type(if n == "op_Implicit" { "System.DateTime" } else { own_type });
            if actual.ty != expected {
                return Err(invalid("date conversion receiver or source has the wrong value type").into());
            }
        }
        let (ticks, kind, offset) = if static_call {
            (0, 0, 0)
        } else {
            (self.time_get(&args[0], TICKS)?, self.time_get(&args[0], KIND)? as i32,
                self.time_get(&args[0], OFFSET)? as i32)
        };
        let result = match n {
            "IsDaylightSavingTime" => Value::I32(i32::from(kind != 1
                && self.local_is_daylight(ticks, kind == 2 && offset != 0)?)),
            "get_Now" | "get_Today" => {
                let (mut wall, minutes, ambiguous) = self.local_from_utc(utc_now()?)?;
                if n == "get_Today" { wall -= wall % DAY; }
                self.date_make(offset_type, wall, if offset_type { 0 } else { 2 },
                    if offset_type { minutes } else { i32::from(ambiguous) })?
            }
            "ToUniversalTime" => {
                let utc = if offset_type {
                    ticks - i64::from(offset) * MINUTE
                } else if kind == 1 {
                    ticks
                } else {
                    let minutes = self.local_offset_for_wall_prefer(ticks, kind == 2 && offset != 0)?;
                    (ticks - i64::from(minutes) * MINUTE).clamp(0, MAX_DATE)
                };
                self.date_make(offset_type, utc, if offset_type { 0 } else { 1 }, 0)?
            }
            "ToLocalTime" | "get_LocalDateTime" => {
                if !offset_type && kind == 2 {
                    self.date_make(false, ticks, kind, offset)?
                } else {
                    let utc = ticks - if offset_type { i64::from(offset) * MINUTE } else { 0 };
                    let (wall, minutes, ambiguous) = self.local_from_utc(utc)?;
                    let result_offset = offset_type && n != "get_LocalDateTime";
                    self.date_make(result_offset, wall, if result_offset { 0 } else { 2 },
                        if result_offset { minutes } else { i32::from(ambiguous) })?
                }
            }
            "op_Implicit" => {
                let wall = self.time_get(&args[0], TICKS)?;
                let kind = self.time_get(&args[0], KIND)?;
                let minutes = if kind == 1 { 0 } else {
                    self.local_offset_for_wall_prefer(wall,
                        kind == 2 && self.time_get(&args[0], OFFSET)? != 0)?
                };
                self.date_make(true, wall, 0, minutes)?
            }
            "ToFileTime" | "ToFileTimeUtc" => {
                let utc = if offset_type {
                    ticks - i64::from(offset) * MINUTE
                } else if kind == 1 || n == "ToFileTimeUtc" && kind == 0 {
                    ticks
                } else {
                    let minutes = self.local_offset_for_wall_prefer(ticks, kind == 2 && offset != 0)?;
                    (ticks - i64::from(minutes) * MINUTE).clamp(0, MAX_DATE)
                };
                let file_ticks = utc - FILE_TICKS;
                if file_ticks < 0 { return Err(range("date precedes file-time epoch").into()); }
                Value::I64(file_ticks)
            }
            "FromFileTime" | "FromFileTimeUtc" => {
                let file_ticks = args[0].as_i64()?;
                if !(0..=MAX_DATE-FILE_TICKS).contains(&file_ticks) {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "fileTime"));
                }
                let utc = file_ticks + FILE_TICKS;
                if n == "FromFileTimeUtc" {
                    self.date_make(false, utc, 1, 0)?
                } else {
                    let (wall, minutes, ambiguous) = self.local_from_utc(utc)?;
                    self.date_make(offset_type, wall, if offset_type { 0 } else { 2 },
                        if offset_type { minutes } else { i32::from(ambiguous) })?
                }
            }
            "ToBinary" => {
                if kind == 2 {
                    let minutes = self.local_offset_for_wall_prefer(ticks, offset != 0)?;
                    let mut stored = ticks - i64::from(minutes) * MINUTE;
                    if stored < 0 { stored += 1_i64 << 62; }
                    Value::I64((stored as u64 | 0x8000_0000_0000_0000) as i64)
                } else {
                    Value::I64(ticks | (i64::from(kind) << 62))
                }
            }
            "FromBinary" => {
                let bits = args[0].as_i64()? as u64;
                let mut stored = (bits & 0x3fff_ffff_ffff_ffff) as i64;
                if bits & 0x8000_0000_0000_0000 == 0 {
                    if stored > MAX_DATE {
                        return Err(self.completion_parameter_error("System.ArgumentException", "dateData"));
                    }
                    self.date_make(false, stored, (bits >> 62) as i32, 0)?
                } else {
                    if stored > (1_i64 << 62) - DAY { stored -= 1_i64 << 62; }
                    let (minutes, ambiguous) = if stored < 0 {
                        (self.local_offset_for_wall(0)?, false)
                    } else if stored > MAX_DATE {
                        (self.local_offset_for_wall(MAX_DATE)?, false)
                    } else {
                        let (_, minutes, ambiguous) = self.local_from_utc(stored)?;
                        (minutes, ambiguous)
                    };
                    let mut wall = stored + i64::from(minutes) * MINUTE;
                    if wall < 0 { wall += DAY; }
                    if !(0..=MAX_DATE).contains(&wall) {
                        return Err(self.completion_parameter_error("System.ArgumentException", "dateData"));
                    }
                    self.date_make(false, wall, 2, i32::from(ambiguous))?
                }
            }
            _ => unreachable!(),
        };
        Ok(Some(result))
    }
}
