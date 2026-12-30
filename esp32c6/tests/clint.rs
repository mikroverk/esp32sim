//! The CLINT's machine software interrupt (MSIP), as firmware raises, masks and clears it.
use emu_core::{Bus, Core};
use esp32c6::{bus::SRAM_LOW, periph::src, Machine};
use riscv_rv32::state::mstatus;

// IDF v5.5.4 components/soc/esp32c6/register/soc/clint_reg.h, CLINT_MINT_SIP_REG.
const MSIP: u32 = 0x2000_1800;
const MSIE: u32 = 1 << 3;
const VECTORS: u32 = SRAM_LOW + 0x100;
const SOFTWARE_INTERRUPT: u32 = 0x8000_0003;

/// `program` at the start of SRAM with a0 = MSIP, and a handler on vector 3 that clears MSIP and
/// counts in s0. The PLIC threshold is above every priority: it must not hold MSIP back.
fn machine(program: &[u32], mie: u32) -> Machine {
    let mut m = esp32c6::machine([0; 6], 1024);
    let bytes = |words: &[u32]| words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    m.bus.load_bytes(SRAM_LOW, &bytes(program)).unwrap();
    // sw zero,0(a0); addi s0,s0,1; mret
    m.bus.load_bytes(VECTORS + 4 * 3, &bytes(&[0x0005_2023, 0x0014_0413, 0x3020_0073])).unwrap();
    m.bus.periph.intc.lines.thresh = 16;
    let cpu = &mut m.cores[0];
    cpu.pc = SRAM_LOW;
    cpu.x[10] = MSIP;
    cpu.mtvec = VECTORS | 1;
    cpu.mie = mie;
    cpu.mstatus |= mstatus::MIE;
    m.max_cycles = 256;
    m
}

#[test]
fn guest_msip_interrupts_once_whatever_the_plic_threshold() {
    for jit in [true, false] {
        // li t0,1; sw t0,0(a0); addi s1,s1,1; j .-4
        let mut m = machine(&[0x0010_0293, 0x0055_2023, 0x0014_8493, 0xffdf_f06f], MSIE);
        m.cores[0].set_jit(jit);
        m.run(256);
        let cpu = &m.cores[0];
        assert_eq!((cpu.mcause, cpu.x[8]), (SOFTWARE_INTERRUPT, 1), "jit={jit}");
        assert!(cpu.x[9] > 0, "the interrupted loop resumes, jit={jit}");
    }
}

#[test]
fn mie_holds_msip_back_until_the_guest_sets_msie() {
    for jit in [true, false] {
        // li t0,1; sw t0,0(a0); nop; nop; csrsi mie,8; addi s1,s1,1; j .-4
        let mut m = machine(&[0x0010_0293, 0x0055_2023, 0x0000_0013, 0x0000_0013, 0x3044_6073, 0x0014_8493, 0xffdf_f06f], 0);
        m.cores[0].set_jit(jit);
        m.run(256);
        let cpu = &m.cores[0];
        assert_eq!((cpu.mcause, cpu.x[8]), (SOFTWARE_INTERRUPT, 1), "jit={jit}");
        assert_eq!(cpu.mepc, SRAM_LOW + 5 * 4, "taken right after csrsi, jit={jit}");
    }
}

#[test]
fn msip_ends_a_wfi_only_when_mie_enables_it() {
    for (mie, x9) in [(0, 0), (MSIE, 1)] {
        // wfi; addi s1,s1,1; wfi
        let mut m = machine(&[0x1050_0073, 0x0014_8493, 0x1050_0073], mie);
        m.cores[0].mstatus &= !mstatus::MIE;   // a WFI ends without a trap
        m.bus.write32(MSIP, 1).unwrap();
        m.run(256);
        assert_eq!((m.cores[0].x[9], m.cores[0].x[8]), (x9, 0), "mie={mie}");
    }
}

#[test]
fn a_plic_line_goes_before_msip() {
    let mut m = machine(&[], MSIE);
    let p = &mut m.bus.periph;
    p.intmtx.map[src::FROM_CPU0] = 5;
    p.intc.lines.enable = 1 << 5;
    p.intc.lines.pri[5] = 1;
    p.intc.lines.thresh = 0;
    // INTPRI_CPU_INTR_FROM_CPU_0_REG (IDF v5.5.4 components/soc/esp32c6/register/soc/intpri_reg.h)
    let from_cpu0 = 0x600c_5090;
    m.bus.write32(MSIP, 1).unwrap();
    m.bus.write32(from_cpu0, 1).unwrap();
    m.sync_irq();
    assert_eq!(m.cores[0].irq, Some(5));
    m.bus.write32(from_cpu0, 0).unwrap();
    m.sync_irq();
    assert_eq!(<riscv_rv32::Cpu as Core>::irq_bits(&m.cores[0].irq), 0, "MSIP is no PLIC line");
    assert!(m.cores[0].irq_pending());
}
