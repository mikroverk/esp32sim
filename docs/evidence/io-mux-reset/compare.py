# compare.py [dumps.json]: for each chip, the IO_MUX registers (PIN_CTRL and the pads) whose
# value at bootloader entry differs between the first silicon board and each emulator run.
import json, sys
PADS = {'esp32': 0x90, 'esp32s3 (UART console)': 0xc4, 'esp32s3 (USB console)': 0xc4, 'esp32c3': 0x58, 'esp32c6': 0x7c}
doc = json.load(open(sys.argv[1] if len(sys.argv) > 1 else 'dumps.json'))
for chip, d in doc['chips'].items():
    hw = d['silicon'][0]['bootloader_entry']
    boards = {tuple(b['bootloader_entry']) for b in d['silicon']}
    for run in ('emulator_main', 'emulator_this_change'):
        emu = d[run]['bootloader_entry']
        diff = [f'{4 * i:#04x}' for i in range(PADS[chip] // 4 + 1) if hw[i] != emu[i]]
        print(f'{chip}: {run}: {len(diff)} of {PADS[chip] // 4 + 1} differ {" ".join(diff)}'.rstrip())
    if len(boards) > 1: print(f'{chip}: the silicon boards differ')
