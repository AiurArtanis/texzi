"""Offline contract tests. No real windows, timers, device or performance claims."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import csv
import json
import subprocess
import sys
import zipfile

import windows_performance as perf
from windows_performance_fixtures import corpus


def trace():
    return dict(schema=3, measureIdle=False, switchRequest=780, sourceAnchor="start", id="one", os="10.0", device="lab-a", cpu="test", processors=8,
                zip="A"*64, exe="B"*64, frequency=1000, launch=500, window=560, readable=620,
                provider=650, source=800, sourceSaved=1150, plain=1200, plainSaved=1350, dpi=120, hz=60, mode="rich",
                markdown=perf.digest(perf.MARKDOWN), large=perf.large_hash(),
                result="passed", phase="exit", events=[
                    "TEXZI_PERF1 body 0 600", "TEXZI_PERF1 change 804 804", "TEXZI_PERF1 change_source 804 820",
                    "TEXZI_PERF1 change 1204 1204", "TEXZI_PERF1 change_large 1204 1230"])


def report(t):
    data = list(perf.rows(t, dict(zip="A"*64, exe="B"*64)))
    return {row["metric"]: row for row in perf.summarize(data)}


class Contract(unittest.TestCase):
    def test_delayed_body(self):
        t = trace()
        baseline = report(t)
        t.update(readable=720, provider=755)
        t["events"][0] = "TEXZI_PERF1 body 0 700"
        changed = report(t)
        self.assertEqual(baseline["window"]["p95"], changed["window"]["p95"])
        for key in ("body", "readable"):
            self.assertEqual(changed[key]["p95"] - baseline[key]["p95"], 100)
        self.assertEqual(changed["provider"]["p95"], 255)
        self.assertEqual(changed["editable"]["p95"], 320)
        self.assertIsNone(changed["scroll"]["p95"])
        self.assertEqual(changed["change_source"]["p95"], 16)
        self.assertEqual(changed["change_large"]["p95"], 26)
        self.assertIsNone(changed["ime_source"]["p95"])

    def test_no_placeholder_save_or_idle_gap(self):
        t = trace()
        t.pop("provider")
        t["events"][0:3] = ["TEXZI_PERF1 change 804 804", "TEXZI_PERF1 superseded 804 815"]
        result = report(t)
        self.assertIsNone(result["editable"]["p95"])
        self.assertIsNone(result["body"]["p50"])
        self.assertIsNone(result["change_source"]["p99"])
        self.assertIsNone(result["scroll"]["max"])
        self.assertEqual(result["window"]["skipped"], 1)

    def test_synthetic_slow_frame_only_within_burst(self):
        events = [("wheel", 0, 1400), ("scroll", 0, 1410), ("scroll", 0, 1426),
                  ("scroll", 0, 1526), ("wheel", 0, 5000), ("scroll", 0, 5010)]
        self.assertEqual(perf.scroll_intervals(events, 1000), [16, 100])

    def test_wheel_events_are_retained_as_failed_trials(self):
        for wheel, scroll, reason in ((999, 999, "timestamp"), (999, 0, "timestamp"),
                                      (0, 999, "timestamp"), (0, 0, "unexpected wheel")):
            with self.subTest(wheel=wheel, scroll=scroll):
                t = trace()
                t["events"].extend([f"TEXZI_PERF1 wheel {wheel} 1500",
                                    f"TEXZI_PERF1 scroll {scroll} 1510",
                                    f"TEXZI_PERF1 scroll {scroll} 1540"])
                samples = list(perf.rows(t, dict(zip=t["zip"], exe=t["exe"])))
                self.assertTrue(all(r["result"] == "failed" and reason in r["reason"] for r in samples))
                self.assertEqual(report(t)["window"]["skipped"], 1)
                self.assertIsNone(report(t)["scroll"]["max"])
        t = trace()
        t["events"].append("TEXZI_PERF1 scroll 0 1510")
        self.assertEqual(report(t)["window"]["skipped"], 1)

    def test_empty_and_unverified_are_not_successes(self):
        for key in ("events", "sourceSaved", "plainSaved"):
            t = trace()
            if key == "events":
                t[key] = []
            else:
                t.pop(key)
            self.assertEqual(report(t)["window"]["skipped"], 1)
        t = trace()
        t.pop("provider")
        self.assertEqual(report(t)["editable"]["p95"], 320)

    def test_valid_pair_cannot_hide_another_invalid_event(self):
        for index, extra in (
            (1, ["TEXZI_PERF1 body 0 601"]),
            (9, ["TEXZI_PERF1 change 1499 1499"]),
            (3, ["TEXZI_PERF1 change 1000 1000", "TEXZI_PERF1 change_large 1000 1020"]),
            (3, ["TEXZI_PERF1 change 1000 1000", "TEXZI_PERF1 superseded 1000 1010"]),
            (3, ["TEXZI_PERF1 ime 1000 1000", "TEXZI_PERF1 ime_source 1000 1010"]),
        ):
            with self.subTest(extra=extra):
                t = trace()
                t["events"][index:index] = extra
                result = report(t)
                self.assertEqual(result["window"]["skipped"], 1)
                self.assertIsNone(result["change_source"]["p95"])

    def test_switch_and_saved_anchor_are_hard_boundaries(self):
        t = trace()
        for end in (780, 799):
            t["events"][0] = f"TEXZI_PERF1 body 0 {end}"
            self.assertEqual(report(t)["body"]["n"], 0)
        t = trace()
        t["events"][2] = "TEXZI_PERF1 change_heading 804 820"
        self.assertEqual(report(t)["change_source"]["n"], 0)
        t["sourceAnchor"] = "heading"
        self.assertEqual(report(t)["change_source"]["n"], 1)
        t.pop("switchRequest")
        self.assertEqual(report(t)["window"]["skipped"], 1)

    def test_separate_idle_measurement(self):
        t = trace()
        t.update(peakWorkingSet=500, startupSample=670, startupPeak=300)
        self.assertEqual(report(t)["startup_peak"]["max"], 300)
        self.assertIsNone(report(t)["idle"]["max"])
        t.update(measureIdle=True, idleStart=680, idleSample=750, idleWorkingSet=200)
        self.assertEqual(report(t)["peak"]["n"], 0)
        for key in ("switchRequest", "source", "sourceSaved", "plain", "plainSaved"):
            t[key] += 2000
        t["events"][1:] = ["TEXZI_PERF1 change 2804 2804", "TEXZI_PERF1 change_source 2804 2820",
                           "TEXZI_PERF1 change 3204 3204", "TEXZI_PERF1 change_large 3204 3230"]
        self.assertIsNone(report(t)["idle"]["max"])
        t["idleSample"] = 2700
        result = report(t)
        self.assertEqual(result["idle"]["max"], 200)
        self.assertEqual(result["peak"]["max"], 500)
        self.assertIsNone(result["editable"]["max"])
        self.assertEqual(result["idle"]["scenario"], "restore-idle-and-edit")

    def test_wrong_revision(self):
        t = trace()
        t["events"][2] = "TEXZI_PERF1 change_source 805 820"
        with self.assertRaisesRegex(ValueError, "superseded"):
            report(t)

    def test_failures_and_exclusions(self):
        t = trace()
        for status in ("failed", "timeout", "excluded"):
            t.update(result=status, reason="deliberate")
            result = report(t)["window"]
            self.assertEqual(result["skipped"], 1)
            self.assertIsNone(result["p95"])
        t.pop("reason")
        with self.assertRaises(ValueError):
            report(t)

    def test_mixed_inputs(self):
        for key in ("exe", "zip", "large", "markdown"):
            t = trace()
            t[key] = "bad"
            with self.assertRaises(ValueError):
                report(t)
        self.assertEqual(perf.percentiles(list(range(1, 101))),
                         {"p50": 50, "p95": 95, "p99": 99, "max": 100})

    def test_equal_byte_corpus(self):
        fixtures = dict(corpus())
        self.assertEqual(fixtures, dict(corpus()))
        self.assertEqual({len(fixtures[k]) for k in ("short.md", "single.md", "plain.txt", "table.md")},
                         {1_180_000})
        self.assertEqual(fixtures["short.md"].count(b"\n\n"), 20_000)
        self.assertEqual(fixtures["single.md"].count(b"\n"), 0)
        self.assertEqual(fixtures["table.md"].count(b"\n"), 20_002)
        self.assertLess(max(map(len, fixtures["table.md"].splitlines())), 64)

    def test_package(self):
        with TemporaryDirectory() as d:
            archive, exe = Path(d)/"candidate.zip", Path(d)/"texzi-app.exe"
            exe.write_bytes(b"synthetic")
            with zipfile.ZipFile(archive, "w") as z:
                z.writestr("texzi-app.exe", exe.read_bytes())
                z.writestr("build-identity.txt", "commit=" + "a"*40 +
                           "\nversion=0.7.0-dev.1\ntarget=x86_64-pc-windows-msvc\n")
            sha = perf.file_hash(archive)
            self.assertEqual(perf.candidate(archive, exe, sha)["version"], "0.7.0-dev.1")
            with self.assertRaises(ValueError):
                perf.candidate(archive, exe, "0"*64)
            for key in ("run", "attempt", "commit"):
                with self.assertRaisesRegex(ValueError, "mismatch"):
                    perf.candidate(archive, exe, sha, **{key: "wrong"})
            # Exercise the normal CLI with ten separate synthetic trials.
            args = [sys.executable, str(Path(perf.__file__)), str(archive), str(exe), sha]
            for trial in range(10):
                t = trace()
                t.update(id=str(trial), zip=sha, exe=perf.file_hash(exe))
                t["events"][2] = f"TEXZI_PERF1 change_source 804 {820 + trial}"
                path = Path(d) / f"trial-{trial}.json"
                path.write_text(json.dumps(t), encoding="utf-8")
                args.extend(["--trace", str(path)])
            args.extend(["--out", d])
            subprocess.run(args, check=True, capture_output=True)
            summary = Path(d) / "summary.json"
            original = summary.read_bytes()
            groups = json.loads(original)["groups"]
            edit = next(g for g in groups if g["metric"] == "editable")
            self.assertEqual((edit["n"], edit["p50"], edit["p95"]), (10, 324, 329))
            with (Path(d) / "samples.csv").open(encoding="utf-8") as samples:
                rows = list(csv.DictReader(samples))
                self.assertEqual(len(rows), 130)
                inactive = [r for r in rows if r["metric"] in ("scroll", "ime_source", "ime_large")]
                self.assertEqual(len(inactive), 30)
                self.assertTrue(all(r["value"] == "" for r in inactive))
            t["events"].extend(["TEXZI_PERF1 wheel 999 1500", "TEXZI_PERF1 scroll 999 1510",
                                "TEXZI_PERF1 scroll 999 1540"])
            path.write_text(json.dumps(t), encoding="utf-8")
            rejected = Path(d)/"rejected"
            self.assertNotEqual(subprocess.run(args[:-1] + [str(rejected)], capture_output=True).returncode, 0)
            groups = json.loads((rejected/"summary.json").read_text())["groups"]
            self.assertEqual(next(g for g in groups if g["metric"] == "editable")["n"], 9)
            with (rejected/"samples.csv").open(encoding="utf-8") as samples:
                bad = [r for r in csv.DictReader(samples) if r["id"] == "9"]
                self.assertEqual(len(bad), 13)
                self.assertTrue(all("timestamp" in r["reason"] and r["result"] == "failed" for r in bad))
            self.assertNotEqual(subprocess.run(args, capture_output=True).returncode, 0)
            self.assertEqual(summary.read_bytes(), original)
            exe.write_bytes(b"other")
            with self.assertRaises(ValueError):
                perf.candidate(archive, exe, sha)


if __name__ == "__main__":
    unittest.main()
