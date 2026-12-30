//! What both native backends (AArch64 and x86-64) share: the executable code cache, the helpers
//! generated code calls back into, the exit codes and `run`. Only the instruction encoding differs.
use crate::block::BlockInsn;
use crate::bus::{Bus, FastMem};
use crate::exec::exec_insn;
use crate::state::Cpu;
use std::ffi::{c_int, c_void};

pub const AVAILABLE: bool = true;
pub const NONE: u32 = u32::MAX;
pub(super) const EXIT_END: u32 = 0; pub(super) const EXIT_LEFT: u32 = 1; pub(super) const EXIT_TRAP: u32 = 2; pub(super) const EXIT_CUT: u32 = 3; pub(super) const EXIT_TRAP_PRE: u32 = 4;

// Generated code and the helpers it calls use one ABI on every host of an architecture: x86-64 blocks
// are System V code, on Windows too, where rustc converts at `run` and at each helper.
#[cfg(target_arch = "x86_64")] macro_rules! guest_abi { ($(#[$doc:meta])* fn $($rest:tt)*) => { $(#[$doc])* extern "sysv64" fn $($rest)* } }
#[cfg(target_arch = "aarch64")] macro_rules! guest_abi { ($(#[$doc:meta])* fn $($rest:tt)*) => { $(#[$doc])* extern "C" fn $($rest)* } }

// ------------------------------------------------------------------ executable memory
#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn VirtualAlloc(addr: *mut c_void, len: usize, kind: u32, protect: u32) -> *mut c_void;
    fn VirtualFree(addr: *mut c_void, len: usize, kind: u32) -> c_int;
}
#[cfg(not(windows))]
extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
    #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))] fn munmap(addr: *mut c_void, len: usize) -> c_int;
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))] fn pthread_jit_write_protect_np(enabled: c_int);
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))] fn sys_icache_invalidate(start: *mut c_void, len: usize);
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))] fn __clear_cache(start: *mut c_void, end: *mut c_void);
}

/// On Windows only the first `committed` bytes of the range may be written (`commit`).
pub struct CodeCache { base: *mut u8, size: usize, used: usize, #[cfg(windows)] committed: usize }
// SAFETY: Moving the cache transfers ownership of its process-local mapping. Access to the
// mapping remains synchronized through the cache.
unsafe impl Send for CodeCache {}
// SAFETY: Shared access cannot mutate the mapping, and generated code is published only while
// the cache is exclusively borrowed.
unsafe impl Sync for CodeCache {}

// Every `Cpu` owns one cache (`BlockCache::new`, its `Clone` too): unmap the reservation and the
// pages it wrote, or a host that builds many machines (a test runner) keeps them all.
// Not on x86-64 macOS: under Rosetta 2 an x86-64 test binary failed (wrong results, a SIGBUS)
// when its tests unmapped caches in parallel, and passed without the unmap. A likely cause is
// Rosetta's translation cache for code at an address another thread maps again; not proven.
// Intel Macs are the only other hosts this leaves leaking.
#[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
impl Drop for CodeCache {
    fn drop(&mut self) {
        // SAFETY: `base` and `size` are the mapping `new` made, owned only by this cache; no
        // generated code runs while it is dropped (`run` borrows the cache's owner).
        unsafe {
            #[cfg(not(windows))] munmap(self.base as *mut c_void, self.size);
            #[cfg(windows)] VirtualFree(self.base as *mut c_void, 0, 0x8000);   // MEM_RELEASE: the whole mapping
        }
    }
}

/// Windows charges committed memory against RAM and the page file at once, written or not, so the cache commits this
/// much at a time. Well over a block (`MAX_BLOCK_CODE`).
#[cfg(windows)]
const COMMIT_STEP: usize = 1 << 20;

impl CodeCache {
    pub fn new(size: usize) -> Option<CodeCache> {
        // x86-64 needs MAP_JIT only under the hardened runtime, but accepts it without one
        #[cfg(target_os = "macos")] let flags = 0x0002 | 0x1000 | 0x0800;   // PRIVATE | ANON | JIT
        #[cfg(target_os = "linux")] let flags = 0x0002 | 0x0020;            // PRIVATE | ANONYMOUS
        // SAFETY: A null address lets the operating system select the mapping. The length and
        // integer flags borrow no memory, and failure is checked before the pointer is stored.
        #[cfg(not(windows))] let p = unsafe { mmap(std::ptr::null_mut(), size, 7, flags, -1, 0) };
        // SAFETY: as above. MEM_RESERVE, PAGE_EXECUTE_READWRITE; null on failure.
        #[cfg(windows)] let p = unsafe { VirtualAlloc(std::ptr::null_mut(), size, 0x2000, 0x40) };
        if p as isize == -1 || p.is_null() { return None; }
        #[cfg(not(windows))] return Some(CodeCache { base: p as *mut u8, size, used: 0 });
        #[cfg(windows)] {
            // Without the first step there is no room for any block: no JIT, as when the reservation fails.
            let mut cache = CodeCache { base: p as *mut u8, size, used: 0, committed: 0 };
            cache.commit(size.min(1)).then_some(cache)
        }
    }
    /// Make the first `end` bytes writable. If the system has no memory for more, what is committed becomes the whole
    /// cache: it is then flushed and filled again like any full one.
    #[cfg(windows)]
    fn commit(&mut self, end: usize) -> bool {
        if end <= self.committed { return true; }
        let to = end.next_multiple_of(COMMIT_STEP).min(self.size);
        // SAFETY: The range lies in the reservation `new` made, past what is committed, so no live page changes.
        // MEM_COMMIT, PAGE_EXECUTE_READWRITE; null on failure.
        let p = unsafe { VirtualAlloc(self.base.add(self.committed) as *mut c_void, to - self.committed, 0x1000, 0x40) };
        if p.is_null() { self.size = self.committed; return false; }
        self.committed = to;
        true
    }
    pub fn remaining(&self) -> usize { self.size - self.used }
    pub fn used(&self) -> usize { self.used }
    pub fn reset(&mut self) { self.used = 0; }
    /// Append machine code; returns its byte offset in the cache.
    pub(super) fn write(&mut self, code: &[u8]) -> Option<u32> {
        let bytes = code.len();
        if self.used + bytes > self.size { return None; }
        #[cfg(windows)] if !self.commit(self.used + bytes) { return None; }
        let off = self.used;
        // SAFETY: The checks above keep the destination range inside the owned, committed mapping. The
        // source slice is distinct, and the exclusive cache borrow prevents concurrent writes.
        // The cache-maintenance calls receive exactly the initialized code range.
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
    /// Copy the executable address without retaining a reference to this cache.
    /// Calling it requires the published-code and lifetime guarantees of `run`.
    pub fn entry_point(&self, off: u32) -> *const u8 {
        self.base.wrapping_add(off as usize)
    }
}

// ------------------------------------------------------------------ helpers called from generated code
/// Function pointers the generated code calls; field order is the offset table below.
#[repr(C)]
pub struct Helpers { read8: *const (), read16: *const (), read32: *const (), write8: *const (), write16: *const (), write32: *const (), exec: *const (), raise_mem: *const (), overflow: *const (), pie: *const (), exec_mem: *const () }
pub(super) const H_READ8: u32 = 0; pub(super) const H_READ16: u32 = 8; pub(super) const H_READ32: u32 = 16;
pub(super) const H_WRITE8: u32 = 24; pub(super) const H_WRITE16: u32 = 32; pub(super) const H_WRITE32: u32 = 40;
pub(super) const H_EXEC: u32 = 48; pub(super) const H_RAISE_MEM: u32 = 56; pub(super) const H_OVERFLOW: u32 = 64; pub(super) const H_PIE: u32 = 72;
pub(super) const H_EXEC_MEM: u32 = 80;

/// Loads return the value in the low word, bit 32 = fault, bit 33 = the bus wants the block to end.
macro_rules! read_helper {
    ($name:ident, $f:ident) => {
        guest_abi! { fn $name<B: Bus>(bus: *mut B, addr: u32, pc: u32) -> u64 {
            // SAFETY: Compiled blocks pass the exclusive bus pointer supplied to `run`, and
            // the helper returns before generated code resumes.
            let bus = unsafe { &mut *bus };
            bus.note_pc(pc);
            match bus.$f(addr) { Ok(v) => v as u64 | (bus.block_break() as u64) << 33, Err(_) => 1 << 32 }
        } }
    };
}
read_helper!(h_read8, read8);
read_helper!(h_read16, read16);
read_helper!(h_read32, read32);
/// Stores return bit 0 = fault, bit 1 = block must end.
macro_rules! write_helper {
    ($name:ident, $f:ident, $t:ty) => {
        guest_abi! { fn $name<B: Bus>(bus: *mut B, addr: u32, v: u32, pc: u32) -> u32 {
            // SAFETY: Compiled blocks pass the exclusive bus pointer supplied to `run`, and
            // the helper returns before generated code resumes.
            let bus = unsafe { &mut *bus };
            bus.note_pc(pc);
            match bus.$f(addr, v as $t) { Ok(()) => (bus.block_break() as u32) << 1, Err(_) => 1 }
        } }
    };
}
write_helper!(h_write8, write8, u8);
write_helper!(h_write16, write16, u16);
write_helper!(h_write32, write32, u32);
guest_abi! {
/// Run one instruction through the interpreter. Bit 0 = trap (stored in `cpu.jit_trap`), bit 1 = block must end.
fn h_exec<B: Bus>(cpu: *mut Cpu, bus: *mut B, insn: *const BlockInsn, pc: u32) -> u32 {
    // SAFETY: The CPU and bus pointers are the exclusive pointers supplied to `run`, and the
    // instruction points into the stable block arena for the duration of that call.
    // Copy before borrowing Cpu: its owned arena must not remain shared through i.
    let i = unsafe { *insn };
    let (cpu, bus) = unsafe { (&mut *cpu, &mut *bus) };
    cpu.pc = pc;
    bus.note_pc(pc);
    match exec_insn(cpu, bus, &i.insn) { Ok(()) => (bus.block_break() as u32) << 1, Err(t) => { cpu.jit_trap = Some(t); 1 } }
} }
guest_abi! {
/// `h_exec` for an instruction that may access data memory (`exec::accesses_memory`). A run over several
/// quanta (EX133) stops in front of a device register, which must be asked before the instruction runs:
/// the interpreter would turn the bus's refusal into a guest exception. The result is a trap with none
/// stored, and `block::retire` takes the instruction off the count.
fn h_exec_mem<B: Bus>(cpu: *mut Cpu, bus: *mut B, insn: *const BlockInsn, pc: u32) -> u32 {
    {
        // SAFETY: as for h_exec; these borrows end before it takes its own.
        let (i, cpu, bus) = unsafe { (*insn, &mut *cpu, &mut *bus) };
        if bus.refuses_deferred() && crate::exec::defer_instruction(cpu, bus, &i.insn) { cpu.pc = pc; return 1; }
    }
    h_exec(cpu, bus, insn, pc)
} }
/// The helper that runs `i` in the interpreter.
pub(super) fn exec_helper(i: &crate::decode::Insn) -> u32 {
    if i.op == crate::decode::Op::Pie { H_PIE } else if crate::exec::accesses_memory(i) { H_EXEC_MEM } else { H_EXEC }
}
guest_abi! {
/// A PIE instruction straight into `pie::exec`, skipping `exec_insn`'s dispatch. PIE never
/// transfers control, so its tail is `exec_insn`'s fall-through tail: the zero-overhead loop
/// back-edge, then the PC. Same calling convention and result bits as `h_exec`.
fn h_pie<B: Bus>(cpu: *mut Cpu, bus: *mut B, insn: *const BlockInsn, pc: u32) -> u32 {
    // SAFETY: as for h_exec: exclusive CPU and bus pointers from `run`, and an instruction in
    // the stable block arena, copied before the CPU is borrowed.
    let i = unsafe { *insn };
    let (cpu, bus) = unsafe { (&mut *cpu, &mut *bus) };
    cpu.pc = pc;
    if bus.refuses_deferred() && crate::exec::defer_instruction(cpu, bus, &i.insn) { return 1; }
    bus.note_pc(pc);
    match crate::pie::exec(cpu, bus, &i.insn) {
        Ok(()) => {
            let mut next = pc.wrapping_add(i.insn.len as u32);
            if next == cpu.lend && cpu.lcount != 0 {
                cpu.lcount = cpu.lcount.wrapping_sub(1);
                next = cpu.lbeg;
            }
            cpu.pc = next;
            (bus.block_break() as u32) << 1
        }
        Err(t) => { cpu.jit_trap = Some(t); 1 }
    }
} }
guest_abi! { fn h_raise_mem<B: Bus>(cpu: *mut Cpu, cause: u32, addr: u32, pc: u32, bus: *const B) {
    // SAFETY: Compiled blocks pass the exclusive CPU and bus pointers supplied to `run`, and the
    // helper returns before generated code resumes.
    let (cpu, bus) = unsafe { (&mut *cpu, &*bus) };
    cpu.pc = pc;
    // not a fault: the bus refused a device register (`Bus::refuses_deferred`)
    if bus.refuses_deferred() && bus.deferred() { return; }
    let t = cpu.raise_mem(cause, addr);
    cpu.jit_trap = Some(t);
} }
guest_abi! { fn h_overflow(cpu: *mut Cpu, max_ar: u32, pc: u32) -> u32 {
    // SAFETY: Compiled blocks pass the exclusive CPU pointer supplied to `run`, and the helper
    // returns before generated code resumes.
    let cpu = unsafe { &mut *cpu };
    cpu.pc = pc;
    match cpu.check_overflow(max_ar as u8) { Some(t) => { cpu.jit_trap = Some(t); 1 } None => 0 }
} }

impl Helpers {
    pub const fn new<B: Bus>() -> Helpers {
        Helpers {
            read8: h_read8::<B> as *const (), read16: h_read16::<B> as *const (), read32: h_read32::<B> as *const (),
            write8: h_write8::<B> as *const (), write16: h_write16::<B> as *const (), write32: h_write32::<B> as *const (),
            exec: h_exec::<B> as *const (), raise_mem: h_raise_mem::<B> as *const (), overflow: h_overflow as *const (),
            pie: h_pie::<B> as *const (), exec_mem: h_exec_mem::<B> as *const (),
        }
    }

    /// Promote the immutable table for this concrete Bus type outside any Cpu.
    /// Pointer-valued fields allow constant evaluation without exposing addresses.
    pub fn shared<B: Bus>() -> &'static Helpers {
        &const { Helpers::new::<B>() }
    }
}

// The generated code loads use these byte offsets and pointer width directly.
const _: () = {
    assert!(std::mem::size_of::<Helpers>() == 88);
    assert!(std::mem::align_of::<Helpers>() == 8);
    assert!(std::mem::offset_of!(Helpers, read8) == H_READ8 as usize);
    assert!(std::mem::offset_of!(Helpers, read16) == H_READ16 as usize);
    assert!(std::mem::offset_of!(Helpers, read32) == H_READ32 as usize);
    assert!(std::mem::offset_of!(Helpers, write8) == H_WRITE8 as usize);
    assert!(std::mem::offset_of!(Helpers, write16) == H_WRITE16 as usize);
    assert!(std::mem::offset_of!(Helpers, write32) == H_WRITE32 as usize);
    assert!(std::mem::offset_of!(Helpers, exec) == H_EXEC as usize);
    assert!(std::mem::offset_of!(Helpers, raise_mem) == H_RAISE_MEM as usize);
    assert!(std::mem::offset_of!(Helpers, overflow) == H_OVERFLOW as usize);
    assert!(std::mem::offset_of!(Helpers, pie) == H_PIE as usize);
    assert!(std::mem::offset_of!(Helpers, exec_mem) == H_EXEC_MEM as usize);
};

/// Run compiled code. Returns `done | code << 16`; see the EXIT_* codes.
///
/// # Safety
/// `code` must be an address returned by `CodeCache::entry_point` for live code produced
/// by `compile`, and `entry` must be an instruction offset recorded by that compilation.
/// The owning cache must remain alive and cannot reset or overwrite the code until return. `h` must have been created by
/// `Helpers::new::<B>()`. The backing `BlockInsn` slice passed to `compile` must remain alive
/// and unmoved until `code` can no longer run because fallback paths embed pointers into it.
/// Code compiled with `fast = true` requires `Some(fm)`; it must describe `bus`, including
/// valid unmoved backing buffers for its TLB entries, and remain valid for this call.
pub unsafe fn run<B: Bus>(code: *const u8, cpu: &mut Cpu, bus: &mut B, h: &Helpers, budget: u32, entry: u32, fm: Option<FastMem>) -> u32 {
    // SAFETY: The caller guarantees that `code` names a live compiled entry point in this
    // cache with the declared ABI and concrete bus type.
    let f: guest_abi!(fn(*mut Cpu, *mut B, *const Helpers, u32, u32, *const crate::bus::TlbEntry, *mut u32) -> u32) = unsafe { std::mem::transmute(code) };
    let (tlb, pv) = match fm { Some(m) => (m.tlb, m.page_ver), None => (std::ptr::null(), std::ptr::null_mut()) };
    f(cpu, bus, h, budget, entry, tlb, pv)
}
pub const CODE_END: u32 = EXIT_END; pub const CODE_LEFT: u32 = EXIT_LEFT; pub const CODE_TRAP: u32 = EXIT_TRAP;
pub const CODE_CUT: u32 = EXIT_CUT; pub const CODE_TRAP_PRE: u32 = EXIT_TRAP_PRE;

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_code_cache_commits_as_code_is_written() {
        let mut cache = CodeCache::new(3 * COMMIT_STEP / 2).unwrap();
        assert_eq!((cache.committed, cache.remaining()), (COMMIT_STEP, 3 * COMMIT_STEP / 2));
        assert_eq!(cache.write(&vec![0x90; COMMIT_STEP - 1]), Some(0));
        assert_eq!(cache.committed, COMMIT_STEP);
        assert_eq!(cache.write(&[0x90, 0xc3]), Some(COMMIT_STEP as u32 - 1), "across the step");
        assert_eq!(cache.committed, 3 * COMMIT_STEP / 2, "the last step ends with the range");
        assert_eq!(cache.write(&vec![0; COMMIT_STEP]), None, "full");
        cache.reset();
        assert_eq!((cache.committed, cache.write(&[0xc3])), (3 * COMMIT_STEP / 2, Some(0)), "a flush keeps the memory");
    }

    #[test]
    fn a_failed_commit_leaves_a_smaller_cache() {
        let mut cache = CodeCache::new(2 * COMMIT_STEP).unwrap();
        // Nothing is reserved at the top of the address space, so committing there fails as it does without memory.
        let base = std::mem::replace(&mut cache.base, std::ptr::without_provenance_mut(usize::MAX - 2 * COMMIT_STEP + 1));
        assert!(!cache.commit(COMMIT_STEP + 1));
        cache.base = base;
        assert_eq!((cache.size, cache.committed), (COMMIT_STEP, COMMIT_STEP));
        assert_eq!(cache.write(&vec![0x90; COMMIT_STEP]), Some(0));
        assert_eq!(cache.write(&[0x90]), None);
        cache.reset();
        assert_eq!(cache.write(&[0x90]), Some(0));
    }
}
