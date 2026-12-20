// Appended to the end of xtensa-lx7/src/block.rs in every tree measured under the runner (not committed):
// it prints each core's build count when the machine is dropped.
impl Drop for BlockCache {
    fn drop(&mut self) {
        if self.builds > 0 {
            eprintln!("[jit-stats] jit_enabled={} code={} compiled={} jit_instructions={} builds={} flushes={}",
                self.jit_enabled, self.code.is_some(), self.compiled, self.jit_instructions, self.builds, self.flushes);
        }
    }
}
