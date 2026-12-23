"""make-sd-image.py's cards, read back by a reader that shares no code with it. `Card` takes every
position from the image (partition, BPB, FAT) and checks what must hold for any card on the way."""
import hashlib
import importlib.util
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unicodedata
import unittest

TOOL = Path(__file__).with_name('make-sd-image.py')
spec = importlib.util.spec_from_file_location('make_sd_image', TOOL)
tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tool)

LAST = 0x0fff_ffff
DATE = 0x0021  # 1980-01-01


class Card:
    """`files` maps a path to its content, or to None for a directory; `alias` maps it to its 8.3
    name, `slots` to its number of long-name entries, `cluster` to its first cluster."""
    def __init__(self, image):
        with open(image, 'rb') as self.file: self.check(Path(image).stat().st_size)

    def read(self, sector, count):
        self.file.seek(sector * 512)
        return self.file.read(count * 512)

    def check(self, size):
        mbr = self.read(0, 1)
        assert mbr[510:] == b'\x55\xaa' and mbr[446 + 4] == 0x0c, 'an MBR with a FAT32 (LBA) partition first'
        assert not any(mbr[462:510]), 'and no other'
        self.first, self.sectors = struct.unpack_from('<II', mbr, 446 + 8)
        assert (self.first + self.sectors) * 512 == size, 'the partition ends with the image'
        self.boot = boot = self.read(self.first, 1)
        size, self.spc, reserved, fats, root_entries, total16, media, fat16 = struct.unpack_from('<HBHBHHBH', boot, 11)
        self.hidden, total, self.fat_sectors, flags, version, root, info, backup = struct.unpack_from('<IIIHHIHH', boot, 28)
        assert (size, fats, root_entries, total16, media, fat16, flags, version, info, backup) == (512, 2, 0, 0, 0xf8, 0, 0, 0, 1, 6)
        assert boot[82:90] == b'FAT32   ' and boot[510:] == b'\x55\xaa' and boot[0] == 0xeb and boot[2] == 0x90
        assert total == self.sectors and self.hidden == self.first
        self.info = self.read(self.first + info, 1)
        assert self.read(self.first + backup, 2) == boot + self.info, 'the backup boot sector and FSInfo'
        fat = self.read(self.first + reserved, self.fat_sectors)
        assert self.read(self.first + reserved + self.fat_sectors, self.fat_sectors) == fat, 'the two FATs are the same'
        self.data = self.first + reserved + 2 * self.fat_sectors
        self.clusters = (self.first + self.sectors - self.data) // self.spc
        assert self.clusters >= 65525 and len(fat) // 4 >= self.clusters + 2
        self.fat = struct.unpack_from(f'<{self.clusters + 2}I', fat)
        assert self.fat[:2] == (0x0fff_fff8, LAST) and not any(fat[4 * len(self.fat):])
        self.used, self.files, self.alias, self.slots, self.cluster = set(), {}, {}, {}, {'': root}
        self.walk('', root, None)
        lead, struc, free, following, trail = struct.unpack('<I480xIII12xI', self.info)
        assert (lead, struc, trail) == (0x4161_5252, 0x6141_7272, 0xaa55_0000)
        assert self.used == {n for n, v in enumerate(self.fat) if v} - {0, 1}, 'no cluster is lost'
        assert free == self.fat.count(0), 'FSInfo has the free clusters'
        if free: assert following == max(self.used) + 1 < len(self.fat), 'and the one after the last used'
        else: assert following == 0xffff_ffff, 'and no hint without one'

    def chain(self, cluster):
        out = []
        while True:
            assert 2 <= cluster < len(self.fat) and cluster not in self.used, 'every cluster is in one chain'
            self.used.add(cluster)
            out.append(self.read(self.data + (cluster - 2) * self.spc, self.spc))
            if self.fat[cluster] == LAST: return b''.join(out)
            cluster = self.fat[cluster]

    def walk(self, path, cluster, parent):
        data, long, seen = self.chain(cluster), [], []
        assert parent is None or data[:11] + data[32:43] == b'.          ..         ', 'a subdirectory starts with its dot entries'
        for at in range(0, len(data), 32):
            e = data[at:at + 32]
            if e[0] == 0:
                assert not any(data[at:]), 'nothing after the end'
                break
            if e[11] == 0x0f:
                assert e[12] == 0 and e[26:28] == b'\0\0'
                long.append(e)
                continue
            alias, attr, *zero, created, accessed, high, time, written, low, size = struct.unpack('<11sBBBHHHHHHHI', e)
            assert zero == [0, 0, 0] and time == 0 and created == accessed == written == DATE
            first = high << 16 | low
            if parent is not None and at < 64:
                want = [(b'.          ', cluster), (b'..         ', parent)][at // 32]
                assert (alias, first, attr, size, long) == (*want, 0x10, 0, []), 'the two dot entries'
                continue
            assert alias not in seen, 'an alias names one entry'
            seen.append(alias)
            short = alias[:8].decode().rstrip() + ('.' + alias[8:].decode().rstrip()).rstrip('.')
            name = f'{path}/{self.long(long, alias) if long else short}'
            assert name not in self.files
            self.alias[name], self.slots[name], self.cluster[name], long = short, len(long), first, []
            if attr == 0x10:
                assert size == 0
                self.files[name] = None
                self.walk(name, first, cluster if path else 0)
            else:
                assert attr == 0x20
                content = self.chain(first) if first else b''
                assert len(content) == -(-size // (self.spc * 512)) * self.spc * 512, 'as many clusters as the size needs'
                assert not any(content[size:])
                self.files[name] = content[:size]
        assert not long

    @staticmethod
    def long(entries, alias):
        check = 0
        for c in alias: check = ((check >> 1 | check << 7) + c) & 0xff
        assert [e[0] for e in entries] == [len(entries) | 0x40, *range(len(entries) - 1, 0, -1)], 'the last part first'
        assert all(e[13] == check for e in entries), 'tied to the alias'
        name, end, rest = b''.join(e[1:11] + e[14:26] + e[28:32] for e in reversed(entries)).decode('utf-16-le').partition('\0')
        assert set(rest) <= {'\uffff'} and len(rest) < 13 and (end or not rest), 'NUL, then 0xffff to the end'
        return name


class Case(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.folder, self.image = self.tmp / 'folder', self.tmp / 'card.img'
        self.folder.mkdir()

    def put(self, path, content=b''):
        p = self.folder / path
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(content)
        return p

    def make(self, size_mib=64):
        """The card of `folder` and what was skipped."""
        skipped = []
        self.image.unlink(missing_ok=True)
        tool.make(self.image, tool.scan(self.folder, skipped), size_mib)
        self.assertEqual(self.image.stat().st_size, size_mib << 20)
        return Card(self.image), [str(p.relative_to(self.folder)) for p in skipped]

    def refused(self, message, size_mib=64):
        with self.assertRaisesRegex(ValueError, message): self.make(size_mib)
        self.assertFalse(self.image.exists(), 'no image is left')


class CardTests(Case):
    def test_the_readme_card(self):
        """examples/waveshare-amoled175/README.md, "microSD": its bytes on any host, whatever the
        order and the dates of the folder."""
        for order in (1, -1):
            for n, step in enumerate([lambda: (self.folder / 'data').mkdir(), lambda: self.put('hello.txt', b'hello from the card\n')][::order]): step()
            os.utime(self.folder / 'hello.txt', (order + 10**9, order + 10**9))
            card, _ = self.make()
            self.assertEqual(card.files, {'/data': None, '/hello.txt': b'hello from the card\n'})
            self.assertEqual(hashlib.sha256(self.image.read_bytes()).hexdigest(), 'dbd901be801f2ae9b6bdc219207048993f0a8513bfc22a4553d3b683293dfdc1')
            (self.folder / 'hello.txt').unlink()
            (self.folder / 'data').rmdir()

    def test_an_empty_card(self):
        card, _ = self.make(34)
        self.assertEqual((card.files, card.first, card.spc), ({}, 2048, 1))
        self.assertEqual(card.boot[71:82], b'NO NAME    ')

    def test_sizes_around_a_cluster(self):
        want = {f'/f{n}': bytes(i % 251 + 1 for i in range(n)) for n in (0, 1, 511, 512, 513, 4095, 4096, 4097, 20000)}
        for path, content in want.items(): self.put(path[1:], content)
        for size_mib, spc in ((64, 1), (512, 8)):
            card, _ = self.make(size_mib)
            self.assertEqual((card.files, card.spc), (want, spc))
            self.assertEqual(card.cluster['/f0'], 0)

    def test_a_cluster_number_of_more_than_16_bits(self):
        with self.put('a').open('wb') as f: f.truncate(65536 * 512)
        self.put('b', b'behind it')
        card, _ = self.make()
        self.assertEqual((card.files['/b'], card.cluster['/b']), (b'behind it', 65539))

    def test_directories(self):
        """Empty ones, nested ones (`Card.walk` checks the dot entries), and one of several clusters."""
        want = {'/a': None, '/a/b': None, '/a/b/c': None, '/a/b/c/deep.txt': b'deep', '/a/b/empty': None, '/empty': None, '/many': None}
        self.put('a/b/c/deep.txt', b'deep')
        (self.folder / 'a/b/empty').mkdir()
        (self.folder / 'empty').mkdir()
        for i in range(300):
            want[f'/many/tile {i:03}.bin'] = b'%d' % i
            self.put(f'many/tile {i:03}.bin', b'%d' % i)
        for size_mib in (64, 512):
            card, _ = self.make(size_mib)
            self.assertEqual(card.files, want)
            self.assertEqual(list(card.files), sorted(want), 'a directory is in the order of its names')
        self.assertEqual([card.alias[f'/many/tile {i:03}.bin'] for i in (0, 8, 9, 10, 19)],
                         ['TILE00~1.BIN', 'TILE00~9.BIN', 'TILE0~10.BIN', 'TILE01~1.BIN', 'TILE0~11.BIN'])

    def test_long_names(self):
        """13 characters fill an entry; 255 are the most."""
        names = {'thirteen.char': 1, 'fourteen.chars': 2, 'x' * 26: 2, 'x' * 27: 3, 'n' * 251 + '.txt': 20,
                 'a long name with spaces.text': 3, '\u65e5\u672c\u8a9e.txt': 1, '\U0001f600' * 7: 2, 'hello.txt': 1, 'Mixed': 1}
        for name in names: self.put(name, name.encode())
        card, _ = self.make()
        self.assertEqual(card.files, {'/' + name: name.encode() for name in names})
        self.assertEqual(card.slots, {'/' + name: slots for name, slots in names.items()})

    def test_an_upper_case_8_3_name_needs_no_long_one(self):
        for name in ('README', 'ABCDEFGH.TXT', 'A.B'): self.put(name)
        card, _ = self.make()
        self.assertEqual((set(card.files), set(card.slots.values())), ({'/README', '/ABCDEFGH.TXT', '/A.B'}, {0}))

    def test_an_accent_is_part_of_its_letter(self):
        """Finder stores the accent apart; firmware asks for the name as one writes it."""
        self.put('cafe\u0301.txt')
        self.assertEqual(list(self.make()[0].files), ['/caf\u00e9.txt'])

    def test_the_form_of_an_accent_does_not_change_the_card(self):
        """With the accents apart, café sorts before cafz, and ő before ü: their aliases differ in the number alone."""
        images = []
        for form in ('NFC', 'NFD'):
            self.folder = self.tmp / form
            for name in ('caf\u00e9.txt', 'cafz.txt', '\u0151.txt', '\u00fc.txt'): self.put(unicodedata.normalize(form, name), name.encode())
            card, _ = self.make()
            images.append(self.image.read_bytes())
            self.assertEqual(list(card.alias.items()), [('/cafz.txt', 'CAFZ.TXT'), ('/caf\u00e9.txt', 'CAF_~1.TXT'),
                                                        ('/\u00fc.txt', '_~1.TXT'), ('/\u0151.txt', '_~2.TXT')], form)
        self.assertTrue(images[0] == images[1], 'the same bytes')

    def test_aliases(self):
        """hello.txt has to be HELLO.TXT: a FatFs without long names looks for that."""
        want = {'hello.txt': 'HELLO   TXT', 'data': 'DATA       ', 'READ-ME.1': 'READ-ME 1  ', 'ABCDEFGH.IJK': 'ABCDEFGHIJK',
                'abcdefghi.txt': 'ABCDEF~1TXT', 'abc.text': 'ABC~1   TEX', 'a long name.text': 'ALONGN~2TEX', 'a long note.text': 'ALONGN~3TEX',
                'ALONGN~1.TEX': 'ALONGN~1TEX', 'a long name.html': 'ALONGN~1HTM', 'archive.tar.gz': 'ARCHIV~1GZ ', '.config': 'CONFIG~1   ',
                '..a.b': 'A~1     B  ', '..two': 'TWO~1      ', 'a+b': 'A_B~1      ', 'caf\u00e9': 'CAF_~1     ', '\u00df': '_~1        ', 'e.f+': 'E~1     F_ '}
        self.assertEqual({n: a.decode() for n, a in tool.aliases(list(want)).items()}, want)
        many = tool.aliases([f'number {i}' for i in range(12000)])
        self.assertEqual([many[f'number {i}'] for i in (0, 8, 9, 98, 99, 998, 999, 9999)],
                         [b'NUMBER~1   ', b'NUMBER~9   ', b'NUMBE~10   ', b'NUMBE~99   ', b'NUMB~100   ', b'NUMB~999   ', b'NUM~1000   ', b'NU~10000   '])
        self.assertEqual(len(set(many.values())), len(many))

    def test_what_is_skipped(self):
        for name in ('.DS_Store', '._photo.jpg', 'sub/.DS_Store', 'sub/._x', '.config', '.hidden/x', '..two', 'DS_Store', '_x'): self.put(name)
        card, skipped = self.make()
        self.assertEqual(set(card.files), {'/sub', '/.config', '/.hidden', '/.hidden/x', '/..two', '/DS_Store', '/_x'})
        self.assertEqual(skipped, ['.DS_Store', '._photo.jpg', 'sub/.DS_Store', 'sub/._x'])

    def test_a_link_to_a_file_is_the_file(self):
        (self.tmp / 'elsewhere').write_bytes(b'content')
        (self.folder / 'link').symlink_to(self.tmp / 'elsewhere')
        self.assertEqual(self.make()[0].files, {'/link': b'content'})


class LayoutTests(unittest.TestCase):
    def test_cluster_sizes(self):
        """fatgen103's DskTableFAT32: 512 bytes to 260 MB, then 4, 8, 16 and 32 KiB from 8, 16 and 32 GB on."""
        for size_mib, spc in ((34, 1), (261, 1), (262, 8), (8193, 8), (8194, 16), (16385, 16), (16386, 32), (32769, 32), (32770, 64), (2 << 20, 64)):
            total, got, fat, clusters = tool.layout(size_mib)
            self.assertEqual((total, got), (size_mib * 2048 - 2048, spc), size_mib)
            self.assertEqual(clusters, (total - 32 - 2 * fat) // spc)
            self.assertGreaterEqual(clusters, 65525 + 16, 'away from the limit, as the specification advises')
            self.assertGreaterEqual(fat * 128, clusters + 2, 'an entry for each')
            self.assertLessEqual(fat, -(-total // (128 * spc)), 'and not one for the FATs themselves')

    def test_sizes_refused(self):
        for size_mib in (-1, 0, 1, 33, (2 << 20) + 1):
            with self.assertRaisesRegex(ValueError, f'34 MiB to 2 TiB, not {size_mib} MiB'): tool.layout(size_mib)


class RefusalTests(Case):
    def test_an_existing_image_is_kept(self):
        self.image.write_bytes(b'firmware wrote here')
        with self.assertRaises(FileExistsError): tool.make(self.image, [], 64)
        self.assertEqual(self.image.read_bytes(), b'firmware wrote here')

    def test_names(self):
        for name in ('a:b', 'a"b', 'a*b', 'a<b', 'a>b', 'a?b', 'a\\b', 'a|b', 'a\nb', 'a\x7fb', 'dot.', 'space ', 'n' * 256, '\U0001f600' * 128):
            with self.assertRaisesRegex(ValueError, 'cannot hold the name'): tool.aliases([name])
        self.put('sub/what?')
        self.refused(r"folder/sub: FAT cannot hold the name 'what\?'")

    def test_names_that_differ_only_in_case(self):
        for pair in (['Data.txt', 'data.TXT'], ['a long name', 'A Long Name'], ['\u00c4', '\u00e4']):
            with self.assertRaisesRegex(ValueError, 'differ only in case'): tool.aliases(pair)
        self.assertEqual(len(tool.aliases(['strasse', 'stra\u00dfe'])), 2)

    def test_more_than_the_card_holds(self):
        """The last cluster counts: 34 MiB have 66504, one of them the root directory's."""
        clusters = tool.layout(34)[3]
        with self.put('big').open('wb') as f: f.truncate((clusters - 1) * 512)
        self.assertEqual(len(self.make(34)[0].used), clusters)
        with self.put('big').open('wb') as f: f.truncate((clusters - 1) * 512 + 1)
        self.refused('does not fit on a card of 34 MiB', 34)

    def test_a_file_of_4_gib(self):
        for size, message in ((1 << 32, 'smaller than 4 GiB'), ((1 << 32) - 1, 'does not fit')):
            with self.put('big').open('wb') as f: f.truncate(size)
            self.refused(message)

    def test_a_directory_of_more_than_65536_entries(self):
        nodes = [tool.Node(None, f'F{i}', []) for i in range(65537)]
        for n in nodes: n.alias = n.name.ljust(11).encode()
        with self.assertRaisesRegex(ValueError, 'ends at 65536 entries'): tool.make(self.image, nodes, 64)
        self.assertFalse(self.image.exists())
        tool.make(self.image, nodes[1:], 64)

    def test_what_is_neither_a_file_nor_a_directory(self):
        (self.tmp / 'elsewhere').mkdir()
        for target in ('.', self.tmp / 'elsewhere', 'nowhere'):
            link = self.folder / 'link'
            link.symlink_to(target)
            self.refused('folder/link: neither a file nor a directory')
            link.unlink()

    def test_a_file_that_changes_leaves_no_image(self):
        p = self.put('log.txt', b'one')
        nodes = tool.scan(self.folder, [])
        p.write_bytes(b'one two')
        with self.assertRaisesRegex(ValueError, 'log.txt changed'): tool.make(self.image, nodes, 64)
        self.assertFalse(self.image.exists())


class CommandTests(Case):
    def run_tool(self, *args):
        return subprocess.run([sys.executable, TOOL, *map(str, args)], capture_output=True, text=True, cwd=self.tmp)

    def test_a_folder(self):
        self.put('sub/a.txt', b'a')
        self.put('.DS_Store')
        r = self.run_tool('card.img', 'folder')
        self.assertEqual((r.returncode, r.stdout, r.stderr),
                         (0, f'skipped {Path("folder/.DS_Store")}\ncard.img: 64 MiB, FAT32, files: 1, directories: 1\n', ''))
        self.assertEqual(Card(self.image).files, {'/sub': None, '/sub/a.txt': b'a'})

    def test_no_folder_is_an_empty_card(self):
        r = self.run_tool('card.img', '--size-mib', 40)
        self.assertEqual((r.returncode, r.stdout), (0, 'card.img: 40 MiB, FAT32, files: 0, directories: 0\n'))
        self.assertEqual((Card(self.image).files, self.image.stat().st_size), ({}, 40 << 20))

    def test_refusals_are_one_line(self):
        self.image.write_bytes(b'')
        for args, message in ((['card.img'], 'File exists'), (['new.img', 'nowhere'], 'No such file'), (['new.img', 'folder', '--size-mib', 33], '34 MiB to 2 TiB')):
            r = self.run_tool(*args)
            self.assertEqual((r.returncode, r.stdout, r.stderr.count('\n')), (1, '', 1), r.stderr)
            self.assertRegex(r.stderr, f'^make-sd-image: .*{message}')


if __name__ == '__main__':
    unittest.main()
