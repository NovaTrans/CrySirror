// Runner protocol and character-class behavior adapted from dotnet/runtime v8.0.22.
// Copyright (c) .NET Foundation and Contributors. MIT: docs/REGEX_RUNNER_DEV20_LICENSE.txt.
//! Managed RegexRunner execution. Guest overrides execute as IL; captures,
//! work stacks, cached runners and input spans stay in the traced object graph.
use super::*;
#[cfg(test)]
mod tests;
pub(super) const RUNNER: &str = "System.Text.RegularExpressions.RegexRunner";
pub(super) const FACTORY: &str = "System.Text.RegularExpressions.RegexRunnerFactory";
const TEXT_BEG: u32 = 0xfbb0_0200;
const TEXT_END: u32 = 0xfbb0_0201;
const TEXT_START: u32 = 0xfbb0_0202;
const TEXT_POS: u32 = 0xfbb0_0203;
const TEXT: u32 = 0xfbb0_0204;
const TRACK: u32 = 0xfbb0_0205;
const TRACK_POS: u32 = 0xfbb0_0206;
const STACK: u32 = 0xfbb0_0207;
const STACK_POS: u32 = 0xfbb0_0208;
const CRAWL: u32 = 0xfbb0_0209;
const CRAWL_POS: u32 = 0xfbb0_020a;
const TRACK_COUNT: u32 = 0xfbb0_020b;
const RUN_MATCH: u32 = 0xfbb0_020c;
const RUN_REGEX: u32 = 0xfbb0_020d;
const TIMEOUT_MS: u32 = 0xfbb0_020e;
const DEADLINE: u32 = 0xfbb0_020f;
const CHECK_TIMEOUT: u32 = 0xfbb0_0210;
const HISTORY: u32 = 0xfbb0_0211;
const SCAN_SPAN: u32 = 0xfbb0_0212;
const SCAN_MODE: u32 = 0xfbb0_0213;

pub(super) fn field_declaration(name: &str) -> Option<(u32, &'static str)> {
    Some(match name {
        "runtextbeg" => (TEXT_BEG, "System.Int32"),
        "runtextend" => (TEXT_END, "System.Int32"),
        "runtextstart" => (TEXT_START, "System.Int32"),
        "runtextpos" => (TEXT_POS, "System.Int32"),
        "runtext" => (TEXT, "System.String"),
        "runtrack" => (TRACK, "System.Int32[]"),
        "runtrackpos" => (TRACK_POS, "System.Int32"),
        "runstack" => (STACK, "System.Int32[]"),
        "runstackpos" => (STACK_POS, "System.Int32"),
        "runcrawl" => (CRAWL, "System.Int32[]"),
        "runcrawlpos" => (CRAWL_POS, "System.Int32"),
        "runtrackcount" => (TRACK_COUNT, "System.Int32"),
        "runmatch" => (RUN_MATCH, MATCH),
        "runregex" => (RUN_REGEX, REGEX),
        _ => return None,
    })
}
pub(super) fn ctor(vm: &mut Runtime, receiver: &Value) -> Result<()> {
    let mut entries = Vec::new();
    for key in [
        TEXT_BEG,
        TEXT_END,
        TEXT_START,
        TEXT_POS,
        TRACK_POS,
        STACK_POS,
        CRAWL_POS,
        TRACK_COUNT,
    ] {
        entries.push((key, Value::I32(0)));
    }
    for key in [TEXT, TRACK, STACK, CRAWL, RUN_MATCH, RUN_REGEX] {
        entries.push((key, Value::Null));
    }
    runner_metadata::initialize_fields(vm, receiver, RUNNER, &entries)
}
fn int_array(vm: &mut Runtime, count: usize) -> Result<Value> {
    vm.heap.check_array_allocation(count, 1, &Value::I32(0))?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| managed("System.OutOfMemoryException", "RegexRunner work stack"))?;
    values.resize(count, Value::I32(0));
    array(vm, TypeHandle::builtin(8), values)
}
fn length(vm: &Runtime, array: &Value) -> Result<i32> {
    let object = array.as_object()?;
    match vm.heap.get(object)? {
        ObjectData::Array { elements, .. } => {
            i32::try_from(elements.len()).map_err(|_| invalid("RegexRunner array size"))
        }
        _ => Err(invalid("RegexRunner int array")),
    }
}
fn int_at(vm: &Runtime, array: &Value, index: i32) -> Result<i32> {
    let object = array.as_object()?;
    let address = ManagedByRef::ArrayElement {
        array: object,
        index: index as usize,
    };
    vm.read_byref(&address)?.as_i32()
}
fn write_at(vm: &mut Runtime, array: &Value, index: i32, value: Value) -> Result<()> {
    vm.write_byref(
        &ManagedByRef::ArrayElement {
            array: array.as_object()?,
            index: index as usize,
        },
        value,
    )
}
fn double(vm: &mut Runtime, receiver: &Value, storage: u32, position: u32) -> Result<()> {
    let original = get(vm, receiver, storage)?;
    let count = length(vm, &original)?;
    let size = count
        .checked_mul(2)
        .ok_or_else(|| managed("System.OverflowException", "RegexRunner stack size"))?;
    let replacement = int_array(vm, size as usize)?;
    charge(vm, count as usize)?;
    for (index, value) in vm.array_elements(&original)?.into_iter().enumerate() {
        write_at(vm, &replacement, count + index as i32, value)?;
    }
    let next = number(vm, receiver, position)?.wrapping_add(count);
    set(vm, receiver, position, Value::I32(next))?;
    set(vm, receiver, storage, replacement)
}
fn crawl(vm: &mut Runtime, receiver: &Value, cap: i32) -> Result<()> {
    if number(vm, receiver, CRAWL_POS)? == 0 {
        double(vm, receiver, CRAWL, CRAWL_POS)?;
    }
    let at = number(vm, receiver, CRAWL_POS)?.wrapping_sub(1);
    set(vm, receiver, CRAWL_POS, Value::I32(at))?;
    write_at(vm, &get(vm, receiver, CRAWL)?, at, Value::I32(cap))
}
fn pop(vm: &mut Runtime, receiver: &Value) -> Result<i32> {
    let at = number(vm, receiver, CRAWL_POS)?;
    set(vm, receiver, CRAWL_POS, Value::I32(at.wrapping_add(1)))?;
    int_at(vm, &get(vm, receiver, CRAWL)?, at)
}
fn captures(vm: &Runtime, receiver: &Value, cap: i32) -> Result<(Value, Value, Vec<i32>)> {
    let matched = get(vm, receiver, RUN_MATCH)?;
    let groups = get(vm, &matched, HISTORY)?;
    if cap < 0 || cap >= length(vm, &groups)? {
        return Err(managed(
            "System.IndexOutOfRangeException",
            "Regex capture slot",
        ));
    }
    let group = vm.read_byref(&ManagedByRef::ArrayElement {
        array: groups.as_object()?,
        index: cap as usize,
    })?;
    let values = if matches!(group, Value::Null) {
        vec![]
    } else {
        vm.array_elements(&group)?
            .iter()
            .map(Value::as_i32)
            .collect::<Result<Vec<_>>>()?
    };
    Ok((groups, group, values))
}
fn store_captures(vm: &mut Runtime, groups: &Value, cap: i32, data: Vec<i32>) -> Result<()> {
    charge(vm, data.len())?;
    let array = array(
        vm,
        TypeHandle::builtin(8),
        data.into_iter().map(Value::I32).collect(),
    )?;
    write_at(vm, groups, cap, array)
}
fn add_capture(
    vm: &mut Runtime,
    receiver: &Value,
    cap: i32,
    start: i32,
    length: i32,
) -> Result<()> {
    let (groups, _, mut data) = captures(vm, receiver, cap)?;
    vm.heap.check_array_allocation(
        data.len()
            .checked_add(2)
            .ok_or_else(|| managed("System.OutOfMemoryException", "Regex captures"))?,
        1,
        &Value::I32(0),
    )?;
    data.try_reserve(2)
        .map_err(|_| managed("System.OutOfMemoryException", "Regex captures"))?;
    data.extend([start, length]);
    store_captures(vm, &groups, cap, data)
}
fn capture_match(
    vm: &mut Runtime,
    receiver: &Value,
    cap: i32,
    mut start: i32,
    mut end: i32,
) -> Result<()> {
    if end < start {
        std::mem::swap(&mut start, &mut end);
    }
    crawl(vm, receiver, cap)?;
    add_capture(vm, receiver, cap, start, end.wrapping_sub(start))
}
fn matched(vm: &Runtime, receiver: &Value, cap: i32) -> Result<bool> {
    let owner = get(vm, receiver, RUN_MATCH)?;
    let groups = get(vm, &owner, HISTORY)?;
    if cap < 0 || cap >= length(vm, &groups)? {
        return Ok(false);
    }
    let (_, _, data) = captures(vm, receiver, cap)?;
    Ok(!data.is_empty() && data[data.len() - 1] != -2)
}
fn last_capture(vm: &Runtime, receiver: &Value, cap: i32, offset: usize) -> Result<i32> {
    let (_, _, data) = captures(vm, receiver, cap)?;
    let index = data
        .len()
        .checked_sub(2 - offset)
        .ok_or_else(|| managed("System.IndexOutOfRangeException", "Regex capture index"))?;
    let value = data[index];
    if value >= 0 {
        return Ok(value);
    }
    data.get((-3i32).wrapping_sub(value) as usize)
        .copied()
        .ok_or_else(|| {
            managed(
                "System.IndexOutOfRangeException",
                "Regex balanced capture index",
            )
        })
}
fn balance(vm: &mut Runtime, receiver: &Value, cap: i32) -> Result<()> {
    let (_, _, data) = captures(vm, receiver, cap)?;
    let mut target = i32::try_from(data.len()).map_err(|_| invalid("Regex captures"))? - 2;
    let at = |index: i32| {
        data.get(index as usize)
            .copied()
            .ok_or_else(|| managed("System.IndexOutOfRangeException", "Regex balancing capture"))
    };
    if at(target)? < 0 {
        target = -3 - at(target)?;
    }
    target -= 2;
    let (start, length) = if target >= 0 && at(target)? < 0 {
        (at(target)?, at(target + 1)?)
    } else {
        (-3 - target, -4 - target)
    };
    add_capture(vm, receiver, cap, start, length)
}
fn transfer(
    vm: &mut Runtime,
    receiver: &Value,
    cap: i32,
    uncap: i32,
    mut start: i32,
    mut end: i32,
) -> Result<()> {
    if end < start {
        std::mem::swap(&mut start, &mut end);
    }
    let start2 = last_capture(vm, receiver, uncap, 0)?;
    let end2 = start2.wrapping_add(last_capture(vm, receiver, uncap, 1)?);
    if start >= end2 {
        end = start;
        start = end2;
    } else if end <= start2 {
        start = start2;
    } else {
        end = end.min(end2);
        start = start.max(start2);
    }
    crawl(vm, receiver, uncap)?;
    balance(vm, receiver, uncap)?;
    if cap != -1 {
        crawl(vm, receiver, cap)?;
        add_capture(vm, receiver, cap, start, end.wrapping_sub(start))?;
    }
    Ok(())
}
fn uncapture(vm: &mut Runtime, receiver: &Value) -> Result<()> {
    let cap = pop(vm, receiver)?;
    let (groups, _, mut data) = captures(vm, receiver, cap)?;
    let length = data
        .len()
        .checked_sub(2)
        .ok_or_else(|| managed("System.IndexOutOfRangeException", "Regex capture stack"))?;
    data.truncate(length);
    store_captures(vm, &groups, cap, data)
}
fn invoke(
    vm: &mut Runtime,
    receiver: &Value,
    owner: &str,
    name: &str,
    parameters: &[TypeHandle],
    returned: TypeHandle,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let ty = vm.builtin_type(owner);
    vm.async_interface_call(receiver.clone(), ty, name, parameters, returned, args)
}
fn initialize_timeout(vm: &mut Runtime, receiver: &Value, ticks: i64) -> VmResult<()> {
    let ty = vm.builtin_type(REGEX);
    defaults::ensure_initialized(vm, &ty)?;
    set(vm, receiver, CHECK_TIMEOUT, Value::I32(0))?;
    if ticks != -10_000 {
        let rounded = ticks as f64 / 10_000.0 + 0.5;
        let millis = if rounded >= i32::MIN as f64 && rounded < 2147483648.0 {
            rounded as i32
        } else {
            i32::MIN
        };
        let now = time::timestamp()? / 1_000_000;
        set(vm, receiver, TIMEOUT_MS, Value::I32(millis))?;
        set(
            vm,
            receiver,
            DEADLINE,
            Value::I64(now.wrapping_add(i64::from(millis))),
        )?;
        set(vm, receiver, CHECK_TIMEOUT, Value::I32(1))?;
    }
    Ok(())
}
pub(super) fn timed_out(vm: &mut Runtime, receiver: &Value, message: &str) -> Result<Trap> {
    let regex = get(vm, receiver, RUN_REGEX)?;
    let input = get(vm, receiver, TEXT)?;
    let input = if matches!(input, Value::Null) {
        vec![]
    } else {
        vm.string_value(&input)?
    };
    let ticks = i64::from(number(vm, receiver, TIMEOUT_MS)?) * 10_000;
    Ok(Trap::Exception(exceptions::timed_out(
        vm, &regex, &input, ticks, message,
    )?))
}
fn check_timeout(vm: &mut Runtime, receiver: &Value) -> VmResult<()> {
    if number(vm, receiver, CHECK_TIMEOUT)? != 0
        && time::timestamp()? / 1_000_000 >= get(vm, receiver, DEADLINE)?.as_i64()?
    {
        return Err(timed_out(vm, receiver, "The Regex match timed out.")?);
    }
    Ok(())
}
fn initialize(
    vm: &mut Runtime,
    receiver: &Value,
    regex: &Value,
    count: usize,
    start: i32,
    mode: u8,
) -> VmResult<()> {
    for (key, value) in [
        (RUN_REGEX, regex.clone()),
        (TEXT_START, Value::I32(start)),
        (TEXT_BEG, Value::I32(0)),
        (TEXT_END, Value::I32(count as i32)),
        (TEXT_POS, Value::I32(start)),
        (SCAN_MODE, Value::I32(i32::from(mode))),
    ] {
        set(vm, receiver, key, value)?;
    }
    let prior = get(vm, receiver, RUN_MATCH)?;
    let fresh = matches!(prior, Value::Null);
    let captures = if fresh {
        usize::try_from(number(vm, regex, runner_metadata::CAP_SIZE)?)
            .map_err(|_| managed("System.OverflowException", "Regex capture count"))?
    } else {
        length(vm, &get(vm, &prior, HISTORY)?)? as usize
    };
    vm.heap.check_array_allocation(captures, 1, &Value::Null)?;
    let input = get(vm, receiver, TEXT)?;
    let result = if fresh {
        object(vm, MATCH, &[])?
    } else {
        prior
    };
    if fresh {
        let zero = text_str(vm, "0")?;
        for (key, value) in [
            (INDEX, Value::I32(0)),
            (LENGTH, Value::I32(0)),
            (SUCCESS, Value::I32(0)),
            (NAME, zero),
            (NUMBER, Value::I32(0)),
            (OWNER, regex.clone()),
            (NEXT, Value::I32(0)),
        ] {
            set(vm, &result, key, value)?;
        }
    }
    // Match.Reset clears raw capture counts; public tidied bounds and Success
    // keep their previous values until another successful Tidy.
    for (key, value) in [
        (INPUT, input),
        (BEGIN, Value::I32(0)),
        (END, Value::I32(count as i32)),
        (GROUP_DATA, Value::Null),
        (DATA, Value::Null),
    ] {
        set(vm, &result, key, value)?;
    }
    let int_array_type = vm.compound_type(TypeHandle::builtin(8), CompoundTypeKind::Vector)?;
    let history = array(vm, int_array_type, vec![Value::Null; captures])?;
    set(vm, &result, HISTORY, history)?;
    set(vm, receiver, RUN_MATCH, result)?;
    if !matches!(get(vm, receiver, CRAWL)?, Value::Null) {
        for (storage, position) in [(TRACK, TRACK_POS), (STACK, STACK_POS), (CRAWL, CRAWL_POS)] {
            let count = length(vm, &get(vm, receiver, storage)?)?;
            set(vm, receiver, position, Value::I32(count))?;
        }
        return Ok(());
    }
    if interpreter::is_runner(vm, receiver) {
        set(vm, receiver, TRACK_COUNT, Value::I32(1))?;
    } else {
        invoke(
            vm,
            receiver,
            RUNNER,
            "InitTrackCount",
            &[],
            TypeHandle::builtin(1),
            &[],
        )?;
    }
    let size = number(vm, receiver, TRACK_COUNT)?.wrapping_mul(8);
    for (storage, position, count) in [
        (TRACK, TRACK_POS, size.max(32)),
        (STACK, STACK_POS, size.max(16)),
        (CRAWL, CRAWL_POS, 32),
    ] {
        let data = int_array(vm, count as usize)?;
        set(vm, receiver, storage, data)?;
        set(vm, receiver, position, Value::I32(count))?;
    }
    Ok(())
}
fn internal_scan(vm: &mut Runtime, receiver: &Value, begin: i32, end: i32) -> VmResult<()> {
    let regex = get(vm, receiver, RUN_REGEX)?;
    let rtl = number(vm, &regex, OPTIONS)? & engine::RTL != 0;
    let stop = if rtl { begin } else { end };
    loop {
        charge(vm, 1)?;
        let candidate = invoke(
            vm,
            receiver,
            RUNNER,
            "FindFirstChar",
            &[],
            TypeHandle::builtin(2),
            &[],
        )?
        .ok_or_else(|| invalid("RegexRunner.FindFirstChar returned void"))?
        .as_i32()?
            != 0;
        if candidate {
            check_timeout(vm, receiver)?;
            invoke(vm, receiver, RUNNER, "Go", &[], TypeHandle::builtin(1), &[])?;
            // FoundMatch tests count[0], before public Match.Success is tidied.
            if !captures(vm, receiver, 0)?.2.is_empty() {
                return Ok(());
            }
            for (storage, position) in [(TRACK, TRACK_POS), (STACK, STACK_POS), (CRAWL, CRAWL_POS)]
            {
                let count = length(vm, &get(vm, receiver, storage)?)?;
                set(vm, receiver, position, Value::I32(count))?;
            }
        }
        let at = number(vm, receiver, TEXT_POS)?;
        if at == stop {
            return Ok(());
        }
        set(
            vm,
            receiver,
            TEXT_POS,
            Value::I32(at.wrapping_add(if rtl { -1 } else { 1 })),
        )?;
    }
}
fn base_scan(vm: &mut Runtime, receiver: &Value, span: &Value) -> VmResult<()> {
    let input = get(vm, receiver, TEXT)?;
    let (_, owner, start, length) = vm.span_parts(span)?;
    if matches!(input, Value::Null) || owner != input {
        return Err(managed(
            "System.NotSupportedException",
            "Legacy RegexRunner implementations require a string input.",
        )
        .into());
    }
    if start != 0 {
        let first = number(vm, receiver, TEXT_START)?.wrapping_add(start);
        let end = number(vm, receiver, TEXT_END)?.wrapping_add(start);
        set(vm, receiver, TEXT_BEG, Value::I32(start))?;
        set(vm, receiver, TEXT_START, Value::I32(first))?;
        set(vm, receiver, TEXT_END, Value::I32(end))?;
    }
    internal_scan(vm, receiver, start, start.wrapping_add(length))
}
fn found(
    vm: &mut Runtime,
    receiver: &Value,
    beginning: usize,
    mode: u8,
) -> Result<Option<engine::Found>> {
    let result = get(vm, receiver, RUN_MATCH)?;
    let history = get(vm, &result, HISTORY)?;
    let groups = vm.array_elements(&history)?;
    if groups.is_empty() || matches!(groups[0], Value::Null) || length(vm, &groups[0])? == 0 {
        return Ok(None);
    }
    let mut histories = Vec::new();
    histories
        .try_reserve_exact(groups.len())
        .map_err(|_| managed("System.OutOfMemoryException", "Regex captures"))?;
    for group in groups {
        let mut captures = Vec::new();
        if !matches!(group, Value::Null) {
            let values = vm.array_elements(&group)?;
            charge(vm, values.len())?;
            for pair in values.chunks_exact(2) {
                let start = pair[0].as_i32()?;
                let count = pair[1].as_i32()?;
                if start < 0 {
                    captures.pop();
                } else {
                    let start = start as usize + beginning;
                    let end = start
                        .checked_add(count as usize)
                        .ok_or_else(|| invalid("Regex capture extent"))?;
                    captures.push((start, end));
                }
            }
        }
        histories.push(captures);
    }
    let (start, end) = histories[0]
        .first()
        .copied()
        .ok_or_else(|| invalid("Regex group zero is balanced away"))?;
    let next = number(vm, receiver, TEXT_POS)?.wrapping_add(beginning as i32);
    Ok(Some(engine::Found {
        start,
        end,
        captures: histories,
        managed: (mode >= 2).then_some(result),
        next: Some(next),
    }))
}
pub(super) fn prepare_groups(vm: &mut Runtime, matched: &Value) -> Result<()> {
    if !matches!(get(vm, matched, GROUP_DATA)?, Value::Null) {
        return Ok(());
    }
    let history = get(vm, matched, HISTORY)?;
    if matches!(history, Value::Null) {
        return Ok(());
    }
    let histories = vm.array_elements(&history)?;
    let regex = get(vm, matched, OWNER)?;
    let input = get(vm, matched, INPUT)?;
    let (names, numbers) = runner_metadata::groups(vm, &regex)?;
    let mut groups = Vec::new();
    for (index, history) in histories.into_iter().enumerate() {
        let captures =
            if matches!(history, Value::Null) || index == 0 && number(vm, matched, SUCCESS)? == 0 {
                vec![]
            } else {
                vm.array_elements(&history)?
            };
        let start = captures
            .get(captures.len().saturating_sub(2))
            .cloned()
            .unwrap_or(Value::I32(0));
        let length = captures.last().cloned().unwrap_or(Value::I32(0));
        let name = text_str(vm, names.get(index).map(String::as_str).unwrap_or(""))?;
        let group = if index == 0 {
            matched.clone()
        } else {
            object(
                vm,
                GROUP,
                &[
                    (INPUT, input.clone()),
                    (INDEX, start),
                    (LENGTH, length),
                    (SUCCESS, Value::I32(i32::from(!captures.is_empty()))),
                    (NAME, name),
                    (
                        NUMBER,
                        Value::I32(*numbers.get(index).unwrap_or(&index) as i32),
                    ),
                ],
            )?
        };
        let mut values = Vec::new();
        for (at, pair) in captures.chunks_exact(2).enumerate() {
            values.push(if at + 1 == captures.len() / 2 {
                group.clone()
            } else {
                object(
                    vm,
                    CAPTURE,
                    &[
                        (INPUT, input.clone()),
                        (INDEX, pair[0].clone()),
                        (LENGTH, pair[1].clone()),
                    ],
                )?
            });
        }
        let capture_collection = collection(vm, CAPTURES, CAPTURE, values, group.clone())?;
        set(vm, &group, DATA, capture_collection)?;
        groups.push(group);
    }
    let groups = collection(vm, GROUPS, GROUP, groups, matched.clone())?;
    set(vm, matched, GROUP_DATA, groups)
}
fn with_runner<T>(
    vm: &mut Runtime,
    regex: &Value,
    clear_text: bool,
    action: impl FnOnce(&mut Runtime, &Value) -> VmResult<T>,
) -> VmResult<T> {
    let mut runner = get(vm, regex, runner_metadata::RUNNER_CACHE)?;
    set(vm, regex, runner_metadata::RUNNER_CACHE, Value::Null)?;
    if matches!(runner, Value::Null) {
        let factory = get(vm, regex, runner_metadata::FACTORY_FIELD)?;
        runner = if let Some(interpreter) = interpreter::new_runner(vm, &factory)? {
            interpreter
        } else {
            let returned = vm.builtin_type(RUNNER);
            invoke(vm, &factory, FACTORY, "CreateInstance", &[], returned, &[])?
                .ok_or_else(|| invalid("RegexRunnerFactory.CreateInstance returned void"))?
        };
    }
    vm.transient_roots.push(runner.clone());
    let operation = (|| {
        let ticks = vm.timespan_ticks(&get(vm, regex, TIMEOUT)?)?;
        initialize_timeout(vm, &runner, ticks)?;
        action(vm, &runner)
    })();
    if clear_text {
        set(vm, &runner, TEXT, Value::Null)?;
    }
    set(vm, &runner, SCAN_SPAN, Value::Null)?;
    set(vm, regex, runner_metadata::RUNNER_CACHE, runner)?;
    operation
}
pub(super) fn batch<T>(
    vm: &mut Runtime,
    regex: &Value,
    origin: &Value,
    enabled: bool,
    action: impl FnOnce(&mut Runtime, Option<&Value>) -> VmResult<T>,
) -> VmResult<T> {
    if !enabled {
        return action(vm, None);
    }
    with_runner(vm, regex, true, |vm, runner| {
        let string = matches!(vm.deref(origin)?, Value::Object(reference) if matches!(vm.heap.get(reference)?, ObjectData::String(_)));
        set(
            vm,
            runner,
            TEXT,
            if string { origin.clone() } else { Value::Null },
        )?;
        action(vm, Some(runner))
    })
}
pub(super) fn find(
    vm: &mut Runtime,
    regex: &Value,
    input: &[u16],
    origin: &Value,
    beginning: usize,
    end: usize,
    start: usize,
    scan_start: usize,
    mode: u8,
    session: Option<&Value>,
) -> VmResult<Option<engine::Found>> {
    if let Some(runner) = session {
        return scan(
            vm, regex, input, origin, beginning, end, start, scan_start, mode, runner, true,
        );
    }
    let string = matches!(vm.deref(origin)?, Value::Object(reference) if matches!(vm.heap.get(reference)?, ObjectData::String(_)));
    with_runner(vm, regex, string, |vm, runner| {
        scan(
            vm, regex, input, origin, beginning, end, start, scan_start, mode, runner, false,
        )
    })
}
pub(super) fn continuation(vm: &Runtime, runner: &Value) -> Result<i32> {
    number(vm, runner, TEXT_POS)
}
fn scan(
    vm: &mut Runtime,
    regex: &Value,
    input: &[u16],
    origin: &Value,
    beginning: usize,
    end: usize,
    start: usize,
    scan_start: usize,
    mode: u8,
    runner: &Value,
    batch: bool,
) -> VmResult<Option<engine::Found>> {
    let string = matches!(vm.deref(origin)?, Value::Object(reference) if matches!(vm.heap.get(reference)?, ObjectData::String(_)));
    // RunSingleMatch(span) leaves a custom runner's runtext alone. String
    // and batch entry points own the runtext assignment and final cleanup.
    if !batch && string {
        set(vm, runner, TEXT, origin.clone())?;
    }
    let mut span_type = vm.builtin_type("System.ReadOnlySpan`1");
    span_type.generic_args = (vec![TypeHandle::builtin(3)]).into();
    let span = if string {
        vm.span_from_array(
            &span_type,
            origin.clone(),
            beginning as i32,
            Some((end - beginning) as i32),
        )?
    } else {
        origin.clone()
    };
    vm.transient_roots.push(span.clone());
    set(vm, runner, SCAN_SPAN, span.clone())?;
    initialize(
        vm,
        runner,
        regex,
        end - beginning,
        scan_start.wrapping_sub(beginning) as i32,
        mode.min(2),
    )?;
    set(
        vm,
        runner,
        TEXT_POS,
        Value::I32(start.wrapping_sub(beginning) as i32),
    )?;
    if interpreter::is_runner(vm, runner) {
        let deadline = if number(vm, runner, CHECK_TIMEOUT)? != 0 {
            let remaining = get(vm, runner, DEADLINE)?
                .as_i64()?
                .saturating_sub(time::timestamp()? / 1_000_000)
                .max(0) as u64;
            Some(crate::platform::instant_now()? + std::time::Duration::from_millis(remaining))
        } else {
            None
        };
        let result = interpreter::find(
            vm, runner, regex, input, beginning, end, start, scan_start, deadline,
        )?;
        if result.is_some() {
            check_timeout(vm, runner)?;
        }
        let rtl = number(vm, runner, OPTIONS)? & engine::RTL != 0;
        let position = result
            .as_ref()
            .map(|f| if rtl { f.start } else { f.end })
            .unwrap_or(if rtl { beginning } else { end });
        set(
            vm,
            runner,
            TEXT_POS,
            Value::I32(position.wrapping_sub(beginning) as i32),
        )?;
        if let Some(result) = result {
            for (cap, history) in result.captures.into_iter().enumerate() {
                for (start, end) in history {
                    add_capture(
                        vm,
                        runner,
                        cap as i32,
                        start.wrapping_sub(beginning) as i32,
                        end.wrapping_sub(start) as i32,
                    )?;
                }
            }
        }
    } else {
        invoke(
            vm,
            runner,
            RUNNER,
            "Scan",
            &[span_type],
            TypeHandle::builtin(1),
            &[span],
        )?;
    }
    let result = found(vm, runner, beginning, mode)?;
    if mode == 1 {
        if let Some(found) = &result {
            let matched = get(vm, runner, RUN_MATCH)?;
            set(vm, &matched, INDEX, Value::I32(found.start as i32))?;
            set(
                vm,
                &matched,
                LENGTH,
                Value::I32((found.end - found.start) as i32),
            )?;
            set(vm, &matched, SUCCESS, Value::I32(1))?;
            set(
                vm,
                &matched,
                NEXT,
                Value::I32(found.next.unwrap_or(found.end as i32)),
            )?;
        }
    }
    if result.is_some() && mode == 2 {
        set(vm, runner, RUN_MATCH, Value::Null)?;
    } else if (result.is_none() && (string || batch)) || (mode == 0 && string && !batch) {
        let matched = get(vm, runner, RUN_MATCH)?;
        set(vm, &matched, INPUT, Value::Null)?;
    }
    Ok(result)
}
fn legacy(vm: &mut Runtime, receiver: &Value, args: &[Value]) -> VmResult<Option<Value>> {
    let regex = &args[0];
    let input = &args[1];
    let units = vm.string_value(input)?;
    let begin = args[2].as_i32()?;
    let end = args[3].as_i32()?;
    let start = args[4].as_i32()?;
    let prior = args[5].as_i32()?;
    let quick = args[6].as_i32()? != 0;
    let ticks = if args.len() == 8 {
        vm.timespan_ticks(&args[7])?
    } else {
        vm.timespan_ticks(&get(vm, regex, TIMEOUT)?)?
    };
    initialize_timeout(vm, receiver, ticks)?;
    set(vm, receiver, TEXT, input.clone())?;
    initialize(
        vm,
        receiver,
        regex,
        units.len(),
        start,
        if quick { 0 } else { 2 },
    )?;
    set(vm, receiver, TEXT_START, Value::I32(start))?;
    set(vm, receiver, TEXT_END, Value::I32(end))?;
    let rtl = number(vm, regex, OPTIONS)? & engine::RTL != 0;
    if prior == 0 {
        if start == if rtl { begin } else { end } {
            return Ok(Some(empty_match(vm)?));
        }
        set(
            vm,
            receiver,
            TEXT_POS,
            Value::I32(start.wrapping_add(if rtl { -1 } else { 1 })),
        )?;
    }
    internal_scan(vm, receiver, begin, end)?;
    set(vm, receiver, TEXT, Value::Null)?;
    let result = found(vm, receiver, 0, if quick { 0 } else { 2 })?;
    if result.is_some() && quick {
        return Ok(Some(Value::Null));
    }
    if result.is_some() {
        set(vm, receiver, RUN_MATCH, Value::Null)?;
    } else {
        set(vm, &get(vm, receiver, RUN_MATCH)?, INPUT, Value::Null)?;
    }
    Ok(Some(match_object(
        vm,
        regex,
        input,
        0,
        end as usize,
        result,
    )?))
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
    p: &[&str],
    r: &str,
) -> VmResult<Option<Value>> {
    let method = e.name.as_str();
    let instance = e.signature.has_this;
    if method == ".ctor" && instance && p.is_empty() && r == "System.Void" {
        if owner == RUNNER {
            ctor(vm, &args[0])?;
        }
        return Ok(None);
    }
    if owner == FACTORY {
        return Err(unsupported(e));
    }
    if !instance {
        if method == "CharInClass" && p == ["System.Char", "System.String"] && r == "System.Boolean"
        {
            let text = vm.string_value(&args[1])?;
            return Ok(Some(Value::I32(i32::from(runner_classes::contains(
                vm,
                args[0].as_i32()? as u16,
                &text,
            )?))));
        }
        if method == "CharInSet"
            && p == ["System.Char", "System.String", "System.String"]
            && r == "System.Boolean"
        {
            let set = vm.string_value(&args[1])?;
            let categories = vm.string_value(&args[2])?;
            return Ok(Some(Value::I32(i32::from(runner_classes::old(
                vm,
                args[0].as_i32()? as u16,
                &set,
                &categories,
            )?))));
        }
        return Err(unsupported(e));
    }
    let receiver = &args[0];
    if p.is_empty() {
        if r == "System.Void" {
            match method {
                "Go" => {
                    return Err(managed("System.NotImplementedException", "RegexRunner.Go").into())
                }
                "InitTrackCount" => {}
                "CheckTimeout" => check_timeout(vm, receiver)?,
                "DoubleCrawl" => double(vm, receiver, CRAWL, CRAWL_POS)?,
                "DoubleStack" => double(vm, receiver, STACK, STACK_POS)?,
                "DoubleTrack" => double(vm, receiver, TRACK, TRACK_POS)?,
                "Uncapture" => uncapture(vm, receiver)?,
                "EnsureStorage" => {
                    let limit = number(vm, receiver, TRACK_COUNT)?.wrapping_mul(4);
                    if number(vm, receiver, STACK_POS)? < limit {
                        double(vm, receiver, STACK, STACK_POS)?;
                    }
                    if number(vm, receiver, TRACK_POS)? < limit {
                        double(vm, receiver, TRACK, TRACK_POS)?;
                    }
                }
                _ => return Err(unsupported(e)),
            }
            return Ok(None);
        }
        if method == "FindFirstChar" && r == "System.Boolean" {
            return Err(managed(
                "System.NotImplementedException",
                "RegexRunner.FindFirstChar",
            )
            .into());
        }
        if method == "Popcrawl" && r == "System.Int32" {
            return Ok(Some(Value::I32(pop(vm, receiver)?)));
        }
        if method == "Crawlpos" && r == "System.Int32" {
            return Ok(Some(Value::I32(
                length(vm, &get(vm, receiver, CRAWL)?)?
                    .wrapping_sub(number(vm, receiver, CRAWL_POS)?),
            )));
        }
    }
    if p == ["System.Int32"] {
        let cap = args[1].as_i32()?;
        if method == "Crawl" && r == "System.Void" {
            crawl(vm, receiver, cap)?;
            return Ok(None);
        }
        if method == "IsMatched" && r == "System.Boolean" {
            return Ok(Some(Value::I32(i32::from(matched(vm, receiver, cap)?))));
        }
        if matches!(method, "MatchIndex" | "MatchLength") && r == "System.Int32" {
            return Ok(Some(Value::I32(last_capture(
                vm,
                receiver,
                cap,
                usize::from(method == "MatchLength"),
            )?)));
        }
    }
    if p == ["System.Int32", "System.Int32", "System.Int32"] {
        if method == "Capture" && r == "System.Void" {
            capture_match(
                vm,
                receiver,
                args[1].as_i32()?,
                args[2].as_i32()?,
                args[3].as_i32()?,
            )?;
            return Ok(None);
        }
        if matches!(method, "IsBoundary" | "IsECMABoundary") && r == "System.Boolean" {
            let input = vm.string_value(&get(vm, receiver, TEXT)?)?;
            let index = args[1].as_i32()?;
            let start = args[2].as_i32()?;
            let end = args[3].as_i32()?;
            let at = |index: i32| {
                input.get(index as usize).copied().ok_or_else(|| {
                    managed("System.IndexOutOfRangeException", "Regex boundary index")
                })
            };
            let ecma = method == "IsECMABoundary";
            let left = index > start && runner_classes::word(at(index.wrapping_sub(1))?, ecma);
            let right = index < end && runner_classes::word(at(index)?, ecma);
            return Ok(Some(Value::I32(i32::from(left != right))));
        }
    }
    if method == "TransferCapture"
        && p == [
            "System.Int32",
            "System.Int32",
            "System.Int32",
            "System.Int32",
        ]
        && r == "System.Void"
    {
        transfer(
            vm,
            receiver,
            args[1].as_i32()?,
            args[2].as_i32()?,
            args[3].as_i32()?,
            args[4].as_i32()?,
        )?;
        return Ok(None);
    }
    if method == "Scan" {
        if p == [CHAR_SPAN] && r == "System.Void" {
            base_scan(vm, receiver, &args[1])?;
            return Ok(None);
        }
        if r == MATCH
            && (p
                == [
                    REGEX,
                    "System.String",
                    "System.Int32",
                    "System.Int32",
                    "System.Int32",
                    "System.Int32",
                    "System.Boolean",
                ]
                || p == [
                    REGEX,
                    "System.String",
                    "System.Int32",
                    "System.Int32",
                    "System.Int32",
                    "System.Int32",
                    "System.Boolean",
                    "System.TimeSpan",
                ])
        {
            return legacy(vm, receiver, &args[1..]);
        }
    }
    Err(unsupported(e))
}
