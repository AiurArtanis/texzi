"""Synthetic files only, no live device or timing samples."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import test_windows_performance as fixture
from windows_wheel_audit import audit


class WheelAudit(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.trace = fixture.Contract.manual()
        self.write("diagnostics.txt", "TEXZI_DIAG1 wheel 1 1 1")
        self.write("display.txt", "TEXZI_DISPLAY1 stable 2560 1440 120 1.25 144")
        self.emit()

    def write(self, name, *lines):
        (self.root / name).write_bytes(("\n".join(lines) + "\n").encode("ascii"))

    def emit(self):
        events = fixture.sealed(self.trace)["events"]
        self.write("events.txt", *events)
        reasons = dict(wheel="accepted", notch="accepted", motion="pending", scroll="pixel",
                       unmatched="ambiguous", foreign="direction", interrupted="pending")
        self.log = []
        for line in events[6:-1]:
            _, seq, kind, *_ = line.split()
            self.log.append(f"TEXZI_WHEEL1 {seq} {kind} {reasons[kind]}")
        self.log.append(events[-1].replace("PERF2", "WHEEL1") + f" {len(self.log)}")
        self.write("wheel-verdicts.txt", *self.log)

    def check(self):
        return audit(self.root, 1000, 1400, 11400)

    def test_late_burst_is_rejected_even_with_complete_sidecar(self):
        self.trace["events"][14:] = [
            f"TEXZI_PERF1 {kind} 0 {10400 + gap}"
            for kind, gap in (("wheel", 0), ("motion", 2), ("scroll", 10),
                              ("motion", 12), ("scroll", 26))]
        self.emit()
        report = self.check()
        self.assertEqual(report["counts"]["wheel"], 2)
        self.assertIn("wheel input outside delivery window", report["errors"])

    def test_refresh_not_qpc(self):
        for hz in (60, 144):
            self.write("display.txt", f"TEXZI_DISPLAY1 stable 2560 1440 120 1.25 {hz}")
            result = self.check()
            self.assertEqual(result["display"]["displayRefreshHz"], hz)
            self.assertEqual(result["qpcFrequency"], 1000)
            self.assertTrue(result["diagnosticOnly"])
            self.assertEqual(result["errors"], [])
            self.assertEqual(result["counts"]["scroll"], 5)

    def test_each_rejection_survives_later_success(self):
        self.trace["events"][8:8] = ["TEXZI_PERF1 unmatched 0 1502", "TEXZI_PERF1 foreign 0 1503"]
        self.trace["events"].append("TEXZI_PERF1 interrupted 0 5500")
        self.emit()
        result = self.check()
        self.assertTrue(result["errors"])
        self.assertEqual([(r["seq"], r["burst"], r["reason"]) for r in result["rejected"]],
                         [(9, 1, "ambiguous"), (10, 1, "direction"), (22, 2, "pending")])

    def test_mismatched_torn_or_untrusted_verdicts(self):
        for first in (self.log[1], self.log[0].replace("wheel", "notch"),
                      self.log[0].replace("accepted", "other")):
            self.write("wheel-verdicts.txt", first, *self.log[1:])
            with self.assertRaises(ValueError):
                self.check()
        for lines in (self.log[:-1], self.log[1:], self.log + self.log[-1:]):
            self.write("wheel-verdicts.txt", *lines)
            with self.assertRaises(ValueError):
                self.check()
        self.write("wheel-verdicts.txt", *self.log)
        self.trace["events"][7] = "TEXZI_PERF1 motion 0 1502"
        self.write("events.txt", *fixture.sealed(self.trace)["events"])
        with self.assertRaises(ValueError):
            self.check()

    def test_missing_motion_and_changed_display(self):
        self.write("diagnostics.txt", "TEXZI_DIAG1 wheel 1 0 0")
        self.assertTrue(self.check()["errors"])
        self.write("diagnostics.txt", "TEXZI_DIAG1 wheel 1 1 1")
        for mode in ("changed unknown unknown unknown unknown unknown", "unknown 2560 1440 120 1.25 unknown",
                     "stable 2560 1440 120 1 60"):
            self.write("display.txt", "TEXZI_DISPLAY1 " + mode)
            self.assertTrue(self.check()["errors"])

    def test_original_timing_and_binding_still_required(self):
        with self.assertRaises(ValueError):
            audit(self.root, 1000, 1400, 11399)
        self.trace["events"][5] = "TEXZI_PERF1 bound 0 1231"
        self.emit()
        with self.assertRaises(ValueError):
            self.check()
        self.trace = fixture.Contract.manual()
        self.trace["events"].pop()
        self.emit()
        self.assertIn("missing intervals or unfinished wheel burst", self.check()["errors"])

    def test_calibration_failed_or_corrupt_stream(self):
        data = (self.root / "events.txt").read_bytes()
        for content in (data[:-1], data.replace(b" end ", b" failed "),
                        data.replace(b"PERF2", b"CAL1"), data.replace(b"1501", b"1502")):
            (self.root / "events.txt").write_bytes(content)
            with self.assertRaises(ValueError):
                self.check()


if __name__ == "__main__":
    unittest.main()
