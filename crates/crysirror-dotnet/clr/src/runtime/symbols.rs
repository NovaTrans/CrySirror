//! Opt-in symbols and owned diagnostics. No symbol state roots guest objects.
use super::*;
use crate::metadata::portable_pdb::{PdbLimits, PortablePdb, SourceLocation};
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolLimits {
    pub pdb: PdbLimits,
    pub max_total_bytes: usize,
    pub max_exception_depth: usize,
    pub max_diagnostic_frames: usize,
}
impl Default for SymbolLimits {
    fn default() -> Self {
        Self {
            pdb: PdbLimits::default(),
            max_total_bytes: 128 * 1024 * 1024,
            max_exception_depth: 64,
            max_diagnostic_frames: 2048,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedStackFrame {
    pub assembly: usize,
    pub assembly_name: String,
    pub method_token: u32,
    pub type_name: String,
    pub method_name: String,
    pub il_offset: u32,
    pub source: Option<SourceLocation>,
    pub state_machine_kickoff: Option<String>,
}
impl ManagedStackFrame {
    fn legacy_text(&self) -> String {
        let mut text = format!(
            "{}::{} +IL_{:04x}",
            self.type_name, self.method_name, self.il_offset
        );
        if let Some(source) = &self.source {
            text.push_str(&format!(
                " in {}:line {}:column {}",
                source.document, source.start_line, source.start_column
            ));
        }
        if let Some(kickoff) = &self.state_machine_kickoff {
            text.push_str(&format!(" [state machine for {kickoff}]"));
        }
        text
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedExceptionRecord {
    pub type_name: String,
    pub message: String,
    pub stack_trace: Vec<String>,
    pub frames: Vec<ManagedStackFrame>,
    pub frames_truncated: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticError {
    pub error: Error,
    /// Outer exception first, then actual InnerException links. A cycle or the
    /// configured depth limit is recorded by chain_truncated, not fabricated.
    pub managed_chain: Vec<ManagedExceptionRecord>,
    pub chain_truncated: bool,
    /// Captured at the host invocation return boundary. This is not a foreign
    /// P/Invoke stack and cannot reconstruct already unwound native frames.
    pub host_boundary_backtrace: Option<String>,
}
#[derive(Default)]
pub(super) struct SymbolState {
    limits: SymbolLimits,
    pdbs: HashMap<usize, Arc<PortablePdb>>,
    total_bytes: usize,
    // Contexts can release the shared domain while waiting and complete in a
    // different order from entry. A saved/restored boolean is not a scope.
    diagnostic_scopes: usize,
    exception_frames: HashMap<ObjectRef, Vec<ManagedStackFrame>>,
}
pub(super) struct PreparedSymbols {
    assembly: usize,
    pdb: Arc<PortablePdb>,
    total_bytes: usize,
}
impl Runtime {
    pub(super) fn release_assembly_symbols(&mut self, retired: &HashSet<usize>) {
        let symbols = &mut self.symbols;
        symbols.pdbs.retain(|assembly, _| !retired.contains(assembly));
        symbols.total_bytes = symbols.pdbs.values().map(|pdb| pdb.image_bytes).sum();
    }

    pub fn set_symbol_limits(&mut self, limits: SymbolLimits) -> Result<()> {
        if self.symbols.total_bytes > limits.max_total_bytes
            || self.symbols.pdbs.values().any(|p| {
                p.image_bytes > limits.pdb.max_bytes
                    || p.documents.len() > limits.pdb.max_documents
                    || p.methods.len() > limits.pdb.max_methods
                    || p.methods
                        .iter()
                        .map(|m| m.sequence_points.len())
                        .sum::<usize>()
                        > limits.pdb.max_sequence_points
                    || p.documents.iter().any(|d| {
                        d.name.len() > limits.pdb.max_document_name_bytes
                            || d.embedded_source
                                .as_ref()
                                .is_some_and(|s| s.len() > limits.pdb.max_embedded_source_bytes)
                    })
            })
        {
            return Err(Error::ResourceLimit(
                "existing symbols exceed proposed limits".into(),
            ));
        }
        self.symbols.limits = limits;
        Ok(())
    }
    pub fn symbol_bytes(&self) -> usize {
        self.symbols.total_bytes
    }
    pub fn portable_pdb(&self, assembly: usize) -> Result<Option<&PortablePdb>> {
        self.assembly(assembly)?;
        Ok(self.symbols.pdbs.get(&assembly).map(|p| p.as_ref()))
    }
    pub fn attach_portable_pdb(&mut self, assembly: usize, image: &[u8]) -> Result<()> {
        let pdb = PortablePdb::parse_with_limits(image, &self.symbols.limits.pdb)?;
        self.attach_symbols(assembly, pdb)
    }
    pub fn attach_embedded_portable_pdb(&mut self, assembly: usize) -> Result<()> {
        let pdb = PortablePdb::from_embedded(self.assembly(assembly)?, &self.symbols.limits.pdb)?;
        self.attach_symbols(assembly, pdb)
    }
    fn attach_symbols(&mut self, assembly: usize, pdb: PortablePdb) -> Result<()> {
        pdb.validate_for(self.assembly(assembly)?)?;
        let prepared = self.prepare_symbols(assembly, pdb)?;
        self.commit_prepared_symbols(prepared);
        Ok(())
    }
    /// Validate and reserve symbols for an image which is not yet visible to
    /// the managed loader. A failed load must not retain or charge metadata.
    pub(super) fn prepare_portable_pdb_for_image(
        &mut self,
        assembly: usize,
        executable: &Assembly,
        image: &[u8],
    ) -> Result<PreparedSymbols> {
        let pdb = PortablePdb::parse_with_limits(image, &self.symbols.limits.pdb)?;
        pdb.validate_for(executable)?;
        self.prepare_symbols(assembly, pdb)
    }
    fn prepare_symbols(&mut self, assembly: usize, pdb: PortablePdb) -> Result<PreparedSymbols> {
        let previous = self
            .symbols
            .pdbs
            .get(&assembly)
            .map_or(0, |p| p.image_bytes);
        let total = self
            .symbols
            .total_bytes
            .checked_sub(previous)
            .and_then(|n| n.checked_add(pdb.image_bytes))
            .ok_or_else(|| Error::ResourceLimit("symbol byte counter overflow".into()))?;
        if total > self.symbols.limits.max_total_bytes {
            return Err(Error::ResourceLimit(
                "total symbol bytes exceed configured limit".into(),
            ));
        }
        self.symbols
            .pdbs
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        Ok(PreparedSymbols { assembly, pdb: Arc::new(pdb), total_bytes: total })
    }
    pub(super) fn commit_prepared_symbols(&mut self, prepared: PreparedSymbols) {
        self.symbols.pdbs.insert(prepared.assembly, prepared.pdb);
        self.symbols.total_bytes = prepared.total_bytes;
    }
    pub fn detach_portable_pdb(&mut self, assembly: usize) -> Result<()> {
        self.assembly(assembly)?;
        if let Some(pdb) = self.symbols.pdbs.remove(&assembly) {
            self.symbols.total_bytes -= pdb.image_bytes;
        }
        Ok(())
    }
    pub fn source_location(
        &self,
        assembly: usize,
        method_token: u32,
        il_offset: u32,
    ) -> Result<Option<SourceLocation>> {
        let method = self.assembly(assembly)?.method(method_token)?;
        if let Some(body) = &method.body {
            if il_offset as usize >= body.code.len() {
                return Err(Error::InvalidProgram(
                    "source lookup outside method IL".into(),
                ));
            }
        }
        Ok(self
            .symbols
            .pdbs
            .get(&assembly)
            .and_then(|p| p.source_location(method_token, il_offset)))
    }
    pub(crate) fn capture_exception_frames(
        &mut self,
        object: ObjectRef,
        reset: bool,
    ) -> Result<Vec<String>> {
        self.capture_loader_exception_metadata(object, reset)?;
        let mut frames = Vec::new();
        frames
            .try_reserve(self.frames.len())
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for frame in self.frames.iter().rev() {
            let assembly = self.assembly(frame.method.assembly)?;
            let definition = assembly.method(frame.method.token)?;
            let owner = TypeHandle {
                assembly: frame.method.assembly,
                token: definition.owner,
                generic_args: (frame.method.type_args.clone()).into(),
            };
            let symbols = self.symbols.pdbs.get(&frame.method.assembly);
            let source =
                symbols.and_then(|p| p.source_location(frame.method.token, frame.last_pc as u32));
            let state_machine_kickoff = symbols
                .and_then(|p| p.state_machine_methods.get(&frame.method.token))
                .map(|token| {
                    let kickoff = assembly.method(*token)?;
                    Ok::<_, Error>(format!(
                        "{}::{}",
                        assembly.type_name(kickoff.owner)?,
                        kickoff.name
                    ))
                })
                .transpose()?;
            frames.push(ManagedStackFrame {
                assembly: frame.method.assembly,
                assembly_name: assembly.name.clone(),
                method_token: frame.method.token,
                type_name: self.type_name(&owner)?,
                method_name: definition.name.clone(),
                il_offset: frame.last_pc as u32,
                source,
                state_machine_kickoff,
            });
        }
        let text = frames.iter().map(ManagedStackFrame::legacy_text).collect();
        if self.symbols.diagnostic_scopes != 0
            && (reset || !self.symbols.exception_frames.contains_key(&object))
        {
            frames.truncate(self.symbols.limits.max_diagnostic_frames);
            // One diagnostic invocation owns this cache. Guest references are
            // keys only; diagnostics copy strings and never retain heap roots.
            if self.symbols.exception_frames.len() < 4096
                || self.symbols.exception_frames.contains_key(&object)
            {
                self.symbols.exception_frames.insert(object, frames);
            }
        }
        Ok(text)
    }
    pub fn exception_diagnostics(
        &self,
        object: ObjectRef,
    ) -> Result<(Vec<ManagedExceptionRecord>, bool)> {
        let mut chain = Vec::new();
        let mut seen = HashSet::default();
        let mut current = Some(object);
        let mut truncated = false;
        while let Some(object) = current {
            if chain.len() == self.symbols.limits.max_exception_depth || !seen.insert(object) {
                truncated = true;
                break;
            }
            let (ty, message, inner, stack_trace) = self.exception_details(object)?;
            let frames = self
                .symbols
                .exception_frames
                .get(&object)
                .cloned()
                .unwrap_or_default();
            let frames_truncated = frames.len() < stack_trace.len();
            chain.push(ManagedExceptionRecord {
                type_name: self.type_name(&ty)?,
                message,
                stack_trace,
                frames,
                frames_truncated,
            });
            current = inner;
        }
        Ok((chain, truncated))
    }
    /// Invoke with an owned inner chain and structured frames. The native
    /// backtrace is opt-in because collecting it may be expensive.
    pub fn invoke_diagnostic(
        &mut self,
        method: MethodHandle,
        args: &[Value],
        native_backtrace: bool,
    ) -> std::result::Result<Option<Value>, DiagnosticError> {
        let host_error = |error| DiagnosticError {
            error,
            managed_chain: Vec::new(),
            chain_truncated: false,
            host_boundary_backtrace: None,
        };
        self.thread_status_check().map_err(host_error)?;
        let top = self.frames.is_empty();
        if top {
            self.reset_step_budget();
        }
        let scopes = self
            .symbols
            .diagnostic_scopes
            .checked_add(1)
            .ok_or_else(|| {
                host_error(Error::ResourceLimit(
                    "diagnostic scope counter overflow".into(),
                ))
            })?;
        self.symbols.diagnostic_scopes = scopes;
        if scopes == 1 {
            self.symbols.exception_frames.clear();
        }
        let result = self.invoke_managed(method, args.to_vec());
        let result = match result {
            Ok(value) => Ok(value),
            Err(trap) => {
                let (managed_chain, chain_truncated) = match &trap {
                    Trap::Exception(object) => self
                        .exception_diagnostics(*object)
                        .unwrap_or((Vec::new(), true)),
                    _ => (Vec::new(), false),
                };
                Err(DiagnosticError {
                    error: self.public_error(trap),
                    managed_chain,
                    chain_truncated,
                    host_boundary_backtrace: native_backtrace
                        .then(|| std::backtrace::Backtrace::force_capture().to_string()),
                })
            }
        };
        self.symbols.diagnostic_scopes -= 1;
        if self.symbols.diagnostic_scopes == 0 {
            self.symbols.exception_frames.clear();
        }
        if top {
            self.pending_exception = None;
        }
        result
    }
    pub fn invoke_static_diagnostic(
        &mut self,
        assembly: usize,
        type_name: &str,
        method_name: &str,
        args: &[Value],
        native_backtrace: bool,
    ) -> std::result::Result<Option<Value>, DiagnosticError> {
        let method = self
            .find_method(assembly, type_name, method_name, args.len())
            .map_err(|error| DiagnosticError {
                error,
                managed_chain: Vec::new(),
                chain_truncated: false,
                host_boundary_backtrace: None,
            })?;
        self.invoke_diagnostic(method, args, native_backtrace)
    }
    pub fn invoke_entry_point_diagnostic(
        &mut self,
        assembly: usize,
        args: &[String],
        native_backtrace: bool,
    ) -> std::result::Result<i32, DiagnosticError> {
        let host_error = |error| DiagnosticError {
            error,
            managed_chain: Vec::new(),
            chain_truncated: false,
            host_boundary_backtrace: None,
        };
        let mark = self.transient_roots.len();
        let prepared = (|| -> Result<(MethodHandle, Vec<Value>)> {
            let token = self.assembly(assembly)?.entry_point;
            if token == 0 {
                return Err(Error::MissingMethod(
                    "assembly has no managed entry point".into(),
                ));
            }
            let count = self
                .assembly(assembly)?
                .method(token)?
                .signature
                .params
                .len();
            let values = match count {
                0 => Vec::new(),
                1 => {
                    let mut values = Vec::new();
                    for argument in args {
                        let value = Value::Object(self.string(argument)?);
                        self.transient_roots.push(value.clone());
                        values.push(value);
                    }
                    let object = self.heap.allocate(ObjectData::Array {
                        element_type: TypeHandle::builtin(14),
                        lengths: vec![values.len()],
                        lower_bounds: vec![0],
                        elements: values.into(),
                    })?;
                    self.transient_roots.push(Value::Object(object));
                    vec![Value::Object(object)]
                }
                _ => {
                    return Err(Error::InvalidProgram(
                        "unsupported entry point signature".into(),
                    ))
                }
            };
            self.select_entry_for_invocation(assembly)?;
            Ok((MethodHandle::new(assembly, token), values))
        })();
        let result = match prepared {
            Ok((method, values)) => self.invoke_diagnostic(method, &values, native_backtrace),
            Err(error) => Err(host_error(error)),
        };
        self.transient_roots.truncate(mark);
        match result? {
            None => Ok(0),
            Some(Value::I32(value)) => Ok(value),
            _ => Err(host_error(Error::InvalidProgram(
                "entry point return type must be void/int32".into(),
            ))),
        }
    }
}

fn quoted(value: &str) -> String {
    use std::fmt::Write;
    let mut result = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            c if c <= '\u{1f}' => {
                write!(result, "\\u{:04x}", c as u32).unwrap();
            }
            c => result.push(c),
        }
    }
    result.push('"');
    result
}
impl DiagnosticError {
    pub fn to_json(&self) -> String {
        let chain=self.managed_chain.iter().map(|record|{
            let frames=record.frames.iter().map(|frame|{
                let source=frame.source.as_ref().map(|s|format!("{{\"document\":{},\"il_offset\":{},\"start_line\":{},\"start_column\":{},\"end_line\":{},\"end_column\":{},\"logical_method_token\":{}}}",quoted(&s.document),s.il_offset,s.start_line,s.start_column,s.end_line,s.end_column,s.logical_method_token)).unwrap_or_else(||"null".into());
                format!("{{\"assembly\":{},\"assembly_name\":{},\"method_token\":{},\"type_name\":{},\"method_name\":{},\"il_offset\":{},\"source\":{},\"state_machine_kickoff\":{}}}",frame.assembly,quoted(&frame.assembly_name),frame.method_token,quoted(&frame.type_name),quoted(&frame.method_name),frame.il_offset,source,frame.state_machine_kickoff.as_deref().map(quoted).unwrap_or_else(||"null".into()))
            }).collect::<Vec<_>>().join(",");
            format!("{{\"type\":{},\"message\":{},\"stack_trace\":[{}],\"frames\":[{}],\"frames_truncated\":{}}}",quoted(&record.type_name),quoted(&record.message),record.stack_trace.iter().map(|s|quoted(s)).collect::<Vec<_>>().join(","),frames,record.frames_truncated)
        }).collect::<Vec<_>>().join(",");
        format!("{{\"schema_version\":2,\"error\":{},\"managed_chain\":[{}],\"chain_truncated\":{},\"host_boundary_backtrace\":{},\"native_capture_point\":{},\"foreign_native_stack_available\":false}}",self.error.to_json(),chain,self.chain_truncated,self.host_boundary_backtrace.as_deref().map(quoted).unwrap_or_else(||"null".into()),if self.host_boundary_backtrace.is_some(){quoted("host invocation return")}else{"null".into()})
    }
}
