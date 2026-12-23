#!/usr/bin/env python3
"""Make a card image for --sd and --sd-rw: an MBR and one FAT32 volume with what a folder holds.

    tools/make-sd-image.py card.img folder                  # a 64 MiB card with the folder's contents
    tools/make-sd-image.py card.img folder --size-mib 512   # a larger one
    tools/make-sd-image.py card.img                         # an empty card

Empty directories and dotfiles go on the card too. Left out, and named in the output, is only what
macOS puts into folders by itself: .DS_Store and ._*. A link to a file is copied as the file. The
tool stops at what FAT32 cannot hold (a name with one of "*/:<>?\\| or a dot or space at its end,
two names that differ only in case, a file of 4 GiB or more), at a link to a directory, and at an
image that exists, which may be a --sd-rw card with data on it. Every date is 1980-01-01 and the order
is that of the names, so the same folder gives the same bytes on every host.

The volume is laid out as tests/sd_image.rs does it, from Microsoft's FAT32 File System Specification
1.03 (fatgen103); the sections are named below. A name that is not an upper-case 8.3 name gets long
name entries and an 8.3 alias. The alias of hello.txt is HELLO.TXT: ESP-IDF builds FatFs without long
names by default (CONFIG_FATFS_LFN_NONE), and that firmware finds a file by its alias alone.
"""
import argparse, itertools, os, re, struct, sys, unicodedata
from pathlib import Path

SECTOR, PARTITION, RESERVED, EOC = 512, 2048, 32, 0x0fff_ffff
DATE = 1 << 5 | 1                                   # 1980-01-01, the first date FAT can hold
# "FAT Volume Initialization", DskTableFAT32: up to this many sectors, sectors per cluster
CLUSTERS = (532480, 1), (16777216, 8), (33554432, 16), (67108864, 32), (0xffff_ffff, 64)
CHARS = r"A-Z0-9!#$%&'()@^_`{}~-"                   # what an 8.3 name may hold


class Node:
    """A file, or a directory if it has `children`; `cluster` is its first and `count` how many."""
    def __init__(self, path, name, children=None, size=0):
        self.path, self.name, self.children, self.size = path, name, children, size
        self.alias, self.cluster, self.count = b'', 0, 0


def scan(folder, skipped):
    """The nodes for what `folder` holds, in the order of their names. Those are in NFC, before they are
    sorted too: macOS may keep an accent as a character of its own."""
    nodes = []
    for name, p in sorted((unicodedata.normalize('NFC', p.name), p) for p in folder.iterdir()):
        if p.name == '.DS_Store' or p.name.startswith('._'): skipped.append(p); continue
        if p.is_dir() and not p.is_symlink(): nodes.append(Node(p, name, scan(p, skipped)))
        elif p.is_file(): nodes.append(Node(p, name, size=p.stat().st_size))
        else: raise ValueError(f'{p}: neither a file nor a directory (a link to a directory is not followed)')
        if nodes[-1].size > 0xffff_ffff: raise ValueError(f'{p}: a file on FAT32 is smaller than 4 GiB')
    try: names = aliases([n.name for n in nodes])
    except ValueError as e: raise ValueError(f'{folder}: {e}') from None
    for n in nodes: n.alias = names[n.name]
    return nodes


def is_short(name):
    return name.isascii() and re.fullmatch(rf'[{CHARS}]{{1,8}}(\.[{CHARS}]{{1,3}})?', name.upper()) is not None


def aliases(names):
    """The 8.3 alias of each name of a directory, as the 11 bytes of its entry: the name itself in upper
    case where that is an 8.3 name, else what is left of it without spaces and dots, cut and numbered."""
    out, seen, taken, numbers = {}, set(), set(), {}
    for name in sorted(names, key=lambda n: not is_short(n)):    # a numbered alias keeps clear of the names
        if re.search(r'[\x00-\x1f"*/:<>?\\|\x7f]|[. ]$', name) or len(name.encode('utf-16-le')) > 2 * 255:
            raise ValueError(f'FAT cannot hold the name {name!r}')
        upper = ''.join(c.upper() if len(c.upper()) == 1 else c for c in name)    # one for one: strasse is not straße
        if upper in seen: raise ValueError(f'FAT takes {name!r} and another name for the same: they differ only in case')
        seen.add(upper)
        base, _, ext = upper.rpartition('.')
        if not base.strip('. '): base, ext = upper, ''           # no dot, or only dots that lead
        if is_short(name): alias = f'{base:8}{ext:3}'
        else:
            base, ext = (re.sub(rf'[^{CHARS}]', '_', re.sub('[. ]', '', s)) for s in (base, ext))
            for n in itertools.count(numbers.get((base[:6], ext[:3]), 1)):
                alias = f'{base[:7 - len(str(n))]}~{n}'.ljust(8) + f'{ext[:3]:3}'
                if alias not in taken: break
            numbers[base[:6], ext[:3]] = n + 1
        taken.add(alias)
        out[name] = alias.encode('ascii')
    return out


def entry(alias, attr, cluster, size):
    """One entry of 32 bytes ("FAT Directory Structure")."""
    return struct.pack('<11sBBBHHHHHHHI', alias, attr, 0, 0, 0, DATE, DATE, cluster >> 16, 0, DATE, cluster & 0xffff, size)


def long_name(name, alias):
    """The entries before it with its long name, if it needs them ("FAT Long Directory Entries"): 13 UTF-16
    units each, the last ones first, tied to the alias by a sum over it."""
    if name.encode() == alias[:8].rstrip() + (b'.' + alias[8:].rstrip() if alias[8:].strip() else b''): return b''
    units, check = name.encode('utf-16-le'), 0
    count = -(-len(units) // 26)
    units = (units + b'\0\0').ljust(26 * count, b'\xff')         # the NUL only where there is room for it
    for c in alias: check = ((check & 1) << 7) + (check >> 1) + c & 0xff
    parts = [(i + 1 | (0x40 if i + 1 == count else 0), units[26 * i:26 * i + 26]) for i in range(count)]
    return b''.join(struct.pack('<B10sBBB12sH4s', n, u[:10], 0x0f, 0, check, u[10:22], 0, u[22:]) for n, u in reversed(parts))


def directory(node, parent):
    """The bytes of a directory. The root has no `parent` and no dot entries; ".." to the root is cluster 0."""
    out = [entry(b'.'.ljust(11), 0x10, node.cluster, 0), entry(b'..'.ljust(11), 0x10, parent.cluster if parent.name else 0, 0)] if parent else []
    for n in node.children: out += long_name(n.name, n.alias), entry(n.alias, 0x20 if n.children is None else 0x10, n.cluster, n.size)
    return b''.join(out)


def layout(size_mib):
    """The volume of a card: its sectors, sectors per cluster, sectors per FAT and clusters."""
    total = size_mib * 2048 - PARTITION
    spc = next((spc for limit, spc in CLUSTERS if total <= limit), 64)
    fat = -(-(total - RESERVED) // ((256 * spc + 2) // 2))       # "FAT Volume Initialization", TmpVal1 / TmpVal2
    clusters = (total - RESERVED - 2 * fat) // spc
    if clusters < 65525 or total > 0xffff_ffff:                  # fewer clusters are FAT16: "FAT Type Determination"
        raise ValueError(f'a FAT32 card is 34 MiB to 2 TiB, not {size_mib} MiB')
    return total, spc, fat, clusters


def make(image, children, size_mib):
    """Write the card with the nodes `children` in its root directory."""
    total, spc, fat, clusters = layout(size_mib)
    root = Node(None, '', children)
    nodes, table = [(root, None)], [0x0fff_fff8, EOC]
    for node, parent in nodes:                                   # grows as it goes: the root, its children, theirs
        if node.children is not None:
            nodes += ((n, node) for n in node.children)
            size = len(directory(node, parent))
            if size > 65536 * 32: raise ValueError(f'{node.path or "the folder"}: a directory on FAT ends at 65536 entries')
        else: size = node.size
        node.count = max(-(-size // (spc * SECTOR)), node.children is not None)
        if node.count:                                           # an empty file has no cluster, an empty directory one
            node.cluster = len(table)
            table += [*range(node.cluster + 1, node.cluster + node.count), EOC]
            if len(table) - 2 > clusters: raise ValueError(f'the folder does not fit on a card of {size_mib} MiB: give a larger --size-mib')
    # "Boot Sector and BPB", then the FAT32 fields from offset 36. No label: "NO NAME" here and no entry in the root.
    boot = struct.pack('<3s8sHBHBHHBHHHII', b'\xeb\x58\x90', b'ESP32SIM', SECTOR, spc, RESERVED, 2, 0, 0, 0xf8, 0, 63, 255, PARTITION, total)
    boot += struct.pack('<IHHIHH12xBBBI11s8s420xH', fat, 0, 0, root.cluster, 1, 6, 0x80, 0, 0x29, 0x5d1c_0b17, b'NO NAME    ', b'FAT32   ', 0xaa55)
    # "FAT32 FSInfo Sector Structure and Backup Boot Sector": how many clusters are free and the first, or no hint
    free = clusters + 2 - len(table)
    info = struct.pack('<I480xIII12xI', 0x4161_5252, 0x6141_7272, free, len(table) if free else 0xffff_ffff, 0xaa55_0000)
    mbr = struct.pack('<440xI2x4s4sII48xH', 0x5d1c_0b17, b'\0\xfe\xff\xff', b'\x0c\xfe\xff\xff', PARTITION, total, 0xaa55)
    f = open(image, 'xb')
    def put(sector, data): f.seek(sector * SECTOR); f.write(data)
    try:
        with f:
            f.truncate(size_mib << 20)
            put(0, mbr)
            for at in 0, 6: put(PARTITION + at, boot + info)
            for n in 0, 1: put(PARTITION + RESERVED + n * fat, struct.pack(f'<{len(table)}I', *table))
            for node, parent in nodes:
                data = node.path.read_bytes() if node.children is None else directory(node, parent)
                if node.children is None and len(data) != node.size: raise ValueError(f'{node.path} changed while it was copied')
                if data: put(PARTITION + RESERVED + 2 * fat + (node.cluster - 2) * spc, data)
    except BaseException: os.unlink(image); raise                # leave no half a card
    return [n for n, _ in nodes[1:]]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('image', help='the image to write; it must not exist')
    ap.add_argument('folder', nargs='?', type=Path, help='what goes into the root directory (default: nothing)')
    ap.add_argument('--size-mib', type=int, default=64, help='size of the card (default 64; at least 34)')
    a = ap.parse_args()
    skipped = []
    try: nodes = make(a.image, scan(a.folder, skipped) if a.folder else [], a.size_mib)
    except (OSError, ValueError) as e: sys.exit(f'make-sd-image: {e}')
    for p in skipped: print(f'skipped {p}')
    files = sum(n.children is None for n in nodes)
    print(f'{a.image}: {a.size_mib} MiB, FAT32, files: {files}, directories: {len(nodes) - files}')


if __name__ == '__main__': main()
