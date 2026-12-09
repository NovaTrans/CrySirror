use super::*;

pub(super) fn regex_operation(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[&str],
    r: &str,
) -> VmResult<Option<Value>> {
    let method = e.name.as_str();
    let instance = e.signature.has_this;
    let output = match method {
        "Match" => MATCH,
        "Matches" => MATCHES,
        "IsMatch" => "System.Boolean",
        "Count" => "System.Int32",
        "Replace" => "System.String",
        "Split" => "System.String[]",
        _ => return Err(unsupported(e)),
    };
    if r != output {
        return Err(unsupported(e));
    }
    let special = method == "Replace";
    // Bind a real overload before reading managed input or creating a cached
    // regex. A same-named MemberRef with extra arguments is not that API.
    if instance {
        let required = if special { 2 } else { 1 };
        let optional = match method {
            "Match" | "Replace" | "Split" => 2,
            "IsMatch" | "Matches" => 1,
            _ => 0,
        };
        if p.len() < required || p.len() > required + optional {
            return Err(unsupported(e));
        }
    }
    let (regex, input, tail, extras) = if instance {
        if p.first() != Some(&"System.String") {
            return Err(unsupported(e));
        }
        let extras = if special {
            if !matches!(p.get(1), Some(&"System.String") | Some(&EVALUATOR)) {
                return Err(unsupported(e));
            }
            2
        } else {
            1
        };
        if !p[extras..].iter().all(|x| *x == "System.Int32") {
            return Err(unsupported(e));
        }
        (
            args[0].clone(),
            args[1].clone(),
            &args[extras + 1..],
            extras,
        )
    } else {
        if p.len() < 2 || p[..2] != ["System.String", "System.String"] {
            return Err(unsupported(e));
        }
        let extras = if special {
            if !matches!(p.get(2), Some(&"System.String") | Some(&EVALUATOR)) {
                return Err(unsupported(e));
            }
            3
        } else {
            2
        };
        if !(p[extras..].is_empty()
            || p[extras..] == [OPTIONS_TYPE]
            || p[extras..] == [OPTIONS_TYPE, "System.TimeSpan"])
        {
            return Err(unsupported(e));
        }
        let default = if p.len() == extras + 1 {
            Some(defaults::get(vm)?)
        } else {
            None
        };
        let options = if p.len() > extras {
            args[extras].as_i32()?
        } else {
            0
        };
        string_arg(vm, &args[1], "pattern")?;
        engine::validate_options(options)?;
        let ticks = if let Some(ticks) = default {
            validate_timeout_ticks(ticks)?
        } else {
            timeout(vm, args.get(extras + 1))?
        };
        let regex = create(vm, args[1].clone(), options, ticks, None)?;
        (regex, args[0].clone(), &[][..], extras)
    };
    let units = string_arg(vm, &input, "input")?;
    let options = number(vm, &regex, OPTIONS)?;
    let default_start = if options & engine::RTL != 0 {
        units.len()
    } else {
        0
    };
    let max_tail = if matches!(method, "Match" | "Replace" | "Split") {
        2
    } else if matches!(method, "IsMatch" | "Matches") {
        1
    } else {
        0
    };
    if tail.len() > max_tail {
        return Err(unsupported(e));
    }
    if matches!(method, "Match" | "Matches" | "IsMatch" | "Count") {
        let start = if let Some(start) = tail.first() {
            start.as_i32()?
        } else {
            default_start as i32
        };
        let (begin, end) =
            checked_region(&units, start, tail.get(1).map(Value::as_i32).transpose()?)?;
        let mut start = if tail.len() == 2 && options & engine::RTL != 0 {
            end
        } else {
            start as usize
        };
        if method == "Matches" {
            let value = collection(vm, MATCHES, MATCH, vec![], regex)?;
            for (key, value_field) in [
                (INPUT, input),
                (BEGIN, Value::I32(begin as i32)),
                (END, Value::I32(end as i32)),
                (NEXT, Value::I32(start as i32)),
                (SCAN_START, Value::I32(start as i32)),
                (STATE, Value::I32(0)),
            ] {
                set(vm, &value, key, value_field)?
            }
            return Ok(Some(value));
        }
        return runner::batch(vm, &regex, &input, method == "Count", |vm, session| {
            let mut count = 0usize;
            let mut anchor = start;
            loop {
                let found = find(
                    vm,
                    &regex,
                    &units,
                    &input,
                    begin,
                    end,
                    start,
                    anchor,
                    if method == "IsMatch" {
                        0
                    } else if method == "Count" {
                        1
                    } else {
                        2
                    },
                    session,
                )?;
                if method == "IsMatch" {
                    return Ok(Some(Value::I32(i32::from(found.is_some()))));
                }
                if method == "Match" {
                    return Ok(Some(match_object(vm, &regex, &input, begin, end, found)?));
                }
                let Some(found) = found else { break };
                count += 1;
                let next = next_start(options, &found, begin, end);
                let Some(next) = next else { break };
                anchor = continuation_start(options, &found);
                start = next;
            }
            if method == "Count" {
                return Ok(Some(Value::I32(
                    i32::try_from(count).map_err(|_| range("count"))?,
                )));
            }
            Err(unsupported(e))
        });
    }
    let limit = if let Some(n) = tail.first() {
        n.as_i32()?
    } else {
        -1
    };
    if method == "Replace" && limit < -1 || method == "Split" && limit < 0 && !tail.is_empty() {
        return Err(range("count").into());
    }
    let start = tail
        .get(1)
        .map(Value::as_i32)
        .transpose()?
        .unwrap_or(default_start as i32);
    checked_region(&units, start, None)?;
    let replacement_value = if special { Some(args[2].clone()) } else { None };
    let evaluator = special && p[extras - 1] == EVALUATOR;
    let template = if let Some(value) = &replacement_value {
        if matches!(value, Value::Null) {
            return Err(null(if evaluator {
                "evaluator"
            } else {
                "replacement"
            })
            .into());
        }
        if evaluator {
            None
        } else {
            Some(string_arg(vm, value, "replacement")?)
        }
    } else {
        None
    };
    if method == "Replace" && limit == 0 {
        return Ok(Some(input));
    }
    if method == "Split" && limit == 1 {
        return Ok(Some(array(vm, TypeHandle::builtin(14), vec![input])?));
    }
    let maximum = if method == "Split" {
        if limit <= 0 {
            usize::MAX
        } else {
            limit as usize - 1
        }
    } else if limit < 0 {
        usize::MAX
    } else {
        limit as usize
    };
    let (matches, replacements) = runner::batch(vm, &regex, &input, true, |vm, session| {
        let mut matches = Vec::new();
        let mut replacements = Vec::new();
        let mut at = start as usize;
        let mut anchor = at;
        while matches.len() < maximum {
            let Some(mut found) = find(
                vm,
                &regex,
                &units,
                &input,
                0,
                units.len(),
                at,
                anchor,
                if evaluator { 2 } else { 3 },
                session,
            )?
            else {
                break;
            };
            let matched = match_object(vm, &regex, &input, 0, units.len(), Some(found.clone()))?;
            if special {
                let piece = if evaluator {
                    let result = vm
                        .async_invoke_delegate(
                            replacement_value.clone().unwrap(),
                            vec![matched.clone()],
                        )?
                        .unwrap_or(Value::Null);
                    if matches!(result, Value::Null) {
                        vec![]
                    } else {
                        vm.string_value(&result)?
                    }
                } else {
                    replacement(vm, &matched, template.as_ref().unwrap())?
                };
                replacements.push(piece);
            }
            if let Some(runner) = session {
                found.next = Some(runner::continuation(vm, runner)?);
            }
            let next = next_start(options, &found, 0, units.len());
            anchor = continuation_start(options, &found);
            matches.push((found, matched));
            if let Some(next) = next {
                at = next
            } else {
                break;
            }
        }
        Ok((matches, replacements))
    })?;
    if method == "Replace" {
        let mut ordered = matches.into_iter().zip(replacements).collect::<Vec<_>>();
        ordered.sort_by_key(|((m, _), _)| m.start);
        let mut output = Vec::new();
        let mut last = 0;
        for ((matched, _), piece) in ordered {
            output.extend_from_slice(&units[last..matched.start]);
            output.extend(piece);
            last = matched.end
        }
        output.extend_from_slice(&units[last..]);
        return Ok(Some(text(vm, &output)?));
    }
    let mut output = Vec::new();
    if options & engine::RTL != 0 {
        let mut last = units.len();
        for (found, _) in matches {
            output.push(text(vm, &units[found.end..last])?);
            for captures in found.captures.iter().skip(1) {
                if let Some(&(start, end)) = captures.last() {
                    output.push(text(vm, &units[start..end])?);
                }
            }
            last = found.start;
        }
        output.push(text(vm, &units[..last])?);
        output.reverse();
    } else {
        let mut last = 0;
        for (found, _) in matches {
            output.push(text(vm, &units[last..found.start])?);
            for captures in found.captures.iter().skip(1) {
                if let Some(&(start, end)) = captures.last() {
                    output.push(text(vm, &units[start..end])?);
                }
            }
            last = found.end;
        }
        output.push(text(vm, &units[last..])?);
    }
    Ok(Some(array(vm, TypeHandle::builtin(14), output)?))
}

fn ensure_matches(vm: &mut Runtime, collection: &Value, index: Option<usize>) -> VmResult<()> {
    while number(vm, collection, STATE)? == 0 {
        let mut data = values(vm, collection)?;
        if index.is_some_and(|index| data.len() > index) {
            break;
        }
        let regex = get(vm, collection, OWNER)?;
        let input = get(vm, collection, INPUT)?;
        let units = vm.string_value(&input)?;
        let begin = number(vm, collection, BEGIN)? as usize;
        let end = number(vm, collection, END)? as usize;
        let start = number(vm, collection, NEXT)? as usize;
        let anchor = number(vm, collection, SCAN_START)? as usize;
        let Some(found) = find(
            vm, &regex, &units, &input, begin, end, start, anchor, 2, None,
        )?
        else {
            set(vm, collection, STATE, Value::I32(1))?;
            break;
        };
        let options = number(vm, &regex, OPTIONS)?;
        let next = next_start(options, &found, begin, end);
        let anchor = continuation_start(options, &found);
        set(vm, collection, SCAN_START, Value::I32(anchor as i32))?;
        data.push(match_object(vm, &regex, &input, begin, end, Some(found))?);
        let ty = vm.builtin_type(MATCH);
        let data = array(vm, ty, data)?;
        set(vm, collection, DATA, data)?;
        if let Some(next) = next {
            set(vm, collection, NEXT, Value::I32(next as i32))?
        } else {
            set(vm, collection, STATE, Value::I32(1))?
        }
    }
    Ok(())
}
fn enumerator(
    vm: &mut Runtime,
    owner: Value,
    data: Value,
    element: TypeHandle,
    mode: i32,
) -> Result<Value> {
    let mut ty = vm.builtin_type(ENUMERATOR);
    ty.generic_args = (vec![element]).into();
    object_type(
        vm,
        ty,
        &[
            (OWNER, owner),
            (DATA, data),
            (MODE, Value::I32(mode)),
            (INDEX, Value::I32(-1)),
        ],
    )
}
pub(super) fn collection_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
    p: &[&str],
    r: &str,
) -> VmResult<Option<Value>> {
    if !e.signature.has_this {
        return Err(unsupported(e));
    }
    let receiver = &args[0];
    let method = e.name.as_str();
    if owner == ENUMERATOR {
        let collection = get(vm, receiver, OWNER)?;
        let ty = vm.value_type(&collection)?;
        let kind = vm.base_type_name(&ty)?;
        let mode = number(vm, receiver, MODE)?;
        let index = number(vm, receiver, INDEX)?;
        if method == "MoveNext" && p.is_empty() && r == "System.Boolean" {
            let next = index.saturating_add(1);
            if kind == MATCHES {
                ensure_matches(vm, &collection, Some(next as usize))?
            }
            let data = if mode == 1 {
                values(vm, receiver)?
            } else {
                values(vm, &collection)?
            };
            let next = next.min(data.len() as i32);
            set(vm, receiver, INDEX, Value::I32(next))?;
            return Ok(Some(Value::I32(i32::from(next < data.len() as i32))));
        }
        if method == "get_Current" && p.is_empty() {
            let enumerator_type = vm.value_type(receiver)?;
            let element = enumerator_type
                .generic_args
                .first()
                .ok_or_else(|| invalid("Regex enumerator element type"))?;
            if r != "System.Object" && r != vm.type_name(element)? {
                return Err(unsupported(e));
            }
            let data = if mode == 1 {
                values(vm, receiver)?
            } else {
                values(vm, &collection)?
            };
            if index < 0 || index as usize >= data.len() {
                return Err(managed(
                    "System.InvalidOperationException",
                    "Enumeration has not started or has finished.",
                )
                .into());
            }
            if kind == GROUPS && mode == 0 {
                return Ok(Some(group_lookup(vm, &collection, &Value::I32(index))?));
            }
            let value = data[index as usize].clone();
            return Ok(Some(if r == "System.Object" {
                vm.box_for_type(value, element)?
            } else {
                value
            }));
        }
        if method == "Reset" && p.is_empty() && r == "System.Void" {
            set(vm, receiver, INDEX, Value::I32(-1))?;
            return Ok(None);
        }
        if method == "Dispose" && p.is_empty() && r == "System.Void" {
            return Ok(None);
        }
        return Err(unsupported(e));
    }
    let item = match owner {
        MATCHES => MATCH,
        GROUPS => GROUP,
        _ => CAPTURE,
    };
    if p.is_empty() {
        match (method, r) {
            ("get_IsReadOnly" | "get_IsFixedSize", "System.Boolean") => {
                return Ok(Some(Value::I32(1)))
            }
            ("get_IsSynchronized", "System.Boolean") => return Ok(Some(Value::I32(0))),
            ("get_SyncRoot", "System.Object") => return Ok(Some(receiver.clone())),
            ("GetEnumerator", _) => {
                let pair = vm.base_type_name(&e.owner)?
                    == "System.Collections.Generic.IEnumerable`1"
                    && e.owner.generic_args.first().is_some_and(|t| {
                        vm.base_type_name(t)
                            .is_ok_and(|n| n == "System.Collections.Generic.KeyValuePair`2")
                    });
                if owner == GROUPS && pair {
                    let element = e.owner.generic_args[0].clone();
                    if r != format!(
                        "System.Collections.Generic.IEnumerator`1[{}]",
                        vm.type_name(&element)?
                    ) {
                        return Err(unsupported(e));
                    }
                    let mut pairs = Vec::new();
                    for group in group_view(vm, receiver)? {
                        let name = get(vm, &group, NAME)?;
                        pairs.push(vm.ordered_pair(&element, name, group));
                    }
                    let data = array(vm, element.clone(), pairs)?;
                    return Ok(Some(enumerator(vm, receiver.clone(), data, element, 1)?));
                }
                let element = vm.builtin_type(item);
                if r != "System.Collections.IEnumerator"
                    && r != format!("System.Collections.Generic.IEnumerator`1[{item}]")
                {
                    return Err(unsupported(e));
                }
                return Ok(Some(enumerator(
                    vm,
                    receiver.clone(),
                    Value::Null,
                    element,
                    0,
                )?));
            }
            ("get_Keys", "System.Collections.Generic.IEnumerable`1[System.String]")
                if owner == GROUPS =>
            {
                let mut keys = Vec::new();
                for group in group_view(vm, receiver)? {
                    keys.push(get(vm, &group, NAME)?)
                }
                return Ok(Some(array(vm, TypeHandle::builtin(14), keys)?));
            }
            (
                "get_Values",
                "System.Collections.Generic.IEnumerable`1[System.Text.RegularExpressions.Group]",
            ) if owner == GROUPS => {
                let groups = group_view(vm, receiver)?;
                let element = vm.builtin_type(GROUP);
                return Ok(Some(array(vm, element, groups)?));
            }
            _ => {}
        }
    }
    if owner == GROUPS && matches!(method, "ContainsKey" | "TryGetValue") {
        let valid = if method == "ContainsKey" {
            p == ["System.String"]
        } else {
            p == ["System.String", "System.Text.RegularExpressions.Group&"]
        };
        if !valid || r != "System.Boolean" {
            return Err(unsupported(e));
        }
        let data = values(vm, receiver)?;
        let index = group_index(vm, &data, &args[1])?;
        if method == "TryGetValue" {
            let Value::ByRef(address) = &args[2] else {
                return Err(invalid("Regex TryGetValue output").into());
            };
            vm.write_byref(
                address,
                index.map(|n| data[n].clone()).unwrap_or(Value::Null),
            )?;
        }
        return Ok(Some(Value::I32(i32::from(index.is_some()))));
    }
    if method == "get_Item"
        && (p == ["System.Int32"] || owner == GROUPS && p == ["System.String"])
        && (r == item || r == "System.Object")
    {
        if owner == GROUPS {
            return Ok(Some(group_lookup(vm, receiver, &args[1])?));
        }
        let n = args[1].as_i32()?;
        if n < 0 {
            return Err(range("i").into());
        }
        if owner == MATCHES {
            ensure_matches(vm, receiver, Some(n as usize))?
        }
        let data = values(vm, receiver)?;
        return data
            .get(n as usize)
            .cloned()
            .map(Some)
            .ok_or_else(|| range("i").into());
    }
    if matches!(
        method,
        "Add" | "Clear" | "Remove" | "RemoveAt" | "Insert" | "set_Item"
    ) {
        let valid = match method {
            "Clear" => p.is_empty() && r == "System.Void",
            "Add" => {
                p.len() == 1
                    && (p[0] == item || p[0] == "System.Object")
                    && matches!(r, "System.Void" | "System.Int32")
            }
            "Remove" => {
                p.len() == 1
                    && (p[0] == item || p[0] == "System.Object")
                    && matches!(r, "System.Void" | "System.Boolean")
            }
            "RemoveAt" => p == ["System.Int32"] && r == "System.Void",
            "Insert" | "set_Item" => {
                p.len() == 2
                    && p[0] == "System.Int32"
                    && (p[1] == item || p[1] == "System.Object")
                    && r == "System.Void"
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        return Err(managed("System.NotSupportedException", "Collection is read-only.").into());
    }
    let count = method == "get_Count" && p.is_empty() && r == "System.Int32";
    let copy = method == "CopyTo"
        && p.len() == 2
        && (p[0] == "System.Array" || p[0] == format!("{item}[]"))
        && p[1] == "System.Int32"
        && r == "System.Void";
    let search = matches!(method, "Contains" | "IndexOf")
        && p.len() == 1
        && (p[0] == item || p[0] == "System.Object")
        && r == if method == "Contains" {
            "System.Boolean"
        } else {
            "System.Int32"
        };
    if !count && !copy && !search {
        return Err(unsupported(e));
    }
    if owner == MATCHES {
        ensure_matches(vm, receiver, None)?
    }
    let data = if owner == GROUPS {
        group_view(vm, receiver)?
    } else {
        values(vm, receiver)?
    };
    if method == "get_Count" && p.is_empty() && r == "System.Int32" {
        return Ok(Some(Value::I32(data.len() as i32)));
    }
    if method == "CopyTo"
        && p.len() == 2
        && (p[0] == "System.Array" || p[0] == format!("{item}[]"))
        && p[1] == "System.Int32"
        && r == "System.Void"
    {
        if matches!(args[1], Value::Null) {
            return Err(null("array").into());
        }
        let element = vm.builtin_type(item);
        let source = array(vm, element, data)?;
        vm.array_copy_into(source.as_object()?, args[1].as_object()?, args[2].as_i32()?)?;
        return Ok(None);
    }
    if matches!(method, "Contains" | "IndexOf")
        && p.len() == 1
        && (p[0] == item || p[0] == "System.Object")
        && r == if method == "Contains" {
            "System.Boolean"
        } else {
            "System.Int32"
        }
    {
        let found = data.iter().position(|v| v == &args[1]);
        return Ok(Some(Value::I32(if method == "Contains" {
            i32::from(found.is_some())
        } else {
            found.map(|i| i as i32).unwrap_or(-1)
        })));
    }
    Err(unsupported(e))
}
