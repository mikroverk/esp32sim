import fs from 'node:fs';
import { pathToFileURL } from 'node:url';

// Check the linked artifact, including debug sections inherited from prebuilt std.
export function checkProductionSections(bytes) {
  new WebAssembly.Module(bytes); // Reject invalid/truncated modules before parsing sections.
  let pos = 8;
  const uleb = () => {
    let n = 0, shift = 0, b;
    do { b = bytes[pos++]; n += (b & 127) * 2 ** shift; shift += 7; } while (b & 128);
    return n;
  };
  const names = [];
  while (pos < bytes.length) {
    const id = bytes[pos++], length = uleb(), end = pos + length;
    if (id === 0) {
      const size = uleb();
      names.push(Buffer.from(bytes.subarray(pos, pos + size)).toString('utf8'));
    }
    pos = end;
  }
  const dwarf = names.filter(name => /^(?:\.debug_|\.zdebug_)/.test(name));
  if (dwarf.length) throw new Error(`Production WASM contains DWARF: ${dwarf.join(', ')}`);
  if (!names.includes('name')) throw new Error('Production WASM has no name section for profiles');
  return { dwarfAbsent: true, nameRetained: true, bytes: bytes.length };
}

// Exports only diagnostic builds carry (jit-profile's report, cpu-profile's kernel census, the
// jit-tests and psram-tests entry points); the same pattern as the browser battery's.
export const DIAGNOSTIC_EXPORT = /^esp32sim_(?:profile_report|kernel_census|test_)/;

export function diagnosticExports(bytes) {
  return WebAssembly.Module.exports(new WebAssembly.Module(bytes)).map(e => e.name).filter(name => DIAGNOSTIC_EXPORT.test(name)).sort();
}

// A timing artifact: production sections and no diagnostic export.
export function checkTimingArtifact(bytes) {
  const sections = checkProductionSections(bytes);
  const diagnostic = diagnosticExports(bytes);
  if (diagnostic.length) throw new Error(`Timing WASM carries diagnostic exports: ${diagnostic.join(', ')}`);
  return { ...sections, diagnosticExports: diagnostic };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const timing = process.argv[2] === '--timing';
  const file = process.argv[timing ? 3 : 2];
  if (!file) throw new Error('Usage: node tools/check-wasm-sections.mjs [--timing] <module.wasm>');
  const bytes = fs.readFileSync(file);
  console.log(JSON.stringify(timing ? checkTimingArtifact(bytes) : checkProductionSections(bytes)));
}
