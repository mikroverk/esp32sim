import {validateVerdict, completedVerdict, optionalCounter} from './verdict.mjs';
import {createJitHost} from '/web/wasm/jit.mjs';
import {applyExperiments} from '/web/wasm/experiments.mjs';
// Exports only diagnostic builds carry: jit-profile's report, cpu-profile's kernel census, and the
// jit-tests and psram-tests qualification entry points. A timing capture must have none of them.
export const DIAGNOSTIC_EXPORT = /^esp32sim_(?:profile_report|kernel_census|test_)/;

// One console check: `min` (and optionally `max`) matches of `pattern`. With `sequence`, the first
// capture group must count `first`, `first + step`, ... and, with `timeStepMs: [low, high]`, the
// second (a millisecond clock) must advance by low..high from one match to the next.
export function evaluateCheck(check, serial) {
  const matches = [...serial.matchAll(new RegExp(check.pattern, 'g'))];
  const problems = [];
  if (matches.length < check.min) problems.push(`${matches.length} matches, fewer than ${check.min}`);
  if (check.max !== undefined && matches.length > check.max) problems.push(`${matches.length} matches, more than ${check.max}`);
  const sequence = check.sequence;
  if (sequence) matches.forEach((match, i) => {
    const value = Number(match[1]), want = sequence.first + i * sequence.step;
    if (value !== want) problems.push(`match ${i + 1} counts ${match[1]}, expected ${want}`);
    if (sequence.timeStepMs && i > 0) {
      const step = Number(match[2]) - Number(matches[i - 1][2]), [low, high] = sequence.timeStepMs;
      if (!(step >= low && step <= high)) problems.push(`match ${i + 1} is ${step} ms after the previous, outside ${low}..${high}`);
    }
  });
  return {name: check.name, min: check.min, ...(check.max === undefined ? {} : {max: check.max}), count: matches.length,
          passed: problems.length === 0, ...(problems.length ? {problems: problems.slice(0, 5)} : {})};
}

// `workload` comes from workloads.json through the server: TinyDraw runs to its automated verdict,
// pocket-tank for a fixed guest duration with console checks instead of a firmware verdict.
export async function runBattery(load, emit, jit = true, chain = false, workload = {name: 'tinydraw'}) {
  const fixedDuration = workload.name !== 'tinydraw';
  const enc = new TextEncoder(), dec = new TextDecoder();
  const schema = fixedDuration ? null : await (await fetch(new URL('./verdict-schema.json', import.meta.url))).json();
  const started = performance.now();
  let w, serial = '', frames = 0;
  const logs = [];
  const blockJit = createJitHost(() => w);
  const mem = () => new Uint8Array(w.memory.buffer);
  const hostLog = (p,n) => { const line = dec.decode(mem().subarray(p,p+n)); logs.push(line); emit({type:'log',line}); };
  const wasmBytes = await load('wasm');
  w = (await WebAssembly.instantiate(wasmBytes, {env:{...blockJit.imports,host_log:hostLog,host_profile_now:()=>performance.now()}})).instance.exports;
  const diagnosticExports = Object.keys(w).filter(name => DIAGNOSTIC_EXPORT.test(name)).sort();
  const withBytes = (b,f) => {const p=w.esp32sim_alloc(b.length);mem().set(b,p);try{return f(p,b.length);}finally{w.esp32sim_free(p,b.length);}};
  // The S3 board, flash and PSRAM default to the AMOLED workloads'; `board` selects another chip.
  const emu = withBytes(enc.encode(workload.board ?? 'waveshare-amoled18-v2'),(p,n)=>w.esp32sim_new(p,n,workload.flashMb ?? 16,workload.psramMb ?? 8));
  if (!emu) throw Error('create failed');
  const kinds = [['rom',0],['bootloader',1],['ptable',2],['app',3],['elf',4]].filter(([name]) => !fixedDuration || (workload.assets || []).includes(name));
  for (const [name,kind] of kinds) {
    const rc=withBytes(await load(name),(p,n)=>w.esp32sim_load(emu,kind,p,n));
    if(rc)throw Error(`load ${name}: ${rc}`);
  }
  const appliedExports = applyExperiments(w, emu, workload.exports ?? []);
  for (const [name, offset] of Object.entries(workload.flashAt || {})) {
    const rc=withBytes(await load(name),(p,n)=>w.esp32sim_load_at(emu,offset>>>0,p,n));
    if(rc)throw Error(`load ${name} at ${offset}: ${rc}`);
  }
  if(w.esp32sim_boot(emu,0))throw Error('boot failed');
  w.esp32sim_set_jit(emu, jit ? 1 : 0);
  w.esp32sim_set_block_chaining?.(emu, chain ? 1 : 0);
  const hz=w.esp32sim_cpu_hz(emu), executionStart=performance.now(), guestLimit=hz*(workload.guestSeconds||480), serialSource=workload.serialSource||'usb';
  let lastReport=executionStart, status='timeout', stopCode=0;
  function drain(){
    const n=w.esp32sim_out_take(emu);
    for(let i=0;i<n;i++){
      const kind=w.esp32sim_out_kind(emu,i),p=w.esp32sim_out_ptr(emu,i),len=w.esp32sim_out_len(emu,i);
      if(kind!==1){frames++;continue;}
      const msg=JSON.parse(dec.decode(mem().subarray(p,p+len)));
      if(msg.t==='serial' && msg.src===serialSource){serial+=msg.data;emit({type:'serial',data:msg.data,wallMs:performance.now()-executionStart});}
      else if(msg.t==='emu')emit({type:'emu',line:msg.msg});
    }
  }
  try {
    while(w.esp32sim_cycles(emu)<guestLimit && performance.now()-executionStart<1800000){
      stopCode=w.esp32sim_run(emu,2000000,Date.now());drain();
      if(stopCode){status='stopped';break;}
      if(/Guru Meditation|TG1WDT_SYS_RST|stack overflow|task_wdt/.test(serial)||logs.some(l=>/chip reset|panic/i.test(l))){status='firmware-failure';break;}
      if(!fixedDuration && /TINYDRAW_GATE1_AUTOMATED_DONE[^\r\n]*[\r\n]/.test(serial)){status='completed';break;}
      if(performance.now()-lastReport>2000){lastReport=performance.now();emit({type:'progress',guestSeconds:w.esp32sim_cycles(emu)/hz,wallSeconds:(lastReport-executionStart)/1000,frames,jit:{...blockJit.stats},tail:serial.slice(-400)});await new Promise(r=>setTimeout(r,0));}
    }
    if(fixedDuration && status==='timeout' && w.esp32sim_cycles(emu)>=guestLimit)status='completed';
    const checks=fixedDuration?(workload.checks||[]).map(c=>evaluateCheck(c, serial)):null;
    const verdict=fixedDuration?null:completedVerdict(serial, schema);
    const verdictValidation=fixedDuration?{schema:workload.schema,valid:true,passed:checks.length>0&&checks.every(c=>c.passed),error:null}:validateVerdict(verdict, schema);
    const result={workload:workload.key ?? workload.name,board:workload.board ?? 'waveshare-amoled18-v2',flashMb:workload.flashMb ?? 16,psramMb:workload.psramMb ?? 8,cpuHz:hz,workloadAlias:workload.name,appliedExports,checks,status,stopCode,verdict,verdictValidation,instrumented:diagnosticExports.length>0,diagnosticExports,passed:status==='completed'&&verdictValidation.passed,guestSeconds:w.esp32sim_cycles(emu)/hz,wallSeconds:(performance.now()-executionStart)/1000,setupSeconds:(executionStart-started)/1000,instructions:w.esp32sim_insns(emu),frames,chainedBackedges:optionalCounter(w, 'esp32sim_chained_backedges', emu),jit:{...blockJit.stats,instructions:w.esp32sim_block_jit_insns(emu)},logs};
    w.esp32sim_profile_report?.(emu);emit({type:'result',...result});return result;
  }finally{w.esp32sim_delete(emu);}
}
