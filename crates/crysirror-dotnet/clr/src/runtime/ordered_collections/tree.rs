use super::*;

impl Runtime {
    pub(super) fn ordered_initialize(&mut self, object: ObjectRef, comparer: Value) -> Result<()> {
        for (token, value) in [
            (ROOT, Value::Null),
            (COUNT, Value::I32(0)),
            (VERSION, Value::I32(0)),
            (COMPARER, comparer),
            (KEYS, Value::Null),
            (VALUES, Value::Null),
            (SYNCROOT, Value::Null),
        ] {
            self.ordered_put(object, token, value)?;
        }
        Ok(())
    }
    fn ordered_clone_node(
        &mut self,
        node: ObjectRef,
        parent: Option<ObjectRef>,
    ) -> VmResult<ObjectRef> {
        let _source_root = self.heap.root(node)?;
        self.ordered_work()?;
        let ty = self.object_type_data(self.heap.get(node)?);
        let copy = self.ordered_instance(
            ty,
            vec![
                (KEY, self.ordered_get(node, KEY)?),
                (VALUE, self.ordered_get(node, VALUE)?),
                (LEFT, Value::Null),
                (RIGHT, Value::Null),
                (PARENT, parent.map(Value::Object).unwrap_or(Value::Null)),
                (HEIGHT, self.ordered_get(node, HEIGHT)?),
            ],
        )?;
        let _copy_root = self.heap.root(copy)?;
        for side in [LEFT, RIGHT] {
            if let Some(child) = self.ordered_link(node, side)? {
                let child = self.ordered_clone_node(child, Some(copy))?;
                self.ordered_set_link(copy, side, Some(child))?;
            }
        }
        Ok(copy)
    }
    pub(super) fn ordered_clone_tree(
        &mut self,
        source: ObjectRef,
        target: ObjectRef,
    ) -> VmResult<()> {
        let root = self.ordered_link(source, ROOT)?;
        let copied = if let Some(root) = root {
            Some(self.ordered_clone_node(root, None)?)
        } else {
            None
        };
        self.ordered_set_link(target, ROOT, copied)?;
        self.ordered_put(target, COUNT, self.ordered_get(source, COUNT)?)?;
        Ok(())
    }
    pub(super) fn ordered_comparer(
        &mut self,
        object: ObjectRef,
        key: &TypeHandle,
    ) -> VmResult<Value> {
        let value = self.ordered_get(object, COMPARER)?;
        if !matches!(value, Value::Null) {
            return Ok(value);
        }
        let owner = self.ordered_generic(
            "System.Collections.Generic.Comparer`1",
            std::slice::from_ref(key),
        );
        self.call_external(
            &ExternalMethod {
                owner: owner.clone(),
                name: "get_Default".into(),
                signature: MethodSig {
                    has_this: false,
                    explicit_this: false,
                    generic_arity: 0,
                    params: vec![],
                    return_type: TypeSig::GenericInst { is_value_type: false, base: owner.token, args: vec![TypeSig::Var(0)] },
                    calling_convention: 0,
                    sentinel: None,
                },
                assembly: usize::MAX,
                method_args: vec![],
                method_token: None,
            },
            &[],
        )?
        .ok_or_else(|| invalid("default comparer returned void").into())
    }
    // Returns (match, insertion parent, comparison direction). The active node
    // stays rooted even when a comparison reenters Clear and invokes GC.
    pub(super) fn ordered_find(
        &mut self,
        object: ObjectRef,
        key_type: &TypeHandle,
        key: &Value,
    ) -> VmResult<(Option<ObjectRef>, Option<ObjectRef>, i32)> {
        let version = self.ordered_number(object, VERSION)?;
        let comparer = self.ordered_get(object, COMPARER)?;
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([Value::Object(object), key.clone(), comparer.clone()]);
        let result = (|| {
            let mut next = self.ordered_link(object, ROOT)?;
            let mut parent = None;
            let mut order = 0;
            while let Some(node) = next {
                let _root = self.heap.root(node)?;
                let stored = self.ordered_get(node, KEY)?;
                order = self.linq_compare(key_type, key, &stored, &comparer)?;
                if self.ordered_number(object, VERSION)? != version {
                    return Err(modified().into());
                }
                if order == 0 {
                    return Ok((Some(node), parent, order));
                }
                parent = Some(node);
                next = self.ordered_link(node, if order < 0 { LEFT } else { RIGHT })?;
            }
            Ok((None, parent, order))
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn ordered_height(&self, node: Option<ObjectRef>) -> Result<i32> {
        node.map(|n| self.ordered_number(n, HEIGHT))
            .transpose()
            .map(|n| n.unwrap_or(0))
    }
    fn ordered_update_height(&mut self, node: ObjectRef) -> Result<()> {
        let height = 1 + self
            .ordered_height(self.ordered_link(node, LEFT)?)?
            .max(self.ordered_height(self.ordered_link(node, RIGHT)?)?);
        self.ordered_put(node, HEIGHT, Value::I32(height))
    }
    fn ordered_balance(&self, node: ObjectRef) -> Result<i32> {
        Ok(self.ordered_height(self.ordered_link(node, LEFT)?)?
            - self.ordered_height(self.ordered_link(node, RIGHT)?)?)
    }
    fn ordered_replace_link(
        &mut self,
        object: ObjectRef,
        parent: Option<ObjectRef>,
        old: ObjectRef,
        new: Option<ObjectRef>,
    ) -> Result<()> {
        if let Some(parent) = parent {
            let side = if self.ordered_link(parent, LEFT)? == Some(old) {
                LEFT
            } else {
                RIGHT
            };
            self.ordered_set_link(parent, side, new)?;
        } else {
            self.ordered_set_link(object, ROOT, new)?;
        }
        if let Some(new) = new {
            self.ordered_set_link(new, PARENT, parent)?;
        }
        Ok(())
    }
    fn ordered_rotate(
        &mut self,
        object: ObjectRef,
        node: ObjectRef,
        left: bool,
    ) -> Result<ObjectRef> {
        let (outer, inner) = if left { (RIGHT, LEFT) } else { (LEFT, RIGHT) };
        let child = self
            .ordered_link(node, outer)?
            .ok_or_else(|| invalid("AVL rotation child absent"))?;
        let middle = self.ordered_link(child, inner)?;
        let parent = self.ordered_link(node, PARENT)?;
        self.ordered_replace_link(object, parent, node, Some(child))?;
        self.ordered_set_link(node, outer, middle)?;
        if let Some(middle) = middle {
            self.ordered_set_link(middle, PARENT, Some(node))?;
        }
        self.ordered_set_link(child, inner, Some(node))?;
        self.ordered_set_link(node, PARENT, Some(child))?;
        self.ordered_update_height(node)?;
        self.ordered_update_height(child)?;
        Ok(child)
    }
    fn ordered_rebalance(&mut self, object: ObjectRef, mut next: Option<ObjectRef>) -> Result<()> {
        while let Some(node) = next {
            self.ordered_update_height(node)?;
            let balance = self.ordered_balance(node)?;
            let top = if balance > 1 {
                let child = self
                    .ordered_link(node, LEFT)?
                    .ok_or_else(|| invalid("AVL left child absent"))?;
                if self.ordered_balance(child)? < 0 {
                    self.ordered_rotate(object, child, true)?;
                }
                self.ordered_rotate(object, node, false)?
            } else if balance < -1 {
                let child = self
                    .ordered_link(node, RIGHT)?
                    .ok_or_else(|| invalid("AVL right child absent"))?;
                if self.ordered_balance(child)? > 0 {
                    self.ordered_rotate(object, child, false)?;
                }
                self.ordered_rotate(object, node, true)?
            } else {
                node
            };
            next = self.ordered_link(top, PARENT)?;
        }
        Ok(())
    }
    pub(super) fn ordered_add(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        key: Value,
        value: Value,
    ) -> VmResult<bool> {
        let count = self.ordered_number(object, COUNT)?;
        // SortedSet invalidates a nonempty tree's enumerators even for duplicate
        // insertions and comparator errors. The AVL need not rotate to preserve it.
        if count != 0 {
            self.ordered_bump(object)?;
        }
        let (found, parent, direction) = self.ordered_find(object, &ty.generic_args[0], &key)?;
        if found.is_some() {
            return Ok(false);
        }
        let count = count
            .checked_add(1)
            .ok_or_else(|| managed("System.OutOfMemoryException", "ordered collection count"))?;
        let node_ty = self.ordered_generic(
            "UnityClr.OrderedNode`2",
            &[
                ty.generic_args[0].clone(),
                ty.generic_args
                    .get(1)
                    .cloned()
                    .unwrap_or_else(|| ty.generic_args[0].clone()),
            ],
        );
        // A failed allocation leaves all existing links and contents unchanged.
        let node = self.ordered_instance(
            node_ty,
            vec![
                (KEY, key),
                (VALUE, value),
                (LEFT, Value::Null),
                (RIGHT, Value::Null),
                (PARENT, parent.map(Value::Object).unwrap_or(Value::Null)),
                (HEIGHT, Value::I32(1)),
            ],
        )?;
        if let Some(parent) = parent {
            self.ordered_set_link(parent, if direction < 0 { LEFT } else { RIGHT }, Some(node))?;
        } else {
            self.ordered_set_link(object, ROOT, Some(node))?;
        }
        self.ordered_put(object, COUNT, Value::I32(count))?;
        if count == 1 {
            self.ordered_bump(object)?;
        }
        self.ordered_rebalance(object, parent)?;
        Ok(true)
    }
    pub(super) fn ordered_remove(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        key: &Value,
    ) -> VmResult<bool> {
        if self.ordered_number(object, COUNT)? == 0 {
            return Ok(false);
        }
        self.ordered_bump(object)?;
        let Some(mut node) = self.ordered_find(object, &ty.generic_args[0], key)?.0 else {
            return Ok(false);
        };
        if self.ordered_link(node, LEFT)?.is_some() && self.ordered_link(node, RIGHT)?.is_some() {
            let successor = self
                .ordered_edge(self.ordered_link(node, RIGHT)?, false)?
                .unwrap();
            self.ordered_put(node, KEY, self.ordered_get(successor, KEY)?)?;
            self.ordered_put(node, VALUE, self.ordered_get(successor, VALUE)?)?;
            node = successor;
        }
        let parent = self.ordered_link(node, PARENT)?;
        let child = self
            .ordered_link(node, LEFT)?
            .or(self.ordered_link(node, RIGHT)?);
        self.ordered_replace_link(object, parent, node, child)?;
        for side in [LEFT, RIGHT, PARENT] {
            self.ordered_set_link(node, side, None)?;
        }
        self.ordered_put(
            object,
            COUNT,
            Value::I32(self.ordered_number(object, COUNT)? - 1),
        )?;
        self.ordered_rebalance(object, parent)?;
        Ok(true)
    }
    pub(super) fn ordered_clear(&mut self, object: ObjectRef) -> Result<()> {
        self.ordered_set_link(object, ROOT, None)?;
        self.ordered_put(object, COUNT, Value::I32(0))?;
        self.ordered_bump(object)
    }
    pub(super) fn ordered_edge(
        &self,
        mut node: Option<ObjectRef>,
        reverse: bool,
    ) -> Result<Option<ObjectRef>> {
        let side = if reverse { RIGHT } else { LEFT };
        while let Some(current) = node {
            let next = self.ordered_link(current, side)?;
            if next.is_none() {
                break;
            }
            node = next;
        }
        Ok(node)
    }
    pub(super) fn ordered_successor(
        &self,
        node: ObjectRef,
        reverse: bool,
    ) -> Result<Option<ObjectRef>> {
        let (forward, back) = if reverse {
            (LEFT, RIGHT)
        } else {
            (RIGHT, LEFT)
        };
        if let Some(child) = self.ordered_link(node, forward)? {
            return self.ordered_edge(Some(child), reverse);
        }
        let mut current = node;
        let mut parent = self.ordered_link(current, PARENT)?;
        while let Some(next) = parent {
            if self.ordered_link(next, back)? == Some(current) {
                return Ok(Some(next));
            }
            current = next;
            parent = self.ordered_link(current, PARENT)?;
        }
        Ok(None)
    }
    pub(super) fn ordered_project(
        &mut self,
        node: ObjectRef,
        ty: &TypeHandle,
        which: Kind,
    ) -> Result<Value> {
        let key = self.ordered_get(node, KEY)?;
        let value = self.ordered_get(node, VALUE)?;
        Ok(match which {
            Kind::Set | Kind::Keys => key,
            Kind::Values => value,
            Kind::Dictionary => {
                let pair = self.ordered_generic(PAIR, &ty.generic_args);
                self.ordered_pair(&pair, key, value)
            }
        })
    }
    pub(super) fn ordered_snapshot(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        which: Kind,
    ) -> Result<Vec<Value>> {
        let mut result = Vec::new();
        result
            .try_reserve_exact(self.ordered_number(object, COUNT)? as usize)
            .map_err(|_| managed("System.OutOfMemoryException", "ordered collection copy"))?;
        let mut node = self.ordered_edge(self.ordered_link(object, ROOT)?, false)?;
        while let Some(current) = node {
            result.push(self.ordered_project(current, ty, which)?);
            node = self.ordered_successor(current, false)?;
        }
        Ok(result)
    }
    pub(super) fn ordered_source<F>(
        &mut self,
        source: Value,
        element: &TypeHandle,
        mut action: F,
    ) -> VmResult<()>
    where
        F: FnMut(&mut Runtime, Value) -> VmResult<bool>,
    {
        let mark = self.transient_roots.len();
        self.transient_roots.push(source.clone());
        let result = (|| {
            let iterator = self.linq_enumerator(source, element)?;
            self.transient_roots.push(iterator.clone());
            let result = (|| {
                while self.linq_next(&iterator)? {
                    self.ordered_work()?;
                    let value = self.linq_current(&iterator, element)?;
                    let frame = self.transient_roots.len();
                    self.transient_roots.push(value.clone());
                    let next = action(self, value);
                    self.transient_roots.truncate(frame);
                    if !next? {
                        break;
                    }
                }
                Ok(())
            })();
            self.complete_with_cleanup(result, std::slice::from_ref(&iterator), |vm| {
                vm.linq_dispose(iterator.clone())
            })
        })();
        self.transient_roots.truncate(mark);
        result
    }
    pub(super) fn ordered_materialize(
        &mut self,
        source: Value,
        element: &TypeHandle,
    ) -> VmResult<Value> {
        let source_object = source.as_object()?;
        let _source_root = self.heap.root(source_object)?;
        if let ObjectData::Array { elements, .. } = self.heap.get(source_object)? {
            let values = elements.to_vec();
            return self
                .make_array(element.clone(), values.to_vec())
                .map(Value::Object)
                .map_err(Into::into);
        }
        let interface = self.ordered_generic(
            "System.Collections.Generic.ICollection`1",
            std::slice::from_ref(element),
        );
        if self.assignable(&source, &interface)? {
            let actual = self.value_type(&source)?;
            if actual.is_builtin()
                && self.base_type_name(&actual)? == "System.Collections.Generic.List`1"
            {
                let values = self.serialization_list_elements(source_object)?;
                return self
                    .make_array(element.clone(), values)
                    .map(Value::Object)
                    .map_err(Into::into);
            }
            let count = self
                .linq_interface(
                    source.clone(),
                    "System.Collections.Generic.ICollection`1",
                    vec![element.clone()],
                    "get_Count",
                    vec![],
                    TypeSig::I4,
                    &[],
                )?
                .ok_or_else(|| invalid("source Count returned void"))?
                .as_i32()?;
            if count < 0 {
                return Err(
                    managed("System.OverflowException", "negative collection Count").into(),
                );
            }
            let mut values = Vec::new();
            values
                .try_reserve_exact(count as usize)
                .map_err(|_| managed("System.OutOfMemoryException", "ordered source buffer"))?;
            values.resize(count as usize, self.default_value(element)?);
            let array = self.make_array(element.clone(), values)?;
            let _root = self.heap.root(array)?;
            if count != 0 {
                self.linq_interface(
                    source,
                    "System.Collections.Generic.ICollection`1",
                    vec![element.clone()],
                    "CopyTo",
                    vec![TypeSig::SzArray(Box::new(TypeSig::Var(0))), TypeSig::I4],
                    TypeSig::Void,
                    &[Value::Object(array), Value::I32(0)],
                )?;
            }
            return Ok(Value::Object(array));
        }
        let array = self.make_array(element.clone(), vec![])?;
        let _root = self.heap.root(array)?;
        self.ordered_source(source, element, |vm, value| {
            let ObjectData::Array {
                elements, lengths, ..
            } = vm.heap.get_mut(array)?
            else {
                return Err(invalid("ordered source buffer").into());
            };
            elements
                .try_reserve(1)
                .map_err(|_| managed("System.OutOfMemoryException", "ordered source buffer"))?;
            elements.push(value)?;
            lengths[0] = elements.len();
            Ok(true)
        })?;
        Ok(Value::Object(array))
    }
}
