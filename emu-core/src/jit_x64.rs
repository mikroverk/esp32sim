//! A tiny x86-64 encoder: only the instructions the block compiler emits, 32-bit operations unless
//! the name ends in `_q`. Every encoding is checked against clang's assembler:
//! `tests::encodings_match_fixture` compares with the fixture `tests::external_encodings_match_clang`
//! regenerates. Branches always take the rel32 form, so a block never needs relaxing.
#![allow(dead_code)]

pub type Reg = u8;
pub const RAX: Reg = 0; pub const RCX: Reg = 1; pub const RDX: Reg = 2; pub const RBX: Reg = 3;
pub const RSP: Reg = 4; pub const RBP: Reg = 5; pub const RSI: Reg = 6; pub const RDI: Reg = 7;
pub const R8: Reg = 8; pub const R9: Reg = 9; pub const R10: Reg = 10; pub const R11: Reg = 11;
pub const R12: Reg = 12; pub const R13: Reg = 13; pub const R14: Reg = 14; pub const R15: Reg = 15;

/// Condition codes (the low nibble of `jcc`, `setcc`, `cmovcc`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cond { O = 0, No = 1, B = 2, Ae = 3, E = 4, Ne = 5, Be = 6, A = 7, S = 8, Ns = 9, P = 10, Np = 11, L = 12, Ge = 13, Le = 14, G = 15 }
impl Cond { pub fn invert(self) -> Cond {
    use Cond::*; match self { O => No, No => O, B => Ae, Ae => B, E => Ne, Ne => E, Be => A, A => Be, S => Ns, Ns => S, P => Np, Np => P, L => Ge, Ge => L, Le => G, G => Le } } }

/// The group-1 ALU operations (the `/digit` of opcodes 0x81 and 0x83).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Alu { Add = 0, Or = 1, And = 4, Sub = 5, Xor = 6, Cmp = 7 }

/// Shift and rotate operations (the `/digit` of opcodes 0xC1, 0xD1 and 0xD3).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sh { Rol = 0, Ror = 1, Shl = 4, Shr = 5, Sar = 7 }

/// Scalar single-precision operations (the second opcode byte).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ss { Add = 0x58, Mul = 0x59, Sub = 0x5c, Div = 0x5e }

/// Packed-integer operations (the second opcode byte, after 0x66 0x0f).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Px {
    Movdqa = 0x6f, Unpcklbw = 0x60, Unpcklwd = 0x61, Unpckldq = 0x62, Packsswb = 0x63, Unpckhbw = 0x68, Unpckhwd = 0x69, Unpckhdq = 0x6a, Packssdw = 0x6b,
    Cmpgtb = 0x64, Cmpgtw = 0x65, Cmpgtd = 0x66, Cmpeqb = 0x74, Cmpeqw = 0x75, Cmpeqd = 0x76,
    Srld = 0xd2, Srad = 0xe2, Mullw = 0xd5, Mulhuw = 0xe4, Mulhw = 0xe5,
    Subsb = 0xe8, Subsw = 0xe9, Minsw = 0xea, Addsb = 0xec, Addsw = 0xed, Maxsw = 0xee, And = 0xdb, Or = 0xeb, Xor = 0xef,
}
/// Packed shifts by an immediate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PxShift { Sraw, Sllw, Srad, Slld }
impl PxShift { fn code(self) -> (u8, u8) { match self { PxShift::Sraw => (0x71, 4), PxShift::Sllw => (0x71, 6), PxShift::Srad => (0x72, 4), PxShift::Slld => (0x72, 6) } } }

/// A memory operand `[base + index * (1 << scale) + disp]`.
#[derive(Clone, Copy)]
pub struct Mem { base: Reg, index: Option<(Reg, u8)>, disp: i32 }
pub fn mem(base: Reg, disp: i32) -> Mem { Mem { base, index: None, disp } }
pub fn mem_idx(base: Reg, index: Reg, scale: u8, disp: i32) -> Mem { debug_assert!(index != RSP && scale < 4); Mem { base, index: Some((index, scale)), disp } }

#[derive(Clone, Copy)]
pub struct Label(pub usize);

pub struct Asm {
    pub code: Vec<u8>,
    labels: Vec<Option<usize>>,
    /// (position of a rel32 field, label): the field holds target − (position + 4)
    fixups: Vec<(usize, usize)>,
}

#[allow(clippy::new_without_default, reason = "assembler construction reserves its expected code capacity")]
impl Asm {
    pub fn new() -> Self { Asm { code: Vec::with_capacity(1024), labels: Vec::new(), fixups: Vec::new() } }
    #[allow(clippy::len_without_is_empty, reason = "the length is exposed as a code offset, not as a collection API")]
    pub fn len(&self) -> usize { self.code.len() }
    pub fn here(&self) -> usize { self.code.len() }
    fn b(&mut self, v: u8) { self.code.push(v); }
    fn d32(&mut self, v: u32) { self.code.extend_from_slice(&v.to_le_bytes()); }

    pub fn label(&mut self) -> Label { self.labels.push(None); Label(self.labels.len() - 1) }
    pub fn bind(&mut self, l: Label) { self.labels[l.0] = Some(self.code.len()); }
    pub fn is_bound(&self, l: Label) -> bool { self.labels[l.0].is_some() }
    fn rel32(&mut self, l: Label) { self.fixups.push((self.code.len(), l.0)); self.d32(0); }

    /// Resolve every branch to its label; every label must be bound.
    pub fn finish(mut self) -> Vec<u8> {
        for (at, l) in std::mem::take(&mut self.fixups) {
            let target = self.labels[l].expect("unbound label");
            let off = target as i64 - (at as i64 + 4);
            assert!(i32::try_from(off).is_ok());
            self.code[at..at + 4].copy_from_slice(&(off as i32).to_le_bytes());
        }
        self.code
    }

    // ---------------------------------------------------------------- prefixes and operands
    /// REX when needed: `w` for 64-bit operands, `byte` when `r`/`b` name a byte register
    /// spl/bpl/sil/dil (which only exist with a REX prefix).
    fn rex(&mut self, w: bool, r: Reg, x: Reg, b: Reg, byte: bool) {
        let v = 0x40 | (w as u8) << 3 | (r >> 3) << 2 | (x >> 3) << 1 | (b >> 3);
        if v != 0x40 || (byte && ((4..8).contains(&r) || (4..8).contains(&b))) { self.b(v); }
    }
    fn modrm(&mut self, md: u8, reg: Reg, rm: Reg) { self.b(md << 6 | (reg & 7) << 3 | (rm & 7)); }
    /// Opcode with a register-direct ModRM: `reg` in the reg field, `rm` in r/m.
    fn op_rr(&mut self, w: bool, byte: bool, op: &[u8], reg: Reg, rm: Reg) { self.rex(w, reg, 0, rm, byte); self.code.extend_from_slice(op); self.modrm(3, reg, rm); }
    /// Opcode with a memory ModRM (and SIB/displacement as the operand needs).
    fn op_rm(&mut self, w: bool, byte: bool, op: &[u8], reg: Reg, m: Mem) {
        let x = m.index.map_or(0, |(i, _)| i);
        self.rex(w, reg, x, m.base, byte);
        self.code.extend_from_slice(op);
        self.mem_operand(reg, m);
    }
    fn mem_operand(&mut self, reg: Reg, m: Mem) {
        let b = m.base & 7;
        // rbp/r13 as a base have no displacement-free form; rsp/r12 always need a SIB byte
        let md = if m.disp == 0 && b != 5 { 0 } else if i8::try_from(m.disp).is_ok() { 1 } else { 2 };
        match m.index {
            None if b == 4 => { self.modrm(md, reg, 4); self.b(0x24); }
            None => self.modrm(md, reg, b),
            Some((i, s)) => { self.modrm(md, reg, 4); self.b(s << 6 | (i & 7) << 3 | b); }
        }
        match md { 1 => self.b(m.disp as i8 as u8), 2 => self.d32(m.disp as u32), _ => {} }
    }

    // ---------------------------------------------------------------- moves
    pub fn mov(&mut self, dst: Reg, src: Reg) { self.op_rr(false, false, &[0x89], src, dst); }
    pub fn mov_q(&mut self, dst: Reg, src: Reg) { self.op_rr(true, false, &[0x89], src, dst); }
    pub fn mov_ri(&mut self, dst: Reg, imm: u32) { self.rex(false, 0, 0, dst, false); self.b(0xb8 + (dst & 7)); self.d32(imm); }
    /// `movabs`: a full 64-bit immediate (addresses).
    pub fn mov_ri_q(&mut self, dst: Reg, imm: u64) { self.rex(true, 0, 0, dst, false); self.b(0xb8 + (dst & 7)); self.code.extend_from_slice(&imm.to_le_bytes()); }
    pub fn load(&mut self, dst: Reg, m: Mem) { self.op_rm(false, false, &[0x8b], dst, m); }
    pub fn load_q(&mut self, dst: Reg, m: Mem) { self.op_rm(true, false, &[0x8b], dst, m); }
    pub fn store(&mut self, m: Mem, src: Reg) { self.op_rm(false, false, &[0x89], src, m); }
    pub fn store_q(&mut self, m: Mem, src: Reg) { self.op_rm(true, false, &[0x89], src, m); }
    pub fn store16(&mut self, m: Mem, src: Reg) { self.b(0x66); self.op_rm(false, false, &[0x89], src, m); }
    pub fn store8(&mut self, m: Mem, src: Reg) { self.op_rm(false, true, &[0x88], src, m); }
    /// `mov dword [m], imm32`
    pub fn store_imm(&mut self, m: Mem, imm: u32) { self.op_rm(false, false, &[0xc7], 0, m); self.d32(imm); }
    pub fn load_u8(&mut self, dst: Reg, m: Mem) { self.op_rm(false, false, &[0x0f, 0xb6], dst, m); }
    pub fn load_u16(&mut self, dst: Reg, m: Mem) { self.op_rm(false, false, &[0x0f, 0xb7], dst, m); }
    pub fn load_s16(&mut self, dst: Reg, m: Mem) { self.op_rm(false, false, &[0x0f, 0xbf], dst, m); }
    pub fn movzx8(&mut self, dst: Reg, src: Reg) { self.op_rr(false, true, &[0x0f, 0xb6], dst, src); }
    pub fn movzx16(&mut self, dst: Reg, src: Reg) { self.op_rr(false, false, &[0x0f, 0xb7], dst, src); }
    pub fn movsx8(&mut self, dst: Reg, src: Reg) { self.op_rr(false, true, &[0x0f, 0xbe], dst, src); }
    pub fn movsx16(&mut self, dst: Reg, src: Reg) { self.op_rr(false, false, &[0x0f, 0xbf], dst, src); }
    /// `movsxd dst64, src32`
    pub fn movsxd(&mut self, dst: Reg, src: Reg) { self.op_rr(true, false, &[0x63], dst, src); }
    /// `lea dst32, [m]`: the low 32 bits of the address arithmetic.
    pub fn lea(&mut self, dst: Reg, m: Mem) { self.op_rm(false, false, &[0x8d], dst, m); }
    pub fn lea_q(&mut self, dst: Reg, m: Mem) { self.op_rm(true, false, &[0x8d], dst, m); }
    /// `lea dst64, [rip + label]`
    pub fn lea_rip(&mut self, dst: Reg, l: Label) { self.rex(true, dst, 0, 0, false); self.b(0x8d); self.modrm(0, dst, 5); self.rel32(l); }
    pub fn cmov(&mut self, c: Cond, dst: Reg, src: Reg) { self.op_rr(false, false, &[0x0f, 0x40 | c as u8], dst, src); }
    pub fn setcc(&mut self, c: Cond, dst: Reg) { self.op_rr(false, true, &[0x0f, 0x90 | c as u8], 0, dst); }

    // ---------------------------------------------------------------- arithmetic
    pub fn alu(&mut self, op: Alu, dst: Reg, src: Reg) { self.op_rr(false, false, &[(op as u8) << 3 | 1], src, dst); }
    pub fn alu_q(&mut self, op: Alu, dst: Reg, src: Reg) { self.op_rr(true, false, &[(op as u8) << 3 | 1], src, dst); }
    /// `op dst, imm`: the sign-extended imm8 form when it fits, the short eax form otherwise (as clang picks).
    pub fn alu_ri(&mut self, op: Alu, dst: Reg, imm: u32) {
        if i8::try_from(imm as i32).is_ok() { self.op_rr(false, false, &[0x83], op as u8, dst); self.b(imm as u8); }
        else if dst == RAX { self.b((op as u8) << 3 | 5); self.d32(imm); }
        else { self.op_rr(false, false, &[0x81], op as u8, dst); self.d32(imm); }
    }
    /// 64-bit `op dst, imm` (sign-extended imm8 or imm32).
    pub fn alu_ri_q(&mut self, op: Alu, dst: Reg, imm: i32) {
        if i8::try_from(imm).is_ok() { self.op_rr(true, false, &[0x83], op as u8, dst); self.b(imm as u8); }
        else { self.op_rr(true, false, &[0x81], op as u8, dst); self.d32(imm as u32); }
    }
    /// `op dword [m], imm`
    pub fn alu_mi(&mut self, op: Alu, m: Mem, imm: u32) {
        if i8::try_from(imm as i32).is_ok() { self.op_rm(false, false, &[0x83], op as u8, m); self.b(imm as u8); }
        else { self.op_rm(false, false, &[0x81], op as u8, m); self.d32(imm); }
    }
    /// `op qword [m], imm` (sign-extended imm8 or imm32)
    pub fn alu_mi_q(&mut self, op: Alu, m: Mem, imm: i32) {
        if i8::try_from(imm).is_ok() { self.op_rm(true, false, &[0x83], op as u8, m); self.b(imm as u8); }
        else { self.op_rm(true, false, &[0x81], op as u8, m); self.d32(imm as u32); }
    }
    /// `op dst, dword [m]`
    pub fn alu_rm(&mut self, op: Alu, dst: Reg, m: Mem) { self.op_rm(false, false, &[(op as u8) << 3 | 3], dst, m); }
    pub fn test(&mut self, a: Reg, b: Reg) { self.op_rr(false, false, &[0x85], b, a); }
    pub fn test_ri(&mut self, r: Reg, imm: u32) { if r == RAX { self.b(0xa9); } else { self.op_rr(false, false, &[0xf7], 0, r); } self.d32(imm); }
    pub fn add(&mut self, d: Reg, s: Reg) { self.alu(Alu::Add, d, s); }
    pub fn sub(&mut self, d: Reg, s: Reg) { self.alu(Alu::Sub, d, s); }
    pub fn cmp(&mut self, a: Reg, b: Reg) { self.alu(Alu::Cmp, a, b); }
    pub fn neg(&mut self, r: Reg) { self.op_rr(false, false, &[0xf7], 3, r); }
    pub fn not(&mut self, r: Reg) { self.op_rr(false, false, &[0xf7], 2, r); }
    pub fn imul(&mut self, dst: Reg, src: Reg) { self.op_rr(false, false, &[0x0f, 0xaf], dst, src); }
    pub fn imul_q(&mut self, dst: Reg, src: Reg) { self.op_rr(true, false, &[0x0f, 0xaf], dst, src); }
    /// edx:eax / r (unsigned): quotient in eax, remainder in edx
    pub fn div(&mut self, r: Reg) { self.op_rr(false, false, &[0xf7], 6, r); }
    pub fn idiv(&mut self, r: Reg) { self.op_rr(false, false, &[0xf7], 7, r); }
    /// sign-extend eax into edx
    pub fn cdq(&mut self) { self.b(0x99); }
    pub fn bsr(&mut self, dst: Reg, src: Reg) { self.op_rr(false, false, &[0x0f, 0xbd], dst, src); }
    /// ZF = `src` is 0 (then `dst` is undefined), else `dst` = its lowest set bit
    pub fn bsf(&mut self, dst: Reg, src: Reg) { self.op_rr(false, false, &[0x0f, 0xbc], dst, src); }
    pub fn bswap(&mut self, r: Reg) { self.rex(false, 0, 0, r, false); self.b(0x0f); self.b(0xc8 + (r & 7)); }
    /// CF = bit (`bit` mod 32) of `r`
    pub fn bt(&mut self, r: Reg, bit: Reg) { self.op_rr(false, false, &[0x0f, 0xa3], bit, r); }
    /// CF = that bit, then clear it
    pub fn btr(&mut self, r: Reg, bit: Reg) { self.op_rr(false, false, &[0x0f, 0xb3], bit, r); }
    /// CF = that bit, then set it
    pub fn bts(&mut self, r: Reg, bit: Reg) { self.op_rr(false, false, &[0x0f, 0xab], bit, r); }
    /// CF = that bit, then flip it
    pub fn btc(&mut self, r: Reg, bit: Reg) { self.op_rr(false, false, &[0x0f, 0xbb], bit, r); }
    /// `inc dword [m]`
    pub fn inc_m(&mut self, m: Mem) { self.op_rm(false, false, &[0xff], 0, m); }
    /// Shift by an immediate (the one-bit form for 1, as clang picks).
    pub fn shift(&mut self, k: Sh, r: Reg, n: u32) { if n == 1 { self.op_rr(false, false, &[0xd1], k as u8, r); } else { self.op_rr(false, false, &[0xc1], k as u8, r); self.b(n as u8); } }
    pub fn shift_q(&mut self, k: Sh, r: Reg, n: u32) { if n == 1 { self.op_rr(true, false, &[0xd1], k as u8, r); } else { self.op_rr(true, false, &[0xc1], k as u8, r); self.b(n as u8); } }
    /// Shift by cl (masked to 5 bits; 6 for `_q`).
    pub fn shift_cl(&mut self, k: Sh, r: Reg) { self.op_rr(false, false, &[0xd3], k as u8, r); }
    pub fn shift_cl_q(&mut self, k: Sh, r: Reg) { self.op_rr(true, false, &[0xd3], k as u8, r); }

    // ---------------------------------------------------------------- scalar single precision (xmm0-xmm7)
    pub fn movss_load(&mut self, x: Reg, m: Mem) { self.b(0xf3); self.op_rm(false, false, &[0x0f, 0x10], x, m); }
    pub fn movss_store(&mut self, m: Mem, x: Reg) { self.b(0xf3); self.op_rm(false, false, &[0x0f, 0x11], x, m); }
    /// `addss` / `mulss` / `subss` / `divss x, dword [m]`
    pub fn ss(&mut self, op: Ss, x: Reg, m: Mem) { self.b(0xf3); self.op_rm(false, false, &[0x0f, op as u8], x, m); }
    pub fn mulss(&mut self, d: Reg, s: Reg) { self.b(0xf3); self.op_rr(false, false, &[0x0f, 0x59], d, s); }
    pub fn ucomiss(&mut self, a: Reg, b: Reg) { self.op_rr(false, false, &[0x0f, 0x2e], a, b); }
    pub fn ucomiss_m(&mut self, a: Reg, m: Mem) { self.op_rm(false, false, &[0x0f, 0x2e], a, m); }
    pub fn xorps(&mut self, d: Reg, s: Reg) { self.op_rr(false, false, &[0x0f, 0x57], d, s); }
    /// `cvtsi2ss x, r32`
    pub fn cvtsi2ss(&mut self, x: Reg, r: Reg) { self.b(0xf3); self.op_rr(false, false, &[0x0f, 0x2a], x, r); }
    /// `movd x, r32`
    pub fn movd(&mut self, x: Reg, r: Reg) { self.b(0x66); self.op_rr(false, false, &[0x0f, 0x6e], x, r); }
    /// `vfmadd231ss d, a, [m]` (d = a*m + d) or, negated, `vfnmadd231ss` (d = -a*m + d). Needs FMA3.
    pub fn vfma231ss(&mut self, negated: bool, d: Reg, a: Reg, m: Mem) {
        debug_assert!(d < 8 && m.base < 8 && m.index.is_none());
        self.code.extend_from_slice(&[0xc4, 0xe2, (!a & 15) << 3 | 1, if negated { 0xbd } else { 0xb9 }]);
        self.mem_operand(d, m);
    }
    // ---------------------------------------------------------------- packed integers (SSE2, xmm0-xmm7)
    pub fn movdqu_load(&mut self, x: Reg, m: Mem) { self.b(0xf3); self.op_rm(false, false, &[0x0f, 0x6f], x, m); }
    pub fn movdqu_store(&mut self, m: Mem, x: Reg) { self.b(0xf3); self.op_rm(false, false, &[0x0f, 0x7f], x, m); }
    pub fn movdqa(&mut self, d: Reg, s: Reg) { self.px(Px::Movdqa, d, s); }
    pub fn px(&mut self, op: Px, d: Reg, s: Reg) { self.b(0x66); self.op_rr(false, false, &[0x0f, op as u8], d, s); }
    /// Shift each lane by an immediate; `Px::Sll16` and the other shifts of `px` take the count from a register.
    pub fn px_shift(&mut self, op: PxShift, x: Reg, n: u8) { let (o, d) = op.code(); self.b(0x66); self.op_rr(false, false, &[0x0f, o], d, x); self.b(n); }
    pub fn pshufd(&mut self, d: Reg, s: Reg, sel: u8) { self.b(0x66); self.op_rr(false, false, &[0x0f, 0x70], d, s); self.b(sel); }
    pub fn pshuflw(&mut self, d: Reg, s: Reg, sel: u8) { self.b(0xf2); self.op_rr(false, false, &[0x0f, 0x70], d, s); self.b(sel); }
    /// `test byte [m], imm8`
    pub fn test_mi8(&mut self, m: Mem, imm: u8) { self.op_rm(false, false, &[0xf6], 0, m); self.b(imm); }

    // ---------------------------------------------------------------- stack and control
    pub fn push(&mut self, r: Reg) { self.rex(false, 0, 0, r, false); self.b(0x50 + (r & 7)); }
    pub fn pop(&mut self, r: Reg) { self.rex(false, 0, 0, r, false); self.b(0x58 + (r & 7)); }
    pub fn jmp(&mut self, l: Label) { self.b(0xe9); self.rel32(l); }
    pub fn jcc(&mut self, c: Cond, l: Label) { self.b(0x0f); self.b(0x80 | c as u8); self.rel32(l); }
    pub fn jmp_r(&mut self, r: Reg) { self.op_rr(false, false, &[0xff], 4, r); }
    /// `call qword [m]`
    pub fn call_m(&mut self, m: Mem) { self.op_rm(false, false, &[0xff], 2, m); }
    pub fn ret(&mut self) { self.b(0xc3); }
    pub fn nop(&mut self) { self.b(0x90); }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reference program: assembler text (Intel syntax) and our encoding of it, with each
    /// instruction's byte range.
    fn program() -> (Vec<String>, Vec<u8>, Vec<std::ops::Range<usize>>) {
        let mut a = Asm::new();
        let l_end = a.label();
        let (mut text, mut ranges) = (Vec::new(), Vec::new());
        macro_rules! t { ($txt:expr, $e:expr) => { let at = a.here(); $e; text.push($txt.to_string()); ranges.push(at..a.here()); } }
        t!("mov ecx, eax", a.mov(RCX, RAX));
        t!("mov r11d, r12d", a.mov(R11, R12));
        t!("mov rbx, rdi", a.mov_q(RBX, RDI));
        t!("mov r14, rsi", a.mov_q(R14, RSI));
        t!("mov eax, 0x12345678", a.mov_ri(RAX, 0x1234_5678));
        t!("mov r9d, 0xffffffff", a.mov_ri(R9, 0xffff_ffff));
        t!("movabs rdx, 0x123456789abcdef0", a.mov_ri_q(RDX, 0x1234_5678_9abc_def0));
        t!("movabs r10, 0x10", a.mov_ri_q(R10, 0x10));
        t!("mov eax, dword ptr [rbx + 8]", a.load(RAX, mem(RBX, 8)));
        t!("mov eax, dword ptr [rbx]", a.load(RAX, mem(RBX, 0)));
        t!("mov r12d, dword ptr [rbx + 0x400]", a.load(R12, mem(RBX, 0x400)));
        t!("mov ecx, dword ptr [rsp + 96]", a.load(RCX, mem(RSP, 96)));
        t!("mov ecx, dword ptr [r12]", a.load(RCX, mem(R12, 0)));
        t!("mov ecx, dword ptr [r13]", a.load(RCX, mem(R13, 0)));
        t!("mov ecx, dword ptr [rbp]", a.load(RCX, mem(RBP, 0)));
        t!("mov eax, dword ptr [rbx + 4*r11 + 0x80]", a.load(RAX, mem_idx(RBX, R11, 2, 0x80)));
        t!("mov eax, dword ptr [r8 + r9]", a.load(RAX, mem_idx(R8, R9, 0, 0)));
        t!("mov edx, dword ptr [r13 + r9]", a.load(RDX, mem_idx(R13, R9, 0, 0)));
        t!("mov rax, qword ptr [rsp + 96]", a.load_q(RAX, mem(RSP, 96)));
        t!("mov r8, qword ptr [rax + 8]", a.load_q(R8, mem(RAX, 8)));
        t!("mov dword ptr [rbx + 4*r11 + 0x80], ecx", a.store(mem_idx(RBX, R11, 2, 0x80), RCX));
        t!("mov dword ptr [rsp], ecx", a.store(mem(RSP, 0), RCX));
        t!("mov qword ptr [rsp + 8], rax", a.store_q(mem(RSP, 8), RAX));
        t!("mov word ptr [r8 + r9], dx", a.store16(mem_idx(R8, R9, 0, 0), RDX));
        t!("mov byte ptr [r8 + r9], dl", a.store8(mem_idx(R8, R9, 0, 0), RDX));
        t!("mov byte ptr [rax], sil", a.store8(mem(RAX, 0), RSI));
        t!("mov dword ptr [rbx + 4], 0x40370000", a.store_imm(mem(RBX, 4), 0x4037_0000));
        t!("mov dword ptr [rbx + 4*r11 + 0x80], 7", a.store_imm(mem_idx(RBX, R11, 2, 0x80), 7));
        t!("movzx eax, byte ptr [r8 + r9]", a.load_u8(RAX, mem_idx(R8, R9, 0, 0)));
        t!("movzx ecx, word ptr [rax + 20]", a.load_u16(RCX, mem(RAX, 20)));
        t!("movzx eax, word ptr [r8 + r9]", a.load_u16(RAX, mem_idx(R8, R9, 0, 0)));
        t!("movsx eax, word ptr [r8 + r9]", a.load_s16(RAX, mem_idx(R8, R9, 0, 0)));
        t!("movzx eax, al", a.movzx8(RAX, RAX));
        t!("movzx ecx, cx", a.movzx16(RCX, RCX));
        t!("movsx eax, ax", a.movsx16(RAX, RAX));
        t!("movsxd rax, eax", a.movsxd(RAX, RAX));
        t!("movsxd rcx, r9d", a.movsxd(RCX, R9));
        t!("lea r11d, [r12 + 5]", a.lea(R11, mem(R12, 5)));
        t!("lea ecx, [r12 + 4]", a.lea(RCX, mem(R12, 4)));
        t!("lea rax, [rbx + 0x100]", a.lea_q(RAX, mem(RBX, 0x100)));
        t!("lea rax, [rip + 1f]", a.lea_rip(RAX, l_end));
        t!("cmovl eax, ecx", a.cmov(Cond::L, RAX, RCX));
        t!("cmovae eax, edx", a.cmov(Cond::Ae, RAX, RDX));
        t!("cmove r9d, r10d", a.cmov(Cond::E, R9, R10));
        t!("setl al", a.setcc(Cond::L, RAX));
        t!("setb al", a.setcc(Cond::B, RAX));
        t!("add eax, ecx", a.alu(Alu::Add, RAX, RCX));
        t!("sub eax, ecx", a.alu(Alu::Sub, RAX, RCX));
        t!("and eax, ecx", a.alu(Alu::And, RAX, RCX));
        t!("or eax, r9d", a.alu(Alu::Or, RAX, R9));
        t!("xor r10d, r10d", a.alu(Alu::Xor, R10, R10));
        t!("cmp esi, r8d", a.alu(Alu::Cmp, RSI, R8));
        t!("add rax, r8", a.alu_q(Alu::Add, RAX, R8));
        t!("add rax, r13", a.alu_q(Alu::Add, RAX, R13));
        t!("or rax, rdx", a.alu_q(Alu::Or, RAX, RDX));
        t!("add eax, 100", a.alu_ri(Alu::Add, RAX, 100));
        t!("add eax, -4", a.alu_ri(Alu::Add, RAX, (-4i32) as u32));
        t!("add eax, 0x12345", a.alu_ri(Alu::Add, RAX, 0x12345));
        t!("add esi, 0x12345", a.alu_ri(Alu::Add, RSI, 0x12345));
        t!("and eax, 63", a.alu_ri(Alu::And, RAX, 63));
        t!("and r11d, 63", a.alu_ri(Alu::And, R11, 63));
        t!("and eax, 0x1ff", a.alu_ri(Alu::And, RAX, 0x1ff));
        t!("and ecx, 0xffff3fff", a.alu_ri(Alu::And, RCX, 0xffff_3fff));
        t!("or ecx, 0x40000000", a.alu_ri(Alu::Or, RCX, 0x4000_0000));
        t!("sub ebp, 1", a.alu_ri(Alu::Sub, RBP, 1));
        t!("cmp eax, 0x40370010", a.alu_ri(Alu::Cmp, RAX, 0x4037_0010));
        t!("cmp r9d, 4", a.alu_ri(Alu::Cmp, R9, 4));
        t!("cmp ecx, -1", a.alu_ri(Alu::Cmp, RCX, u32::MAX));
        t!("sub rsp, 40", a.alu_ri_q(Alu::Sub, RSP, 40));
        t!("add rsp, 40", a.alu_ri_q(Alu::Add, RSP, 40));
        t!("sub rsp, 0x1000", a.alu_ri_q(Alu::Sub, RSP, 0x1000));
        t!("cmp dword ptr [rbx + 0x120], 0x40370010", a.alu_mi(Alu::Cmp, mem(RBX, 0x120), 0x4037_0010));
        t!("cmp dword ptr [rbx + 0x124], 0", a.alu_mi(Alu::Cmp, mem(RBX, 0x124), 0));
        t!("sub dword ptr [rbx + 0x124], 1", a.alu_mi(Alu::Sub, mem(RBX, 0x124), 1));
        t!("test eax, ecx", a.test(RAX, RCX));
        t!("test r10d, r10d", a.test(R10, R10));
        t!("test eax, 0x40000", a.test_ri(RAX, 0x40000));
        t!("test ecx, 0x7", a.test_ri(RCX, 7));
        t!("neg eax", a.neg(RAX));
        t!("neg ecx", a.neg(RCX));
        t!("not eax", a.not(RAX));
        t!("imul eax, ecx", a.imul(RAX, RCX));
        t!("imul rax, rcx", a.imul_q(RAX, RCX));
        t!("div ecx", a.div(RCX));
        t!("idiv ecx", a.idiv(RCX));
        t!("cdq", a.cdq());
        t!("bsr eax, eax", a.bsr(RAX, RAX));
        t!("bt eax, ecx", a.bt(RAX, RCX));
        t!("bt r8d, edi", a.bt(R8, RDI));
        t!("btr r8d, esi", a.btr(R8, RSI));
        t!("inc dword ptr [rcx + 4*r11]", a.inc_m(mem_idx(RCX, R11, 2, 0)));
        t!("shl eax, 5", a.shift(Sh::Shl, RAX, 5));
        t!("shl eax, 1", a.shift(Sh::Shl, RAX, 1));
        t!("shr r9d, 0", a.shift(Sh::Shr, R9, 0));
        t!("sar eax, 31", a.shift(Sh::Sar, RAX, 31));
        t!("shl r12d, 2", a.shift(Sh::Shl, R12, 2));
        t!("shl rax, 32", a.shift_q(Sh::Shl, RAX, 32));
        t!("shr rax, 33", a.shift_q(Sh::Shr, RAX, 33));
        t!("sar rax, 32", a.shift_q(Sh::Sar, RAX, 32));
        t!("shl rax, 5", a.shift_q(Sh::Shl, RAX, 5));
        t!("shl eax, cl", a.shift_cl(Sh::Shl, RAX));
        t!("shr eax, cl", a.shift_cl(Sh::Shr, RAX));
        t!("sar eax, cl", a.shift_cl(Sh::Sar, RAX));
        t!("shr rax, cl", a.shift_cl_q(Sh::Shr, RAX));
        t!("rol eax, cl", a.shift_cl(Sh::Rol, RAX));
        t!("ror r9d, cl", a.shift_cl(Sh::Ror, R9));
        t!("ror eax, 7", a.shift(Sh::Ror, RAX, 7));
        t!("ror eax, 1", a.shift(Sh::Ror, RAX, 1));
        t!("movsx eax, al", a.movsx8(RAX, RAX));
        t!("movsx ecx, sil", a.movsx8(RCX, RSI));
        t!("add qword ptr [rbx + 0x210], 7", a.alu_mi_q(Alu::Add, mem(RBX, 0x210), 7));
        t!("add qword ptr [r12 + 8], 0x1234", a.alu_mi_q(Alu::Add, mem(R12, 8), 0x1234));
        t!("cmp dword ptr [r13 + 0x1230], 5", a.alu_mi(Alu::Cmp, mem(R13, 0x1230), 5));
        t!("add eax, dword ptr [rbx + 0x44]", a.alu_rm(Alu::Add, RAX, mem(RBX, 0x44)));
        t!("cmp r9d, dword ptr [r13 + 0x1230]", a.alu_rm(Alu::Cmp, R9, mem(R13, 0x1230)));
        t!("sub eax, dword ptr [rsp + 8]", a.alu_rm(Alu::Sub, RAX, mem(RSP, 8)));
        t!("bsf eax, eax", a.bsf(RAX, RAX));
        t!("bsf ecx, r10d", a.bsf(RCX, R10));
        t!("bswap eax", a.bswap(RAX));
        t!("bswap r9d", a.bswap(R9));
        t!("bts eax, ecx", a.bts(RAX, RCX));
        t!("btc eax, ecx", a.btc(RAX, RCX));
        t!("btc r8d, r9d", a.btc(R8, R9));
        t!("movss xmm0, dword ptr [rbx + 0x180]", a.movss_load(0, mem(RBX, 0x180)));
        t!("movss xmm1, dword ptr [r8 + r9]", a.movss_load(1, mem_idx(R8, R9, 0, 0)));
        t!("movss dword ptr [rbx + 0x184], xmm0", a.movss_store(mem(RBX, 0x184), 0));
        t!("addss xmm0, dword ptr [rbx + 0x180]", a.ss(Ss::Add, 0, mem(RBX, 0x180)));
        t!("mulss xmm0, dword ptr [rbx + 0x180]", a.ss(Ss::Mul, 0, mem(RBX, 0x180)));
        t!("subss xmm1, dword ptr [rbx + 0x180]", a.ss(Ss::Sub, 1, mem(RBX, 0x180)));
        t!("divss xmm0, dword ptr [rbx + 0x10]", a.ss(Ss::Div, 0, mem(RBX, 0x10)));
        t!("mulss xmm0, xmm1", a.mulss(0, 1));
        t!("ucomiss xmm0, xmm0", a.ucomiss(0, 0));
        t!("ucomiss xmm0, dword ptr [rbx + 0x180]", a.ucomiss_m(0, mem(RBX, 0x180)));
        t!("xorps xmm0, xmm0", a.xorps(0, 0));
        t!("cvtsi2ss xmm0, eax", a.cvtsi2ss(0, RAX));
        t!("movd xmm1, ecx", a.movd(1, RCX));
        t!("vfmadd231ss xmm0, xmm1, dword ptr [rbx + 0x180]", a.vfma231ss(false, 0, 1, mem(RBX, 0x180)));
        t!("vfnmadd231ss xmm0, xmm1, dword ptr [rbx + 0x10]", a.vfma231ss(true, 0, 1, mem(RBX, 0x10)));
        t!("test byte ptr [rbx + 0x190], 1", a.test_mi8(mem(RBX, 0x190), 1));
        t!("movdqu xmm0, xmmword ptr [rbx + 0x200]", a.movdqu_load(0, mem(RBX, 0x200)));
        t!("movdqu xmmword ptr [r8 + r9], xmm2", a.movdqu_store(mem_idx(R8, R9, 0, 0), 2));
        t!("movdqa xmm1, xmm2", a.px(Px::Movdqa, 1, 2));
        t!("punpcklbw xmm1, xmm2", a.px(Px::Unpcklbw, 1, 2));
        t!("punpcklwd xmm1, xmm2", a.px(Px::Unpcklwd, 1, 2));
        t!("punpckldq xmm1, xmm2", a.px(Px::Unpckldq, 1, 2));
        t!("packsswb xmm1, xmm2", a.px(Px::Packsswb, 1, 2));
        t!("punpckhbw xmm1, xmm2", a.px(Px::Unpckhbw, 1, 2));
        t!("punpckhwd xmm1, xmm2", a.px(Px::Unpckhwd, 1, 2));
        t!("punpckhdq xmm1, xmm2", a.px(Px::Unpckhdq, 1, 2));
        t!("packssdw xmm1, xmm2", a.px(Px::Packssdw, 1, 2));
        t!("pcmpgtb xmm1, xmm2", a.px(Px::Cmpgtb, 1, 2));
        t!("pcmpgtw xmm1, xmm2", a.px(Px::Cmpgtw, 1, 2));
        t!("pcmpgtd xmm1, xmm2", a.px(Px::Cmpgtd, 1, 2));
        t!("pcmpeqb xmm1, xmm2", a.px(Px::Cmpeqb, 1, 2));
        t!("pcmpeqw xmm1, xmm2", a.px(Px::Cmpeqw, 1, 2));
        t!("pcmpeqd xmm1, xmm2", a.px(Px::Cmpeqd, 1, 2));
        t!("psrld xmm1, xmm2", a.px(Px::Srld, 1, 2));
        t!("psrad xmm1, xmm2", a.px(Px::Srad, 1, 2));
        t!("pmullw xmm1, xmm2", a.px(Px::Mullw, 1, 2));
        t!("pmulhuw xmm1, xmm2", a.px(Px::Mulhuw, 1, 2));
        t!("pmulhw xmm1, xmm2", a.px(Px::Mulhw, 1, 2));
        t!("psubsb xmm1, xmm2", a.px(Px::Subsb, 1, 2));
        t!("psubsw xmm1, xmm2", a.px(Px::Subsw, 1, 2));
        t!("pminsw xmm1, xmm2", a.px(Px::Minsw, 1, 2));
        t!("paddsb xmm1, xmm2", a.px(Px::Addsb, 1, 2));
        t!("paddsw xmm1, xmm2", a.px(Px::Addsw, 1, 2));
        t!("pmaxsw xmm1, xmm2", a.px(Px::Maxsw, 1, 2));
        t!("pand xmm1, xmm2", a.px(Px::And, 1, 2));
        t!("por xmm1, xmm2", a.px(Px::Or, 1, 2));
        t!("pxor xmm1, xmm2", a.px(Px::Xor, 1, 2));
        t!("psraw xmm3, 8", a.px_shift(PxShift::Sraw, 3, 8));
        t!("psllw xmm3, 8", a.px_shift(PxShift::Sllw, 3, 8));
        t!("psrad xmm3, 16", a.px_shift(PxShift::Srad, 3, 16));
        t!("pslld xmm3, 16", a.px_shift(PxShift::Slld, 3, 16));
        t!("pshufd xmm0, xmm1, 0", a.pshufd(0, 1, 0));
        t!("pshuflw xmm0, xmm1, 0", a.pshuflw(0, 1, 0));
        t!("push rbx", a.push(RBX));
        t!("push r15", a.push(R15));
        t!("pop rbp", a.pop(RBP));
        t!("pop r12", a.pop(R12));
        t!("jmp rax", a.jmp_r(RAX));
        t!("call qword ptr [r15 + 48]", a.call_m(mem(R15, 48)));
        t!("call qword ptr [r15]", a.call_m(mem(R15, 0)));
        t!("ret", a.ret());
        t!("jmp 1f", a.jmp(l_end));
        t!("jne 1f", a.jcc(Cond::Ne, l_end));
        t!("jb 1f", a.jcc(Cond::B, l_end));
        t!("jg 1f", a.jcc(Cond::G, l_end));
        // pad past rel8 range, so clang also keeps every branch above in its rel32 form
        for _ in 0..128 { t!("nop", a.nop()); }
        text.push("1:".to_string());
        a.bind(l_end);
        (text, a.finish(), ranges)
    }

    fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{:02x}", x)).collect() }

    /// Hermetic: every instruction must match `tests/fixtures/x64_expected.hex`, which
    /// `external_encodings_match_clang` produced from clang's assembler (run it with
    /// `UPDATE_FIXTURE=1` after adding an instruction).
    #[test]
    fn encodings_match_fixture() {
        let (text, ours, ranges) = program();
        let want: Vec<&str> = include_str!("../tests/fixtures/x64_expected.hex").lines().filter(|l| !l.starts_with('#') && !l.is_empty()).map(|l| l.trim()).collect();
        assert_eq!(want.len(), ranges.len(), "instruction count differs from the fixture; regenerate it with clang");
        for (i, ((w, r), line)) in want.iter().zip(ranges.iter()).zip(text.iter()).enumerate() { assert_eq!(*w, hex(&ours[r.clone()]), "#{} (fixture) != (ours): {}", i, line); }
    }

    /// Assemble the reference text with clang and compare instruction by instruction with our encoder.
    #[test]
    #[ignore = "needs clang and llvm-objdump (Apple's Command Line Tools, or set CLANG and LLVM_OBJDUMP); regenerates the fixture with UPDATE_FIXTURE=1"]
    fn external_encodings_match_clang() {
        // Apple's Command Line Tools when present, else whatever CLANG / LLVM_OBJDUMP or PATH name
        let tool = |var: &str, name: &str| std::env::var(var).unwrap_or_else(|_| {
            let clt = format!("/Library/Developer/CommandLineTools/usr/bin/{name}");
            if std::path::Path::new(&clt).exists() { clt } else { name.to_string() }
        });
        let (clang, objdump) = (tool("CLANG", "clang"), tool("LLVM_OBJDUMP", "llvm-objdump"));
        let (text, ours, ranges) = program();
        let dir = std::env::temp_dir().join(format!("x64enc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("t.s"), format!(".intel_syntax noprefix\n{}\n", text.join("\n"))).unwrap();
        let st = std::process::Command::new(&clang).args(["-c", "--target=x86_64-unknown-linux-gnu", "-x", "assembler", "-o"]).arg(dir.join("t.o")).arg(dir.join("t.s")).status()
            .unwrap_or_else(|e| panic!("{clang} not runnable ({e}); set CLANG"));
        assert!(st.success(), "clang failed");
        let out = std::process::Command::new(&objdump).arg("-d").arg(dir.join("t.o")).output().unwrap_or_else(|e| panic!("{objdump} not runnable ({e}); set LLVM_OBJDUMP"));
        let _ = std::fs::remove_dir_all(&dir);
        // "       a: 42 c7 84 9b 80 00 00 00 07 00 00 00  \tmovl\t..." -> the bytes before the tab
        let mut theirs = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let Some((addr, rest)) = line.trim_start().split_once(": ") else { continue };
            if addr.is_empty() || !addr.chars().all(|c| c.is_ascii_hexdigit()) { continue; }
            let bytes = rest.split('\t').next().unwrap_or("");
            theirs.extend(bytes.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()));
        }
        for (r, line) in ranges.iter().zip(text.iter()) {
            assert_eq!(hex(theirs.get(r.clone()).unwrap_or(&[])), hex(&ours[r.clone()]), "(clang) != (ours): {}", line);
        }
        assert_eq!(theirs.len(), ours.len(), "code length differs");
        if std::env::var("UPDATE_FIXTURE").is_ok() {
            let mut f = String::from("# x86-64 encodings of the reference program in jit_x64.rs tests, one instruction per line, as clang assembled them.\n");
            for r in &ranges { f += &hex(&ours[r.clone()]); f.push('\n'); }
            std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/x64_expected.hex"), f).unwrap();
        }
    }
}
