"""Offline PERF3 format controls. No measured results."""
import unittest

from windows_edit_trace import checksum, verify


def fixture():
    header = ["TEXZI_PERF3 0 run 1000 0 10 34 1"]
    for i, (old, new) in enumerate(zip("0101234321", "1012343210"), 1):
        start = 50 * i
        low, high = 34 + min(int(old), int(new)), 34 + int(old)
        header.append(f"TEXZI_PERF3 {i} edit {start} {start+5} {start+25} {i} {i+1} "
                      f"{low} {high} {34+int(new)} {1180000+int(new)}")
    return header


def sealed(lines):
    data = ("\n".join(lines) + "\n").encode()
    return data + f"TEXZI_PERF3 end {len(lines)} {checksum(data)}\n".encode()


class Trace(unittest.TestCase):
    case = "short-first-rich-10"

    def test_narrow_cycle(self):
        stats = verify(sealed(fixture()), self.case)["byAction"]
        self.assertEqual([stats[k]["presentMs"]["n"] for k in ("single", "series", "delete")], [1, 4, 5])
        self.assertEqual(stats["single"]["presentMs"]["maximum"], 25)
        self.assertEqual(stats["delete"]["commitMs"]["maximum"], 5)

    def test_reject_even_resealed_wrong_stage_or_anchor(self):
        for field, value in [(0, "TEXZI_PERF2"), (1, "3"), (3, "0"), (4, "49"), (5, "54"),
                             (6, "8"), (7, "3"), (8, "33"), (9, "35"), (10, "34"), (11, "1180000")]:
            lines = fixture()
            row = lines[1].split()
            row[field] = value
            lines[1] = " ".join(row)
            with self.subTest(field=field), self.assertRaises(ValueError):
                verify(sealed(lines), self.case)

    def test_reject_cross_run_or_incomplete(self):
        data = sealed(fixture())
        for raw in (data[:-1], data.replace(b"end", b"failed"), data.replace(b" 55 ", b" 54 "),
                    sealed(fixture()[:-1]), data + data):
            with self.assertRaises(ValueError):
                verify(raw, self.case)
        for case in ("short-first-source-10", "table-first-rich-10", "short-first-rich-200"):
            with self.assertRaises(ValueError):
                verify(data, case)


if __name__ == "__main__":
    unittest.main()
