//! Host cost of a compiled load by region: `mem_cost REGION MILLIONS` runs eight `l32i` and a jump for that many million
//! instructions and prints ns per instruction. Copy to esp32/examples/ to build; it uses only the bus's public API.
use esp32::bus::SocBus;
use esp_soc::SocBus as _;
use xtensa_lx7::{block::run_block, bus::Bus, Cpu};
const CODE: u32 = 0x4008_4000;
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (region, millions) = (args[1].as_str(), args[2].parse::<u64>().unwrap());
    let mut b = SocBus::new(4 << 20, [0; 6]);
    b.set_psram_size(4 << 20).unwrap();
    // the PSRAM bring-up of wasm/src/psram_tests.rs `enable`, then window slot 0 on page 0 for both cores
    for (a, v) in [(0x3ff4_2034, 5), (0x3ff4_201c, 1 << 31), (0x3ff4_2024, 0x7000_0035), (0x3ff4_2000, 1 << 18), (0x3ff4_3034, 0), (0x3ff4_3054, (23 << 22) | (1 << 28) | 0x34),
        (0x3ff4_305c, 0x7000_00eb), (0x3ff4_3060, 0x7000_0038), (0x3ff0_0040, 8), (0x3ff0_0044, 0), (0x3ff0_0058, 8), (0x3ff0_005c, 0), (0x3ff1_1200, 0), (0x3ff1_3200, 0)] { b.write32(a, v).unwrap(); }
    let at = match region { "dram" => 0x3ffb_0000, "psram" => 0x3f80_0000, "gpio" => 0x3ff4_403c, "rtc-slow" => 0x5000_0000, r => panic!("unknown region {r}") };
    let mut code: Vec<u8> = (0..8).flat_map(|i| [0x32, 0x24, if region == "gpio" { 0 } else { i }]).collect();    // l32i a3, a4, 4 * i
    code.extend(&((((-28i32) as u32) << 6 | 0x06).to_le_bytes()[..3]));    // j CODE
    b.load_bytes(CODE, &code).unwrap();
    b.irq_dirty = false;
    let mut c = Cpu::new(0xcdcd);
    c.ps = 0; c.blocks.jit_enabled = true; c.blocks.set_jit_hot(0);
    c.pc = CODE; c.set_ar(4, at);
    let (mut n, t) = (0u64, std::time::Instant::now());
    while n < millions * 1_000_000 { b.irq_dirty = false; let (done, trap) = run_block(&mut c, &mut b, 64); assert!(trap.is_none(), "{region} trapped"); n += u64::from(done); }
    println!("{region} {:.3} ns/insn, compiled {}", t.elapsed().as_nanos() as f64 / n as f64, c.blocks.jit_instructions == n);
}
