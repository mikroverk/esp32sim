//! What the two native backends (AArch64 and x86-64) share: the executable memory, the helper table
//! compiled code calls through, and the call into it. Only the code generation (`emit`) differs.
use super::*;
#[cfg(target_arch = "aarch64")] use super::a64::emit;
#[cfg(target_arch = "x86_64")] use super::x64::emit;
use std::ffi::{c_int, c_void};

pub const AVAILABLE: bool = true;

/// The helper table compiled code calls through (field order = the offsets below).
#[repr(C)]
pub struct Helpers { exec: *const (), load: *const (), store: *const () }
pub(super) const H_EXEC: u32 = 0;
pub(super) const H_LOAD: u32 = 8;
pub(super) const H_STORE: u32 = 16;
impl Helpers {
    fn new<B: Bus>() -> Helpers { Helpers { exec: h_exec::<B> as *const (), load: h_load::<B> as *const (), store: h_store::<B> as *const () } }
}

extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
    #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))] fn munmap(addr: *mut c_void, len: usize) -> c_int;
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))] fn pthread_jit_write_protect_np(enabled: c_int);
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))] fn sys_icache_invalidate(start: *mut c_void, len: usize);
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))] fn __clear_cache(start: *mut c_void, end: *mut c_void);
}

/// Executable memory for one core's regions, and the instruction tables `h_exec` reads.
pub struct Jit { base: *mut u8, size: usize, used: usize, tables: Vec<Box<[Insn]>> }
// SAFETY: the mapping and the tables are owned by this value and only reached through it.
unsafe impl Send for Jit {}

// x86-64 macOS keeps the mapping, as the Xtensa JIT does (EX277): under Rosetta 2, test binaries that
// unmapped code in parallel threads failed.
#[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
impl Drop for Jit {
    // SAFETY: the mapping was created by `new` with this size and is not used afterwards.
    fn drop(&mut self) { unsafe { munmap(self.base as *mut c_void, self.size); } }
}

const CODE_BYTES: usize = 32 << 20;

impl Jit {
    pub fn new() -> Option<Box<Jit>> {
        #[cfg(target_os = "macos")] let flags = 0x0002 | 0x1000 | 0x0800;   // PRIVATE | ANON | JIT
        #[cfg(target_os = "linux")] let flags = 0x0002 | 0x0020;            // PRIVATE | ANONYMOUS
        // SAFETY: a fresh anonymous mapping; failure is checked before the pointer is kept.
        let p = unsafe { mmap(std::ptr::null_mut(), CODE_BYTES, 7, flags, -1, 0) };
        if p as isize == -1 || p.is_null() { return None; }
        Some(Box::new(Jit { base: p as *mut u8, size: CODE_BYTES, used: 0, tables: Vec::new() }))
    }
    /// Forget all code (the caller forgets every block that refers to it).
    pub fn reset(&mut self) { self.used = 0; self.tables.clear(); }
    pub fn bytes(&self) -> usize { self.used }

    fn write(&mut self, code: &[u8]) -> Option<u32> {
        let bytes = code.len();
        if self.used + bytes > self.size { return None; }
        let off = self.used;
        // SAFETY: the range is inside the mapping (checked above) and nothing runs code
        // from it while it is written.
        unsafe {
            // x86-64 keeps instruction fetch coherent with stores: no write protection or flush
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))] pthread_jit_write_protect_np(0);
            std::ptr::copy_nonoverlapping(code.as_ptr(), self.base.add(off), bytes);
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))] pthread_jit_write_protect_np(1);
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))] sys_icache_invalidate(self.base.add(off) as *mut c_void, bytes);
            #[cfg(all(target_os = "linux", target_arch = "aarch64"))] __clear_cache(self.base.add(off) as *mut c_void, self.base.add(off + bytes) as *mut c_void);
        }
        self.used += bytes;
        Some(off as u32)
    }

    /// The block's code `compile` returned as `code`.
    pub fn entry(&self, code: u32) -> Code { Code(self.base.wrapping_add(code as usize)) }

    /// Run the region at `code` with `budget` instructions left (at least its entry block's).
    /// # Safety
    /// `code` must come from `entry` of a live `Jit` since its last `reset`, for a block that
    /// is still the one in memory (the caller's version check).
    pub unsafe fn call<B: Bus>(code: Code, cpu: &mut Cpu, bus: &mut B, ctx: &mut Ctx, budget: u32) -> u64 {
        let h = Helpers::new::<B>();
        type F<B> = unsafe extern "C" fn(*mut Cpu, *mut B, *const Helpers, *mut Ctx, u32) -> u64;
        let f: F<B> = std::mem::transmute::<*const u8, F<B>>(code.0);
        f(cpu, bus, &h, ctx, budget)
    }

    /// Compile a region: the code of each of its blocks as an entry (`Region::members`
    /// order). Refused when the layout does not fit the encodings used.
    pub fn compile<B: Bus>(&mut self, r: &Region) -> Result<Vec<u32>, NoCode> {
        let tables: Vec<Box<[Insn]>> = r.blocks.iter().map(|b| b.insns.clone().into_boxed_slice()).collect();
        let (code, entries) = emit(r, &tables).ok_or(NoCode::Refused)?;
        let off = self.write(&code).ok_or(NoCode::Full)?;
        self.tables.extend(tables);
        Ok(entries.into_iter().map(|e| off + e as u32).collect())
    }
}
