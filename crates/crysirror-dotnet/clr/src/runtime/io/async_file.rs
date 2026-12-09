//! A prepared file operation contains owned native data and no managed pointers.
use super::*;

pub(in crate::runtime) struct NativeFileOperation {
    file: FileData,
    path: PathBuf,
    gate: std::sync::Arc<std::sync::Mutex<()>>,
    kind: i32,
    bytes: Vec<u8>,
}
impl NativeFileOperation {
    pub(in crate::runtime) fn run(mut self) -> Result<Vec<u8>> {
        let _guard = self.gate.lock().unwrap_or_else(|error| error.into_inner());
        match self.kind {
            0 => {
                let count = self
                    .file
                    .read(&mut self.bytes)
                    .map_err(|error| io_error(error, Some(&self.path)))?;
                self.bytes.truncate(count);
                Ok(self.bytes)
            }
            1 => {
                self.file
                    .write_all(&self.bytes)
                    .map_err(|error| io_error(error, Some(&self.path)))?;
                Ok(Vec::new())
            }
            2 => {
                self.file
                    .flush()
                    .map_err(|error| io_error(error, Some(&self.path)))?;
                Ok(Vec::new())
            }
            _ => Err(invalid("invalid native stream operation")),
        }
    }
}
impl Runtime {
    pub(in crate::runtime) fn io_validate_file_operation(
        &self,
        object: ObjectRef,
        kind: i32,
    ) -> Result<()> {
        let resource = self.io_state.files.get(&object).ok_or_else(disposed)?;
        if kind == 0 && resource.access & 1 == 0 {
            return Err(not_supported("stream is not readable"));
        }
        if kind == 1 && resource.access & 2 == 0 {
            return Err(not_supported("stream is not writable"));
        }
        Ok(())
    }
    pub(in crate::runtime) fn io_prepare_file_operation(
        &self,
        object: ObjectRef,
        kind: i32,
        mut bytes: Vec<u8>,
        count: usize,
    ) -> Result<NativeFileOperation> {
        let resource = self.io_state.files.get(&object).ok_or_else(disposed)?;
        let metadata = resource
            .file
            .metadata()
            .map_err(|error| io_error(error, Some(&resource.path)))?;
        if !metadata.file_type().is_file() {
            return Err(Error::Unsupported("asynchronous non-regular FileStream I/O requires an interruptible platform backend".into()));
        }
        if kind == 0 && resource.access & 1 == 0 {
            return Err(not_supported("stream is not readable"));
        }
        if kind == 1 && resource.access & 2 == 0 {
            return Err(not_supported("stream is not writable"));
        }
        let file = resource.file.clone();
        if kind == 0 {
            bytes
                .try_reserve_exact(count)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            bytes.resize(count, 0);
        }
        Ok(NativeFileOperation {
            file,
            path: resource.path.clone(),
            gate: resource.async_gate.clone(),
            kind,
            bytes,
        })
    }
}

impl Runtime {
    pub(in crate::runtime) fn io_memory_async_copy_source(
        &mut self,
        object: ObjectRef,
    ) -> Result<(Value, i32, i32)> {
        let mut state = self.io_memory_state(object)?;
        if !state.open {
            return Err(disposed());
        }
        let count = state.length.saturating_sub(state.position);
        let offset = state.position;
        state.position += count;
        self.io_save_memory(object, &state)?;
        Ok((Value::Object(state.buffer), offset as i32, count as i32))
    }
}
