use super::*;

impl Runtime {
    pub(super) fn ordered_set_operation(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        name: &str,
        source: Value,
    ) -> VmResult<Option<Value>> {
        if matches!(source, Value::Null) {
            return Err(null("other").into());
        }
        let count = self.ordered_number(object, COUNT)?;
        if source == Value::Object(object) {
            return match name {
                "UnionWith" => {
                    self.ordered_bump(object)?;
                    Ok(None)
                }
                "IntersectWith" => Ok(None),
                "ExceptWith" | "SymmetricExceptWith" => {
                    if count != 0 || name == "SymmetricExceptWith" {
                        self.ordered_clear(object)?;
                    }
                    Ok(None)
                }
                "IsProperSubsetOf" | "IsProperSupersetOf" => Ok(boolean(false)),
                "Overlaps" => Ok(boolean(count != 0)),
                _ => Ok(boolean(true)),
            };
        }
        if count == 0 {
            match name {
                "ExceptWith" | "IntersectWith" => return Ok(None),
                "IsSubsetOf" => return Ok(boolean(true)),
                "IsProperSupersetOf" | "Overlaps" => return Ok(boolean(false)),
                _ => {}
            }
        }
        let element = &ty.generic_args[0];
        match name {
            "UnionWith" => {
                self.ordered_source(source, element, |vm, value| {
                    if vm.ordered_find(object, element, &value)?.0.is_none() {
                        vm.ordered_add(object, ty, value, Value::Null)?;
                    }
                    Ok(true)
                })?;
                Ok(None)
            }
            "ExceptWith" => {
                let minimum = self.ordered_get(
                    self.ordered_edge(self.ordered_link(object, ROOT)?, false)?
                        .unwrap(),
                    KEY,
                )?;
                let maximum = self.ordered_get(
                    self.ordered_edge(self.ordered_link(object, ROOT)?, true)?
                        .unwrap(),
                    KEY,
                )?;
                let comparer = self.ordered_get(object, COMPARER)?;
                let mark = self.transient_roots.len();
                self.transient_roots
                    .extend([minimum.clone(), maximum.clone(), comparer.clone()]);
                let result = self.ordered_source(source, element, |vm, value| {
                    if vm.linq_compare(element, &value, &minimum, &comparer)? >= 0
                        && vm.linq_compare(element, &value, &maximum, &comparer)? <= 0
                        && vm.ordered_find(object, element, &value)?.0.is_some()
                    {
                        vm.ordered_remove(object, ty, &value)?;
                    }
                    Ok(true)
                });
                self.transient_roots.truncate(mark);
                result?;
                Ok(None)
            }
            "IntersectWith" => {
                let buffer = self.make_array(element.clone(), vec![])?;
                let _root = self.heap.root(buffer)?;
                self.ordered_source(source, element, |vm, value| {
                    if vm.ordered_find(object, element, &value)?.0.is_some() {
                        let ObjectData::Array {
                            elements, lengths, ..
                        } = vm.heap.get_mut(buffer)?
                        else {
                            unreachable!()
                        };
                        elements.try_reserve(1).map_err(|_| {
                            managed("System.OutOfMemoryException", "intersection buffer")
                        })?;
                        elements.push(value)?;
                        lengths[0] = elements.len();
                    }
                    Ok(true)
                })?;
                let values = match self.heap.get(buffer)? {
                    ObjectData::Array { elements, .. } => elements.to_vec(),
                    _ => unreachable!(),
                };
                self.ordered_clear(object)?;
                for value in values {
                    self.ordered_add(object, ty, value, Value::Null)?;
                }
                Ok(None)
            }
            "SymmetricExceptWith" if count == 0 => {
                self.ordered_set_operation(object, ty, "UnionWith", source)
            }
            "SymmetricExceptWith" => {
                // Materialize and deduplicate the other sequence before changing
                // this tree, so an enumeration failure does not partially toggle.
                let temporary = self.ordered_instance(ty.clone(), vec![])?;
                let _root = self.heap.root(temporary)?;
                self.ordered_initialize(temporary, self.ordered_get(object, COMPARER)?)?;
                self.ordered_construct_source(temporary, ty, Kind::Set, source)?;
                let values = self.ordered_snapshot(temporary, ty, Kind::Set)?;
                for value in values {
                    if self.ordered_find(object, element, &value)?.0.is_some() {
                        self.ordered_remove(object, ty, &value)?;
                    } else {
                        self.ordered_add(object, ty, value, Value::Null)?;
                    }
                }
                Ok(None)
            }
            _ => {
                let mut found = HashSet::default();
                let mut unfound = false;
                let mut overlap = false;
                self.ordered_source(source, element, |vm, value| {
                    if let Some(node) = vm.ordered_find(object, element, &value)?.0 {
                        found.insert(node);
                        overlap = true;
                        if name == "Overlaps" {
                            return Ok(false);
                        }
                    } else {
                        unfound = true;
                        if matches!(name, "IsSupersetOf" | "IsProperSupersetOf" | "SetEquals") {
                            return Ok(false);
                        }
                    }
                    if count == 0 {
                        return Ok(false);
                    }
                    Ok(true)
                })?;
                Ok(boolean(match name {
                    "IsSubsetOf" => found.len() == count as usize,
                    "IsProperSubsetOf" => found.len() == count as usize && unfound,
                    "IsSupersetOf" => !unfound,
                    "IsProperSupersetOf" => !unfound && found.len() < count as usize,
                    "SetEquals" => !unfound && found.len() == count as usize,
                    "Overlaps" => overlap,
                    _ => {
                        return Err(
                            Error::Unsupported(format!("ordered set operation {name}")).into()
                        )
                    }
                }))
            }
        }
    }
}
