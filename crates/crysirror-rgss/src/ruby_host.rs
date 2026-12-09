// SPDX-License-Identifier: MPL-2.0
use super::Assets;

/// eval and require share the guest compiler. File names only resolve beneath
/// the selected game's asset capability, including mounted RGSS containers.
pub(super) struct RubyHost(pub Assets, pub u8);
impl crysirror_ruby::Host for RubyHost {
    fn compile(
        &mut self,
        source: &[u8],
        options: &crysirror_ruby::EvalOptions<'_>,
    ) -> Result<Vec<u8>, String> {
        if source.len() > 4 << 20 {
            return Err("RGSS eval source limit".into());
        }
        let opts = crysirror_ruby::compile::Options {
            filename: options.filename,
            line: options.line,
            dialect: super::dialect(self.1),
            scopes: options.scopes,
        };
        crysirror_ruby::compile::compile(source, &opts).map_err(|e| e.to_string())
    }
    fn read_file(&mut self, name: &str) -> Option<Vec<u8>> {
        let path = self.0.resolve(name, &[]).ok()?;
        self.0.read(&path, 4 << 20).ok()
    }
}
