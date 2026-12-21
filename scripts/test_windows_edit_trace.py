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

    def test_rich_diagnostic_is_separate_and_keeps_overlap_and_missing(self):
        lines = fixture()[:1]
        for i, edit in enumerate(fixture()[1:], 1):
            t = i * 50 + 5
            points = [t+2, t+3, 0, 0, 0, 2, t+7, t+8, 0, 2, t+1,
                      t+9, t+12, t+13, t+15, t+17]
            lines += [f"TEXZI_FLOW1 {i} {i+1} " + " ".join(map(str, points)),
                      f"TEXZI_COST1 {i} {i+1}" + " 1 2 3" * 7, edit]
        raw = sealed(lines)
        report = verify(raw, self.case, flow=True)
        self.assertFalse(report["eligibleForLatency"])
        self.assertNotIn("byAction", report)
        self.assertIsNone(report["events"][0]["qpc"]["applied"])
        self.assertEqual(report["events"][0]["qpc"]["drawn"], 70)
        with self.assertRaises(ValueError):
            verify(raw, self.case)
        for row, index, value in ((1, 1, "2"), (2, 2, "9"), (1, 8, "0"),
                                  (1, 12, "1"), (1, 9, "80"), (1, 15, "61"), (1, 18, "0"),
                                  (2, 3, "0"), (3, 7, "3")):
            bad = lines.copy()
            parts = bad[row].split()
            parts[index] = value
            bad[row] = " ".join(parts)
            with self.subTest(row=row, index=index), self.assertRaises(ValueError):
                verify(sealed(bad), self.case, flow=True)
        with self.assertRaises(ValueError):
            verify(raw, "short-first-source-10", flow=True)
        with self.assertRaises(ValueError):
            verify(sealed(fixture()), self.case, flow=True)
        for bad in (sealed(lines[0:2] + lines[3:]), raw[:-1], raw.replace(b" 70 ", b" 69 ")):
            with self.assertRaises(ValueError):
                verify(bad, self.case, flow=True)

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
