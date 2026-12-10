// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{class_layout::ClassLayout, class_statics::WideField};

pub(super) struct CompiledRegex {
    program: RootedObject,
    pub(super) pattern_token: u32,
}

impl ManagedObjects {
    pub(crate) fn link_regex(
        &mut self,
        vm: &mut ImageRuntime,
        layout: &ClassLayout<'_>,
        timeout: WideField,
        is_match: bool,
    ) -> Result<MethodHandle> {
        let owner = layout.owner;
        if let Some(method) = self.regex_methods.get(&(owner, is_match)) {
            return Ok(method.clone());
        }
        let field = |name: &str, width: u32| -> Result<_> {
            let field = layout
                .fields
                .iter()
                .find(|f| f.name == name)
                .context("missing Regex field")?;
            let FieldStorage::Instance { offset } = field.storage else {
                bail!("expected instance field {name}");
            };
            ensure!(
                field.width == Some(width)
                    && offset >= HEADER
                    && offset
                        .checked_add(width)
                        .is_some_and(|end| end <= layout.instance_size),
                "unsupported Regex field {name}"
            );
            Ok((field.token, (offset - HEADER) as usize))
        };
        let (pattern, _) = field("pattern", 8)?;
        let (_, opts) = field("roptions", 4)?;
        let (_, ticks) = field("internalMatchTimeout", 8)?;
        let (_, caps) = field("capsize", 4)?;
        let (_, init) = field("refsInitialized", 1)?;
        let store = self.store.clone();
        let method = vm.shared_runtime().lock()?.define_scalar_callback(
            if is_match { 2 } else { 3 },
            is_match,
            Arc::new(move |rt, args| {
                let state = lock(&store)?;
                if state.heap_id != Some(rt.heap.id()) {
                    return Err(clr::Error::Host("foreign Regex domain".into()));
                }
                let id = args[0].as_i32()?;
                if id == 0 {
                    return Err(clr::Error::Managed {
                        type_name: "System.NullReferenceException".into(),
                        message: "null Regex receiver".into(),
                        stack_trace: Vec::new(),
                    });
                }
                let string = args[1].as_i32()?;
                let text = if string == 0 {
                    Value::Null
                } else {
                    Value::Object(
                        state
                            .literals
                            .get(&string)
                            .ok_or_else(|| clr::Error::Host("unknown IL2CPP string handle".into()))?
                            .root
                            .object(),
                    )
                };
                let instance = state
                    .instances
                    .get(&id)
                    .filter(|i| i.shape.owner == owner)
                    .ok_or_else(|| clr::Error::Host("invalid IL2CPP Regex receiver".into()))?;
                if is_match {
                    let regex = instance
                        .regex
                        .as_ref()
                        .ok_or_else(|| clr::Error::Host("uninitialized IL2CPP Regex".into()))?;
                    let program = regex.program.clone();
                    drop(state);
                    return Ok(Some(Value::I32(i32::from(
                        rt.regex_is_match(&program, text)?,
                    ))));
                }
                let flags = args[2].as_i32()?;
                if text != Value::Null && flags & !0x3ff != 0 {
                    return Err(clr::Error::Managed {
                        type_name: "System.ArgumentOutOfRangeException".into(),
                        message: "options".into(),
                        stack_trace: Vec::new(),
                    });
                }
                let duration = timeout.bits() as i64;
                let slot = instance
                    .shape
                    .fields
                    .iter()
                    .find(|f| f.owner == owner && f.token == pattern)
                    .and_then(|f| f.reference)
                    .ok_or_else(|| clr::Error::Host("missing Regex pattern reference".into()))?;
                drop(state);
                let (root, count) = rt.regex_with_timeout(text.clone(), flags, duration)?;
                let mut state = lock(&store)?;
                let instance = state
                    .instances
                    .get_mut(&id)
                    .ok_or_else(|| clr::Error::Host("expired Regex receiver".into()))?;
                let ObjectData::Array { elements, .. } = rt.heap.get_mut(instance.root.object())?
                else {
                    return Err(clr::Error::Host("invalid Regex field backing".into()));
                };
                elements.set(slot, text)?;
                instance.bytes[opts..opts + 4].copy_from_slice(&flags.to_le_bytes());
                instance.bytes[ticks..ticks + 8].copy_from_slice(&duration.to_le_bytes());
                instance.bytes[caps..caps + 4].copy_from_slice(&count.to_le_bytes());
                instance.bytes[init] = 1;
                instance.regex = Some(CompiledRegex {
                    program: root,
                    pattern_token: pattern,
                });
                Ok(None)
            }),
        )?;
        self.regex_methods.insert((owner, is_match), method.clone());
        Ok(method)
    }
}

#[cfg(test)]
impl ManagedObjects {
    pub(crate) fn regex_match_text(
        &self,
        rt: &mut Runtime,
        handle: i32,
        input: &str,
    ) -> Result<bool> {
        let store = lock(&self.store)?;
        let regex = store
            .instances
            .get(&handle)
            .and_then(|instance| instance.regex.as_ref())
            .context("expected constructed Regex")?;
        let input = Value::Object(rt.string(input)?);
        Ok(rt.regex_is_match(&regex.program, input)?)
    }
}
