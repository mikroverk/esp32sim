# Tabulates RTCDUMP lines: one column per (stage, boot) for each RTC_CNTL offset that differs anywhere.
import sys, re
NAMES = {0x00:'OPTIONS0',0x04:'SLP_TIMER0',0x08:'SLP_TIMER1',0x0c:'TIME_UPDATE',0x10:'TIME0',0x14:'TIME1',0x18:'STATE0',0x1c:'TIMER1',0x20:'TIMER2',0x24:'TIMER3',0x28:'TIMER4',0x2c:'TIMER5',0x30:'ANA_CONF',0x34:'RESET_STATE',0x38:'WAKEUP_STATE',0x3c:'INT_ENA',0x40:'INT_RAW',0x44:'INT_ST',0x48:'INT_CLR',0x4c:'STORE0',0x50:'STORE1',0x54:'STORE2',0x58:'STORE3',0x5c:'EXT_XTL_CONF',0x60:'EXT_WAKEUP_CONF',0x64:'SLP_REJECT_CONF',0x68:'CPU_PERIOD_CONF',0x6c:'SDIO_ACT_CONF',0x70:'CLK_CONF',0x74:'SDIO_CONF',0x78:'BIAS_CONF',0x7c:'REG',0x80:'PWC',0x84:'DIG_PWC',0x88:'DIG_ISO',0x8c:'WDTCONFIG0',0x90:'WDTCONFIG1',0x94:'WDTCONFIG2',0x98:'WDTCONFIG3',0x9c:'WDTCONFIG4',0xa0:'WDTFEED',0xa4:'WDTWPROTECT',0xa8:'TEST_MUX',0xac:'SW_CPU_STALL',0xb0:'STORE4',0xb4:'STORE5',0xb8:'STORE6',0xbc:'STORE7',0xc0:'LOW_POWER_ST',0xc4:'DIAG1',0xc8:'HOLD_FORCE',0xcc:'EXT_WAKEUP1',0xd0:'EXT_WAKEUP1_STATUS',0xd4:'BROWN_OUT',0xd8:'DATE(0x13c)'}
def load(path, stage):
    cols = []
    for line in open(path):
        m = re.search(r'RTCDUMP (\w+) reset=(\d+)((?: [0-9a-f]{8})+)', line)
        if m and m.group(1) == stage:
            cols.append((m.group(2), [int(w, 16) for w in m.group(3).split()]))
    return cols
if __name__ == '__main__':
    stage = sys.argv[1]
    cols = []
    for p in sys.argv[2:]:
        tag = p.split('/')[-1].rsplit('.', 1)[0]
        cols += [(f"{tag}:{r}", v) for r, v in load(p, stage)]
    print('off  name               ' + ' '.join(f"{c[0][-12:]:>12}" for c in cols))
    for i in range(len(cols[0][1])):
        vals = [c[1][i] for c in cols]
        mark = '' if len(set(vals)) == 1 else ' *'
        print(f"{i*4:03x}  {NAMES.get(i*4,'?'):18} " + ' '.join(f"    {v:08x}" for v in vals) + mark)
