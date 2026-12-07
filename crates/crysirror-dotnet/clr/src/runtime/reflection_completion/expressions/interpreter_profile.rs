//! Fixed LightCompiler stack-capacity behavior at an exception filter.
//! The official FilterPasses implementation uses the suspended frame's stack,
//! then pushes its exception local after the Boolean result. The independent
//! dev26r probes demonstrate overflow after a pending void delegate Invoke;
//! increasing the same lambda's maximum stack makes that filter succeed.
//! This models that proven frame-capacity condition, not fixture identities.
use super::*;

impl Runtime {
    pub(super) fn expr_profile_peak(
        &mut self, node: &Value, as_void: bool, depth: usize,
    ) -> VmResult<Option<usize>> {
        self.expr_depth(depth)?;
        if matches!(node, Value::Null) { return Ok(Some(0)); }
        let kind = self.expr_kind(node)?;
        let ty = self.expr_type(node, "expression")?;
        let width = usize::from(ty != TypeHandle::builtin(1));
        if matches!(kind, CONSTANT | PARAMETER | DEFAULT | LAMBDA) {
            return Ok(Some(width));
        }
        let children = self.array_elements(&self.expr_get(node, K_CHILDREN)?)?;
        if kind == BLOCK {
            let mut peak = 0;
            for (index, child) in children.iter().enumerate() {
                let Some(value) = self.expr_profile_peak(child, as_void || index + 1 < children.len(), depth + 1)? else { return Ok(None); };
                peak = peak.max(value);
            }
            return Ok(Some(peak));
        }
        if kind == TRY {
            let mut peak = 0;
            for child in &children {
                let Some(value) = self.expr_profile_peak(child, true, depth + 1)? else { return Ok(None); };
                peak = peak.max(value);
            }
            for handler in self.array_elements(&self.expr_get(node, K_HANDLERS)?)? {
                let parts = self.array_elements(&self.expr_get(&handler, K_CHILDREN)?)?;
                let Some(body) = self.expr_profile_peak(&parts[0], as_void, depth + 1)? else { return Ok(None); };
                peak = peak.max(width + body.max(1));
                if !matches!(parts[1], Value::Null) {
                    let Some(filter) = self.expr_profile_peak(&parts[1], false, depth + 1)? else { return Ok(None); };
                    peak = peak.max(width + filter.max(2));
                }
            }
            return Ok(Some(peak));
        }
        if kind == ASSIGN && self.expr_kind(&children[0])? == PARAMETER {
            let Some(value) = self.expr_profile_peak(&children[1], false, depth + 1)? else { return Ok(None); };
            return Ok(Some(value.max(if as_void { 1 } else { 2 })));
        }
        if matches!(kind, CALL | INVOKE | NEW | NEW_ARRAY_INIT | NEW_ARRAY_BOUNDS) {
            let mut at = 0;
            let mut peak = 0;
            if matches!(kind, CALL | INVOKE) {
                let receiver = self.expr_get(node, K_VALUE)?;
                if !matches!(receiver, Value::Null) {
                    let Some(value) = self.expr_profile_peak(&receiver, false, depth + 1)? else { return Ok(None); };
                    peak = peak.max(value);
                    at = 1;
                }
            }
            for child in &children {
                let Some(value) = self.expr_profile_peak(child, false, depth + 1)? else { return Ok(None); };
                peak = peak.max(at + value);
                at += usize::from(self.expr_type(child, "expression")? != TypeHandle::builtin(1));
            }
            return Ok(Some(peak.max(width)));
        }
        // Do not infer a fixed CLR stack layout for an unmodelled node.
        Ok(None)
    }

    fn expr_profile_frame(&self, environment: &Value) -> Result<Option<Value>> {
        let mut at = environment.clone();
        let mut seen = HashSet::default();
        while !matches!(at, Value::Null) {
            if !seen.insert(at.as_object()?) { return Err(invalid("cyclic expression environment")); }
            if let Ok(capacity) = self.expr_get(&at, K_PROFILE_STACK) {
                return Ok(if matches!(capacity, Value::Null) { None } else { Some(at) });
            }
            at = self.expr_get(&at, K_ENVIRONMENT)?;
        }
        Ok(None)
    }

    pub(super) fn expr_profile_enter_invoke(&mut self, environment: &Value) -> Result<Option<(Value, i32)>> {
        let Some(frame) = self.expr_profile_frame(environment)? else { return Ok(None); };
        let previous = self.expr_get(&frame, K_PROFILE_PENDING)?.as_i32()?;
        let next = previous.checked_add(1).ok_or_else(|| Error::ResourceLimit("expression profile call depth".into()))?;
        self.expr_put(&frame, K_PROFILE_PENDING, Value::I32(next))?;
        Ok(Some((frame, previous)))
    }

    pub(super) fn expr_profile_leave_invoke(&mut self, scope: Option<(Value, i32)>) -> Result<()> {
        if let Some((frame, previous)) = scope { self.expr_put(&frame, K_PROFILE_PENDING, Value::I32(previous))?; }
        Ok(())
    }

    pub(super) fn expr_profile_filter_bounds(&mut self, environment: &Value, filter: &Value) -> VmResult<(bool, bool)> {
        let Some(frame) = self.expr_profile_frame(environment)? else { return Ok((false, false)); };
        let pending = self.expr_get(&frame, K_PROFILE_PENDING)?.as_i32()? as usize;
        if pending == 0 { return Ok((false, false)); }
        let capacity = self.expr_get(&frame, K_PROFILE_STACK)?.as_i32()? as usize;
        let Some(peak) = self.expr_profile_peak(filter, false, 0)? else { return Ok((false, false)); };
        let before = pending.saturating_add(1) > capacity;
        // Only the demonstrated trailing exception-local push is modelled.
        // A filter whose own evaluation would exceed the frame is not guessed.
        let after = pending.saturating_add(peak) <= capacity && pending.saturating_add(2) > capacity;
        Ok((before, after))
    }
}
