// SPDX-License-Identifier: MPL-2.0
use super::Assets;

/// eval and require share the guest compiler. File names only resolve beneath
/// the selected game's asset capability, including mounted RGSS containers.
pub(super) struct RubyHost(pub Assets, pub u8);
impl sabiruby::Host for RubyHost {
    fn compile(
        &mut self,
        source: &[u8],
        options: &sabiruby::EvalOptions<'_>,
    ) -> Result<Vec<u8>, String> {
        if source.len() > 4 << 20 {
            return Err("RGSS eval source limit".into());
        }
        let opts = sabiruby_compiler::Options {
            filename: options.filename.into(),
            debug_info: options.debug_info,
            ..Default::default()
        };
        let source =
            super::ruby18::source(self.1, source, options.scopes).map_err(|e| e.to_string())?;
        sabiruby_compiler::compile_eval(&source, &opts, options.line, options.scopes)
            .map_err(|e| e.to_string())
    }
    fn read_file(&mut self, name: &str) -> Option<Vec<u8>> {
        let path = self.0.resolve(name, &[]).ok()?;
        self.0.read(&path, 4 << 20).ok()
    }
}
