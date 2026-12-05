use super::*;

impl Runtime {
    pub(crate) fn arr_empty(&mut self, element: &TypeHandle) -> Result<Value> {
        let key = field(element, EMPTY);
        if let Some(v) = self.statics.get(&key) {
            return Ok(v.clone());
        }
        let value = Value::Object(self.make_array(element.clone(), vec![])?);
        self.statics.insert(key, value.clone());
        Ok(value)
    }
    pub(super) fn arr_new(&mut self, element: &TypeHandle, count: usize) -> Result<ObjectRef> {
        let default = self.default_value(element)?;
        self.heap
            .check_array_allocation_for_type(element, count, 1, &default)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .map_err(|_| managed("System.OutOfMemoryException", "array allocation"))?;
        values.resize(count, default);
        self.make_array(element.clone(), values)
    }
    pub(super) fn arr_generic_info(
        &mut self,
        value: &Value,
        element: &TypeHandle,
    ) -> VmResult<ArrayInfo> {
        let info = self.arr_info(value, "array")?;
        if info.lengths.len() != 1 || info.lower != [0] {
            return Err(mismatch().into());
        }
        if !self.array_reduced_type_match(&info.element, element)?
            && (self.is_value_type(&info.element)?
                || self.is_value_type(element)?
                || !self.type_assignable(&info.element, element)?)
        {
            return Err(mismatch().into());
        }
        Ok(info)
    }
    pub(super) fn arr_algorithm_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if e.name == "get_MaxLength" {
            if !self.arr_signature(e, args, false, 0, &[], &ty(8)) {
                return Err(unsupported(e));
            }
            return Ok(Some(Value::I32(0x7fff_ffc7)));
        }
        if e.name == "Sort" || e.name == "BinarySearch" {
            return self.arr_sort_api(e, args);
        }
        let generic = e.method_args.len();
        let element = e
            .method_args
            .first()
            .cloned()
            .unwrap_or_else(|| TypeHandle::builtin(28));
        let array = if generic > 0 {
            Shape::Vector(element.clone())
        } else {
            Shape::Ty(self.builtin_type(ARRAY))
        };
        match e.name.as_str() {
            "Empty" => {
                if generic != 1 || !self.arr_signature(e, args, false, 1, &[], &array) {
                    return Err(unsupported(e));
                }
                self.arr_empty(&element).map(Some).map_err(Into::into)
            }
            "Resize" => {
                if generic != 1
                    || !self.arr_signature(
                        e,
                        args,
                        false,
                        1,
                        &[Shape::ArrayRef(element.clone()), ty(8)],
                        &ty(1),
                    )
                {
                    return Err(unsupported(e));
                }
                let count = args[1].as_i32()?;
                if count < 0 {
                    return Err(self.arr_range_error("newSize"));
                }
                let address = match &args[0] {
                    Value::ByRef(r) => r,
                    _ => return Err(unsupported(e)),
                };
                let old = self.read_byref(address)?;
                self.transient_roots.push(old.clone());
                let info = if matches!(old, Value::Null) {
                    None
                } else {
                    Some(self.arr_generic_info(&old, &element)?)
                };
                if info.as_ref().is_some_and(|i| i.len == count as usize) {
                    return Ok(None);
                }
                let object = self.arr_new(&element, count as usize)?;
                self.transient_roots.push(Value::Object(object));
                if let Some(info) = info {
                    for i in 0..info.len.min(count as usize) {
                        self.arr_tick()?;
                        let v = self.arr_get(info.object, i, &element)?;
                        self.arr_put(object, i, v)?;
                    }
                }
                self.write_byref(address, Value::Object(object))?;
                Ok(None)
            }
            "AsReadOnly" => {
                let ret = Shape::Ty(self.arr_type(
                    "System.Collections.ObjectModel.ReadOnlyCollection`1",
                    std::slice::from_ref(&element),
                ));
                if generic != 1 || !self.arr_signature(e, args, false, 1, &[array], &ret) {
                    return Err(unsupported(e));
                }
                let info = self.arr_generic_info(&args[0], &element)?;
                let key = field(&element, EMPTY + 1);
                if info.len == 0 {
                    if let Some(v) = self.statics.get(&key) {
                        return Ok(Some(v.clone()));
                    }
                }
                let value = self.array_readonly_wrapper(info.object, &element)?;
                if info.len == 0 {
                    self.statics.insert(key, value.clone());
                }
                Ok(Some(value))
            }
            "Reverse" => {
                let params = match args.len() {
                    1 => vec![array],
                    3 => vec![array, ty(8), ty(8)],
                    _ => return Err(unsupported(e)),
                };
                if generic > 1 || !self.arr_signature(e, args, false, generic, &params, &ty(1)) {
                    return Err(unsupported(e));
                }
                let info = if generic == 1 {
                    self.arr_generic_info(&args[0], &element)?
                } else {
                    self.arr_info(&args[0], "array")?
                };
                let start = if args.len() == 3 {
                    i64::from(args[1].as_i32()?)
                } else {
                    info.lower[0] as i64
                };
                let count = if args.len() == 3 {
                    i64::from(args[2].as_i32()?)
                } else {
                    info.len as i64
                };
                let (start, count) =
                    self.arr_algorithm_range(&info, start, count, "index", "length", false)?;
                if info.lengths.len() != 1 {
                    return Err(rank().into());
                }
                for i in 0..count / 2 {
                    self.arr_tick()?;
                    self.arr_swap(info.object, None, start + i, start + count - 1 - i)?;
                }
                Ok(None)
            }
            "Fill" => {
                let params = match args.len() {
                    2 => vec![array, Shape::Ty(element.clone())],
                    4 => vec![array, Shape::Ty(element.clone()), ty(8), ty(8)],
                    _ => return Err(unsupported(e)),
                };
                if generic != 1 || !self.arr_signature(e, args, false, 1, &params, &ty(1)) {
                    return Err(unsupported(e));
                }
                let info = self.arr_generic_info(&args[0], &element)?;
                let start = if args.len() == 4 {
                    args[2].as_i32()?
                } else {
                    0
                };
                let count = if args.len() == 4 {
                    args[3].as_i32()?
                } else {
                    info.len as i32
                };
                if start < 0 || start as usize > info.len {
                    return Err(self.arr_range_error("startIndex"));
                }
                if count < 0 || count as usize > info.len - start as usize {
                    return Err(self.arr_range_error("count"));
                }
                for i in start as usize..start as usize + count as usize {
                    self.arr_tick()?;
                    self.arr_put(info.object, i, args[1].clone())?;
                }
                Ok(None)
            }
            "IndexOf" | "LastIndexOf" => {
                let mut params = vec![
                    array,
                    if generic == 1 {
                        Shape::Ty(element.clone())
                    } else {
                        ty(28)
                    },
                ];
                if !(2..=4).contains(&args.len()) || generic > 1 {
                    return Err(unsupported(e));
                }
                for _ in 2..args.len() {
                    params.push(ty(8));
                }
                if !self.arr_signature(e, args, false, generic, &params, &ty(8)) {
                    return Err(unsupported(e));
                }
                let info = if generic == 1 {
                    self.arr_generic_info(&args[0], &element)?
                } else {
                    self.arr_info(&args[0], "array")?
                };
                let reverse = e.name == "LastIndexOf";
                let lb = info.lower[0] as i64;
                let start = if args.len() > 2 {
                    i64::from(args[2].as_i32()?)
                } else if reverse {
                    lb + info.len as i64 - 1
                } else {
                    lb
                };
                let count = if args.len() > 3 {
                    i64::from(args[3].as_i32()?)
                } else if reverse {
                    if generic == 1 && info.len == 0 {
                        0
                    } else {
                        start - lb + 1
                    }
                } else {
                    info.len as i64 - (start - lb)
                };
                if reverse && info.len == 0 {
                    if generic == 1 {
                        if start != -1 && start != 0 {
                            return Err(self.arr_range_error("startIndex"));
                        }
                        if count != 0 {
                            return Err(self.arr_range_error("count"));
                        }
                    }
                    return Ok(Some(Value::I32((lb as i32).wrapping_sub(1))));
                }
                if !reverse && info.lengths.len() != 1 {
                    return Err(rank().into());
                }
                if start < lb
                    || start > lb + info.len as i64
                    || reverse && start >= lb + info.len as i64
                {
                    return Err(self.arr_range_error("startIndex"));
                }
                if count < 0 {
                    return Err(self.arr_range_error("count"));
                }
                if reverse && count > start - lb + 1 {
                    return Err(self.arr_range_error(if generic == 1 {
                        "count"
                    } else {
                        "endIndex"
                    }));
                }
                if !reverse && count > info.len as i64 - (start - lb) {
                    return Err(self.arr_range_error("count"));
                }
                if info.lengths.len() != 1 {
                    return Err(rank().into());
                }
                let search_type = if generic == 1 {
                    &element
                } else {
                    &info.element
                };
                let found = self.arr_find_equal(
                    &info,
                    search_type,
                    &args[1],
                    (start - lb) as usize,
                    count as usize,
                    reverse,
                    generic == 1,
                )?;
                Ok(Some(Value::I32(if found < 0 {
                    (lb as i32).wrapping_sub(1)
                } else {
                    found.wrapping_add(lb as i32)
                })))
            }
            "Exists" | "Find" | "FindAll" | "FindIndex" | "FindLast" | "FindLastIndex"
            | "ForEach" | "TrueForAll" | "ConvertAll" => self.arr_delegate_api(e, args),
            _ => Err(unsupported(e)),
        }
    }
    pub(super) fn arr_algorithm_range(
        &mut self,
        info: &ArrayInfo,
        start: i64,
        count: i64,
        start_name: &str,
        count_name: &str,
        count_range: bool,
    ) -> VmResult<(usize, usize)> {
        let offset = start - info.lower[0] as i64;
        if offset < 0 {
            return Err(self.arr_range_error(start_name));
        }
        if count < 0 {
            return Err(self.arr_range_error(count_name));
        }
        if offset > info.len as i64 || count > info.len as i64 - offset {
            return Err(if count_range {
                self.arr_range_error(count_name)
            } else {
                argument().into()
            });
        }
        Ok((offset as usize, count as usize))
    }
    pub(in crate::runtime) fn arr_object_equal(
        &mut self,
        left: Value,
        right: &Value,
    ) -> VmResult<bool> {
        if matches!(left, Value::Null) {
            return Ok(matches!(right, Value::Null));
        }
        let owner = self.builtin_type("System.Object");
        let ext = ExternalMethod {
            owner,
            name: "Equals".into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                calling_convention: 0,
                sentinel: None,
                generic_arity: 0,
                params: vec![TypeSig::Object],
                return_type: TypeSig::Bool,
            },
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        };
        let actual = self.value_type(&left)?;
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(ext)), &left)?;
        if !actual.is_builtin()
            && !self.is_value_type(&actual)?
            && matches!(&target,CallTarget::External(e) if self.base_type_name(&e.owner).ok().as_deref()==Some("System.Object"))
        {
            return Ok(left == *right);
        }
        self.linq_interface(
            left,
            "System.Object",
            vec![],
            "Equals",
            vec![TypeSig::Object],
            TypeSig::Bool,
            std::slice::from_ref(right),
        )?
        .ok_or_else(|| invalid("Object.Equals returned void"))?
        .as_i32()
        .map(|n| n != 0)
        .map_err(Into::into)
    }
    pub(super) fn arr_find_equal(
        &mut self,
        info: &ArrayInfo,
        element: &TypeHandle,
        value: &Value,
        start: usize,
        count: usize,
        reverse: bool,
        generic: bool,
    ) -> VmResult<i32> {
        for offset in 0..count {
            self.arr_tick()?;
            let i = if reverse {
                start - offset
            } else {
                start + offset
            };
            let item = self.arr_get(info.object, i, element)?;
            let mark = self.transient_roots.len();
            self.transient_roots.push(item.clone());
            let found = if generic && *element != TypeHandle::builtin(28) {
                self.linq_equal(element, &item, value, &Value::Null)
            } else {
                let boxed = self.box_for_type(item, element)?;
                self.transient_roots.push(boxed.clone());
                self.arr_object_equal(boxed, value)
            };
            self.transient_roots.truncate(mark);
            if found? {
                return Ok(i as i32);
            }
        }
        Ok(-1)
    }
    pub(super) fn arr_delegate_api(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let convert = e.name == "ConvertAll";
        let arity = if convert { 2 } else { 1 };
        if e.method_args.len() != arity {
            return Err(unsupported(e));
        }
        let element = e.method_args[0].clone();
        let output = if convert {
            e.method_args[1].clone()
        } else {
            element.clone()
        };
        let indexed = matches!(e.name.as_str(), "FindIndex" | "FindLastIndex");
        let action = e.name == "ForEach";
        let delegate = self.arr_type(
            if convert {
                "System.Converter`2"
            } else if action {
                "System.Action`1"
            } else {
                "System.Predicate`1"
            },
            if convert {
                &e.method_args
            } else {
                std::slice::from_ref(&element)
            },
        );
        let mut params = vec![Shape::Vector(element.clone())];
        if !(2..=if indexed { 4 } else { 2 }).contains(&args.len()) {
            return Err(unsupported(e));
        }
        for _ in 2..args.len() {
            params.push(ty(8));
        }
        params.push(Shape::Ty(delegate));
        let ret = if convert || e.name == "FindAll" {
            Shape::Vector(output.clone())
        } else if indexed {
            ty(8)
        } else if action {
            ty(1)
        } else if matches!(e.name.as_str(), "Exists" | "TrueForAll") {
            ty(2)
        } else {
            Shape::Ty(element.clone())
        };
        if !self.arr_signature(e, args, false, arity, &params, &ret) {
            return Err(unsupported(e));
        }
        let info = self.arr_generic_info(&args[0], &element)?;
        let callback = args.last().unwrap();
        let reverse = matches!(e.name.as_str(), "FindLast" | "FindLastIndex");
        let start = if indexed && args.len() > 2 {
            args[1].as_i32()?
        } else if reverse {
            info.len as i32 - 1
        } else {
            0
        };
        let count = if indexed && args.len() > 3 {
            args[2].as_i32()?
        } else if reverse {
            start + 1
        } else {
            info.len as i32 - start
        };
        let null_callback = matches!(callback, Value::Null);
        if null_callback && (reverse || !indexed) {
            return Err(self.completion_parameter_error(
                "System.ArgumentNullException",
                if convert {
                    "converter"
                } else if action {
                    "action"
                } else {
                    "match"
                },
            ));
        }
        if indexed {
            if if reverse {
                info.len == 0 && start != -1
                    || info.len != 0 && (start < 0 || start as usize >= info.len)
            } else {
                start < 0 || start as usize > info.len
            } {
                return Err(self.arr_range_error("startIndex"));
            }
            if count < 0
                || if reverse {
                    count > start + 1
                } else {
                    count as usize > info.len - start as usize
                }
            {
                return Err(self.arr_range_error("count"));
            }
        }
        if null_callback {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "match"));
        }
        let destination = if convert {
            let object = self.arr_new(&output, info.len)?;
            self.transient_roots.push(Value::Object(object));
            Some(object)
        } else {
            None
        };
        let mut found = Vec::new();
        for offset in 0..count as usize {
            self.arr_tick()?;
            let i = if reverse {
                start as usize - offset
            } else {
                start as usize + offset
            };
            let item = self.arr_get(info.object, i, &element)?;
            if action {
                let owner = self.value_type(callback)?;
                let call = ExternalMethod {
                    owner,
                    name: "Invoke".into(),
                    signature: MethodSig {
                        has_this: true,
                        explicit_this: false,
                        calling_convention: 0,
                        sentinel: None,
                        generic_arity: 0,
                        params: vec![TypeSig::Object],
                        return_type: TypeSig::Void,
                    },
                    assembly: usize::MAX,
                    method_args: vec![],
                    method_token: None,
                };
                let mark = self.transient_roots.len();
                self.transient_roots.push(item.clone());
                let result = self.delegate_call(&call, &[callback.clone(), item]);
                self.transient_roots.truncate(mark);
                result?;
                continue;
            }
            let answer = self.linq_delegate(callback.clone(), &[item])?;
            if let Some(destination) = destination {
                self.arr_put(destination, i, answer)?;
                continue;
            }
            let matched = answer.as_i32()? != 0;
            if matched {
                if e.name == "FindAll" {
                    let value = self.arr_get(info.object, i, &element)?;
                    self.transient_roots.push(value.clone());
                    found
                        .try_reserve(1)
                        .map_err(|_| managed("System.OutOfMemoryException", "FindAll storage"))?;
                    found.push(value);
                } else if indexed {
                    return Ok(Some(Value::I32(i as i32)));
                } else if e.name == "Exists" {
                    return Ok(Some(Value::I32(1)));
                } else if e.name != "TrueForAll" {
                    return Ok(Some(self.arr_get(info.object, i, &element)?));
                }
            } else if e.name == "TrueForAll" {
                return Ok(Some(Value::I32(0)));
            }
        }
        Ok(if action {
            None
        } else {
            Some(if let Some(destination) = destination {
                Value::Object(destination)
            } else if e.name == "FindAll" {
                if found.is_empty() {
                    self.arr_empty(&element)?
                } else {
                    Value::Object(self.make_array(element, found)?)
                }
            } else if indexed {
                Value::I32(-1)
            } else if e.name == "Exists" {
                Value::I32(0)
            } else if e.name == "TrueForAll" {
                Value::I32(1)
            } else {
                self.default_value(&element)?
            })
        })
    }
}
