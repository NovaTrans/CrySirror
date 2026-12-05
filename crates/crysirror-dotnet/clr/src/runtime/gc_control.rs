//! Executable GC controls for the non-generational, non-moving collector.
//! Validation follows the fixed .NET 8 public contracts; allocation sizes,
//! collection counts and pause durations come from this heap itself.
use super::*;
mod metadata;
mod enum_records;
#[cfg(test)]
mod tests;

const GC: &str = "System.GC";
const SETTINGS: &str = "System.Runtime.GCSettings";
const MODE: &str = "System.GCCollectionMode";
const STATUS: &str = "System.GCNotificationStatus";
const I32: &str = "System.Int32";
const I64: &str = "System.Int64";
const BOOL: &str = "System.Boolean";
const VOID: &str = "System.Void";

pub(super) fn is_enum(name: &str) -> bool {
    matches!(name, MODE | STATUS | "System.GCKind" | "System.Runtime.GCLatencyMode"
        | "System.Runtime.GCLargeObjectHeapCompactionMode")
}

pub(super) fn is_value_type(name: &str) -> bool {
    is_enum(name) || name == "System.GCMemoryInfo"
}

pub(super) fn enum_entries(name: &str) -> Option<(bool, u32, &'static [(&'static str, u64)])> {
    enum_records::entries(name)
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("GC member signature {} {:?}", e.name, e.signature)).into()
}
fn profile(feature: &str) -> Trap {
    managed("System.PlatformNotSupportedException", &format!(
        "The non-generational, non-moving collector does not implement {feature}."
    )).into()
}
fn invalid_region(message: &str) -> Trap {
    managed("System.InvalidOperationException", message).into()
}

/// Young objects that make an automatic (minor) collection due.
const YOUNG_COLLECTION_OBJECTS: usize = 1 << 16;
/// Old-generation payload at which a full collection becomes due at the
/// earliest (then twice the payload after the last full collection).
const FULL_COLLECTION_BYTES: u64 = 256 << 20;

impl Runtime {
    fn gc_control_shape(&mut self, e: &ExternalMethod, args: &[Value], parameters: &[&str], result: &str) -> bool {
        if !e.owner.is_builtin() || !e.owner.generic_args.is_empty() { return false; }
        let parameters = parameters.iter().map(|name| self.builtin_type(name)).collect::<Vec<_>>();
        let result = self.builtin_type(result);
        self.async_signature_shape(e, args, false, 0, &parameters, &result)
    }

    fn gc_argument_error(&mut self, ty: &str, parameter: &str, message: &str) -> Trap {
        let result = (|| {
            let ty = self.builtin_type(ty);
            let name = self.string(parameter)?;
            let message = self.string(message)?;
            let mut fields = HashMap::default();
            fields.try_reserve(3).map_err(|e| Error::ResourceLimit(e.to_string()))?;
            fields.insert(FieldHandle::new(usize::MAX, 0xff00_0021, ty.clone()), Value::Object(message));
            fields.insert(FieldHandle::new(usize::MAX, 0xff00_0024, ty.clone()), Value::Object(name));
            fields.insert(FieldHandle::new(usize::MAX, 0xff00_0026, ty.clone()), Value::I32(1));
            self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })
        })();
        match result { Ok(o) => Trap::Exception(o), Err(e) => e.into() }
    }

    fn gc_range(&mut self, parameter: &str) -> Trap {
        self.gc_argument_error("System.ArgumentOutOfRangeException", parameter, "Specified argument was out of the range of valid values.")
    }

    fn gc_accounting_work(&mut self) -> Result<()> {
        let work = (self.heap.stats().slots as u64).checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("GC accounting work counter overflow".into()))?;
        self.steps = self.steps.checked_add(work)
            .ok_or_else(|| Error::ResourceLimit("GC accounting work counter overflow".into()))?;
        if self.config.max_steps.is_some_and(|n| self.steps > n) {
            return Err(Error::ResourceLimit("GC accounting work budget exhausted".into()));
        }
        Ok(())
    }

    pub(crate) fn gc_native_usage_with_reserve(&self, native: usize) -> Result<usize> {
        native.checked_add(self.heap.gc_control_stats().no_gc_reserved_bytes)
            .ok_or_else(|| Error::ResourceLimit("native bytes with GC reservation overflow".into()))
    }

    fn gc_reservation_fits_native_policy(&self, bytes: u64) -> bool {
        let Some(charge) = Heap::no_gc_reservation_charge(bytes) else { return false };
        let limits = self.resource_limits();
        let Some(total) = self.native_memory.usage().0.checked_add(charge) else { return false };
        limits.max_native_buffer_bytes.is_none_or(|limit| total <= limit)
            && limits.max_native_allocation_bytes.is_none_or(|limit|
                Heap::no_gc_reservation_largest_block(bytes) <= limit)
    }

    /// Used only by automatic/stress safe points. Explicit host collection and
    /// GC.Collect always use collect_garbage and invalidate an active region.
    pub(crate) fn collect_garbage_automatic(&mut self) -> Result<()> {
        if self.heap.no_gc_region_active() { self.gc_accounting_work()?; }
        self.heap.check_no_gc_region_growth()?;
        if !self.heap.no_gc_region_active() {
            // A full collection when the old generation doubled (objects or
            // payload) since the last one; otherwise only the young generation.
            if self.config.gc_stress {
                // Stress exercises the minor path, then keeps full semantics.
                self.collect_garbage_minor()?;
                self.collect_garbage()?;
            } else if self.heap.full_collection_due(self.config.gc_threshold, FULL_COLLECTION_BYTES) {
                self.collect_garbage()?;
            } else {
                self.collect_garbage_minor()?;
            }
        }
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn gc_safepoint(&mut self) -> Result<()> {
        if self.config.gc_stress || self.heap.memory_pressure_collection_due()
            || (self.config.gc_threshold > 0
                && (self.heap.young_object_count() >= self.config.gc_threshold.max(YOUNG_COLLECTION_OBJECTS)
                    || self.heap.allocation_collection_due()))
        {
            self.collect_garbage_automatic()?;
        }
        Ok(())
    }

    pub(crate) fn gc_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if !e.owner.is_builtin() || self.base_type_name(&e.owner)? != GC || !e.owner.generic_args.is_empty() {
            return Err(unsupported(e));
        }
        if matches!(e.name.as_str(), "KeepAlive" | "WaitForPendingFinalizers" | "SuppressFinalize" | "ReRegisterForFinalize") {
            return self.gc_finalization_call(e, args);
        }
        let p = e.signature.params.len();
        let (parameters, result): (&[&str], &str) = match e.name.as_str() {
            "get_MaxGeneration" if p == 0 => (&[], I32),
            "CollectionCount" if p == 1 => (&[I32], I32),
            "GetGeneration" if p == 1 => {
                if self.gc_control_shape(e, args, &["System.WeakReference"], I32) { (&["System.WeakReference"], I32) }
                else { (&["System.Object"], I32) }
            }
            "Collect" => match p {
                0 => (&[], VOID), 1 => (&[I32], VOID), 2 => (&[I32, MODE], VOID),
                3 => (&[I32, MODE, BOOL], VOID), 4 => (&[I32, MODE, BOOL, BOOL], VOID),
                _ => return Err(unsupported(e)),
            },
            "GetTotalMemory" | "GetTotalAllocatedBytes" if p == 1 => (&[BOOL], I64),
            "GetAllocatedBytesForCurrentThread" if p == 0 => (&[], I64),
            "GetTotalPauseDuration" if p == 0 => (&[], "System.TimeSpan"),
            "AddMemoryPressure" | "RemoveMemoryPressure" if p == 1 => (&[I64], VOID),
            "TryStartNoGCRegion" => match p {
                1 => (&[I64], BOOL),
                2 if self.gc_control_shape(e, args, &[I64, BOOL], BOOL) => (&[I64, BOOL], BOOL),
                2 => (&[I64, I64], BOOL), 3 => (&[I64, I64, BOOL], BOOL),
                _ => return Err(unsupported(e)),
            },
            "EndNoGCRegion" | "CancelFullGCNotification" if p == 0 => (&[], VOID),
            "RegisterForFullGCNotification" if p == 2 => (&[I32, I32], VOID),
            "WaitForFullGCApproach" | "WaitForFullGCComplete" => match p {
                0 => (&[], STATUS),
                1 if self.gc_control_shape(e, args, &["System.TimeSpan"], STATUS) => (&["System.TimeSpan"], STATUS),
                1 => (&[I32], STATUS), _ => return Err(unsupported(e)),
            },
            "GetGCMemoryInfo" => match p {
                0 => (&[], "System.GCMemoryInfo"), 1 => (&["System.GCKind"], "System.GCMemoryInfo"),
                _ => return Err(unsupported(e)),
            },
            "RegisterNoGCRegionCallback" if p == 2 => (&[I64, "System.Action"], VOID),
            "RefreshMemoryLimit" if p == 0 => (&[], VOID),
            _ => return Err(unsupported(e)),
        };
        if !self.gc_control_shape(e, args, parameters, result) { return Err(unsupported(e)); }
        match e.name.as_str() {
            "get_MaxGeneration" => Ok(Some(Value::I32(0))),
            "CollectionCount" => {
                let generation = args[0].as_i32()?;
                if generation < 0 { return Err(self.gc_range("generation")); }
                let count = if generation == 0 { self.heap.stats().collections as i32 } else { 0 };
                Ok(Some(Value::I32(count)))
            }
            "GetGeneration" => {
                if matches!(args[0], Value::Null) {
                    if parameters[0] == "System.WeakReference" {
                        return Err(managed("System.NullReferenceException", "Object reference not set to an instance of an object.").into());
                    }
                    return Err(self.gc_argument_error("System.ArgumentNullException", "obj", "Value cannot be null."));
                }
                let owner = args[0].as_object()?;
                self.heap.get(owner)?;
                if parameters[0] == "System.WeakReference" {
                    let actual = self.object_type_data(self.heap.get(owner)?);
                    let expected = self.builtin_type("System.WeakReference");
                    if !self.type_assignable(&actual, &expected)? { return Err(unsupported(e)); }
                    if self.heap.managed_weak_target(owner)?.is_none() {
                        return Err(self.gc_argument_error("System.ArgumentNullException", "wo", "The weak reference target is no longer alive."));
                    }
                }
                Ok(Some(Value::I32(0)))
            }
            "Collect" => {
                let generation = if p == 0 { 0 } else { args[0].as_i32()? };
                if generation < 0 { return Err(self.gc_range("generation")); }
                let mode = if p < 2 { 0 } else { args[1].as_i32()? };
                if !(0..=3).contains(&mode) { return Err(self.gc_range("mode")); }
                let blocking = p < 3 || args[2].as_i32()? != 0;
                let compacting = if p == 4 { args[3].as_i32()? != 0 } else { mode == 3 && generation == 0 };
                if mode == 3 {
                    for (condition, parameter) in [(generation == 0, "generation"), (blocking, "blocking"), (compacting, "compacting")] {
                        if !condition {
                            return Err(self.gc_argument_error("System.ArgumentException", parameter,
                                "Aggressive collection requires the maximum generation, blocking and compacting."));
                        }
                    }
                }
                if compacting || mode == 3 { return Err(profile("compacting or aggressive collection")); }
                // A non-concurrent collector may satisfy blocking=false with a
                // synchronous collection. There is no background-GC claim.
                if mode != 2 || self.heap.optimized_collection_due() { self.collect_garbage()?; }
                Ok(None)
            }
            "GetTotalMemory" => {
                self.gc_accounting_work()?;
                let mut bytes = self.heap.resource_usage()?.live_payload_bytes;
                if args[0].as_i32()? != 0 {
                    for _ in 0..21 {
                        self.run_pending_finalizers()?;
                        self.collect_garbage()?;
                        self.gc_accounting_work()?;
                        let now = self.heap.resource_usage()?.live_payload_bytes;
                        let stable = now == bytes || (bytes != 0 && (now.abs_diff(bytes) as u128) * 20 < bytes as u128);
                        bytes = now;
                        if stable { break; }
                    }
                }
                let bytes = i64::try_from(bytes).map_err(|_| Error::ResourceLimit("managed payload size exceeds Int64".into()))?;
                Ok(Some(Value::I64(bytes)))
            }
            "GetTotalAllocatedBytes" => {
                let _ = args[0].as_i32()?;
                Ok(Some(Value::I64(self.heap.gc_control_stats().allocated_payload_bytes as i64)))
            }
            "GetAllocatedBytesForCurrentThread" => Ok(Some(Value::I64(self.heap.gc_control_stats().current_thread_allocated_payload_bytes as i64))),
            "GetTotalPauseDuration" => {
                if !self.heap.gc_control_stats().collection_pause_available {
                    return Err(profile("GC pause measurement without a host monotonic clock"));
                }
                let ticks = (self.heap.gc_control_stats().total_collection_pause.as_nanos() / 100).min(i64::MAX as u128) as i64;
                Ok(Some(self.time_value("System.TimeSpan", ticks, 0, 0)))
            }
            "AddMemoryPressure" | "RemoveMemoryPressure" => {
                let bytes = args[0].as_i64()?;
                if bytes <= 0 || (usize::BITS == 32 && bytes > i32::MAX as i64) { return Err(self.gc_range("bytesAllocated")); }
                if e.name == "AddMemoryPressure" { self.heap.add_memory_pressure(bytes as u64)?; }
                else { self.heap.remove_memory_pressure(bytes as u64); }
                Ok(None)
            }
            "TryStartNoGCRegion" => {
                let total = args[0].as_i64()?;
                if total <= 0 { return Err(self.gc_range("totalSize")); }
                let has_large = p == 3 || p == 2 && parameters[1] == I64;
                let large = if has_large {
                    let value = args[1].as_i64()?;
                    if value <= 0 || value > total { return Err(self.gc_range("lohSize")); }
                    Some(value as u64)
                } else { None };
                let disallow = if p == 3 { args[2].as_i32()? != 0 }
                    else if p == 2 && !has_large { args[1].as_i32()? != 0 } else { false };
                if self.heap.no_gc_region_active() { self.gc_accounting_work()?; }
                self.heap.check_no_gc_region_growth()?;
                if self.heap.no_gc_region_active() {
                    // Fixed CoreCLR 8.0.22 observation: a valid nested start
                    // throws after ending the previous region's latency mode.
                    self.heap.abort_no_gc_region();
                    return Err(invalid_region("A no-GC region is already in progress."));
                }
                if total as u64 > crate::heap::MAX_NO_GC_BYTES || total as u64 > isize::MAX as u64 {
                    return Err(self.gc_range("totalSize"));
                }
                self.gc_accounting_work()?;
                if !self.gc_reservation_fits_native_policy(total as u64)
                    || !self.heap.no_gc_region_fits(total as u64)? {
                    if disallow { return Ok(Some(Value::I32(0))); }
                    self.collect_garbage()?;
                    if !self.gc_reservation_fits_native_policy(total as u64)
                        || !self.heap.no_gc_region_fits(total as u64)? { return Ok(Some(Value::I32(0))); }
                }
                let mut started = self.heap.start_no_gc_region(total as u64, large)?;
                if !started && !disallow {
                    self.collect_garbage()?;
                    started = self.heap.start_no_gc_region(total as u64, large)?;
                }
                Ok(Some(Value::I32(i32::from(started))))
            }
            "EndNoGCRegion" => {
                if self.heap.no_gc_region_active() { self.gc_accounting_work()?; }
                match self.heap.end_no_gc_region()? {
                    Some(None) => Ok(None),
                    None => Err(invalid_region("No no-GC region is in progress.")),
                    Some(Some(crate::heap::NoGcFailure::Collection)) => Err(invalid_region("A garbage collection occurred during the no-GC region.")),
                    Some(Some(crate::heap::NoGcFailure::Allocation)) => Err(invalid_region("The no-GC allocation budget was exceeded.")),
                }
            }
            "RegisterForFullGCNotification" => {
                if !(1..100).contains(&args[0].as_i32()?) { return Err(self.gc_range("maxGenerationThreshold")); }
                if !(1..100).contains(&args[1].as_i32()?) { return Err(self.gc_range("largeObjectHeapThreshold")); }
                Err(profile("generation/LOH full-GC notifications"))
            }
            "CancelFullGCNotification" => Err(profile("generation/LOH full-GC notifications")),
            "WaitForFullGCApproach" | "WaitForFullGCComplete" => {
                if p == 1 {
                    if parameters[0] == "System.TimeSpan" {
                        let milliseconds = self.timespan_ticks(&args[0])? / 10_000;
                        if !(-1..=i32::MAX as i64).contains(&milliseconds) { return Err(self.gc_range("timeout")); }
                    } else if args[0].as_i32()? < -1 { return Err(self.gc_range("millisecondsTimeout")); }
                }
                Err(profile("generation/LOH full-GC notifications"))
            }
            "GetGCMemoryInfo" => {
                if p == 1 && !(0..=3).contains(&args[0].as_i32()?) { return Err(self.gc_range("kind")); }
                Err(profile("CoreCLR segment/generation memory information; use actual heap accounting"))
            }
            "RegisterNoGCRegionCallback" => {
                if args[0].as_i64()? <= 0 { return Err(self.gc_range("totalSize")); }
                if matches!(args[1], Value::Null) { return Err(self.gc_argument_error("System.ArgumentNullException", "callback", "Value cannot be null.")); }
                Err(profile("asynchronous no-GC allocation callbacks"))
            }
            "RefreshMemoryLimit" => Err(profile("process-wide GC memory-limit configuration")),
            _ => Err(unsupported(e)),
        }
    }

    pub(crate) fn gc_settings_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if !e.owner.is_builtin() || self.base_type_name(&e.owner)? != SETTINGS || !e.owner.generic_args.is_empty() {
            return Err(unsupported(e));
        }
        let (parameters, result): (&[&str], &str) = match e.name.as_str() {
            "get_IsServerGC" => (&[], BOOL),
            "get_LatencyMode" => (&[], "System.Runtime.GCLatencyMode"),
            "set_LatencyMode" => (&["System.Runtime.GCLatencyMode"], VOID),
            "get_LargeObjectHeapCompactionMode" => (&[], "System.Runtime.GCLargeObjectHeapCompactionMode"),
            "set_LargeObjectHeapCompactionMode" => (&["System.Runtime.GCLargeObjectHeapCompactionMode"], VOID),
            _ => return Err(unsupported(e)),
        };
        if !self.gc_control_shape(e, args, parameters, result) { return Err(unsupported(e)); }
        match e.name.as_str() {
            "get_IsServerGC" => Ok(Some(Value::I32(0))),
            "get_LatencyMode" => {
                if self.heap.no_gc_region_active() { self.gc_accounting_work()?; }
                self.heap.check_no_gc_region_growth()?;
                Ok(Some(Value::I32(if self.heap.no_gc_region_active() { 4 } else { 0 })))
            }
            "set_LatencyMode" => {
                let mode = args[0].as_i32()?;
                if !(0..=3).contains(&mode) { return Err(self.gc_range("value")); }
                if self.heap.no_gc_region_active() { self.gc_accounting_work()?; }
                self.heap.check_no_gc_region_growth()?;
                if self.heap.no_gc_region_active() { return Err(invalid_region("Latency mode cannot change during a no-GC region.")); }
                if mode != 0 { return Err(profile("interactive/low-latency generation scheduling")); }
                Ok(None)
            }
            "get_LargeObjectHeapCompactionMode" => Ok(Some(Value::I32(1))),
            "set_LargeObjectHeapCompactionMode" => {
                let mode = args[0].as_i32()?;
                if !(1..=2).contains(&mode) { return Err(self.gc_range("value")); }
                if mode == 2 { return Err(profile("large-object heap compaction")); }
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }
}
