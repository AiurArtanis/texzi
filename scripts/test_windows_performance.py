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
    return dict(schema=2, id="one", os="10.0", device="lab-a", cpu="test", processors=8,
                zip="A"*64, exe="B"*64, frequency=1000, launch=500, window=560, readable=620,
                provider=650, source=800, sourceSaved=1150, plain=1200, plainSaved=1350, dpi=120, hz=60, mode="rich",
                markdown=perf.digest(perf.MARKDOWN), large=perf.digest(perf.LARGE_ROW * 163840),
                result="passed", phase="exit", events=[
                    "TEXZI_PERF1 body 0 600", "TEXZI_PERF1 change 804 804", "TEXZI_PERF1 change_source 804 820",
                    "TEXZI_PERF1 change 1204 1204", "TEXZI_PERF1 change_large 1204 1230", "TEXZI_PERF1 wheel 0 1400",
                    "TEXZI_PERF1 scroll 0 1410", "TEXZI_PERF1 scroll 0 1426",
                    "TEXZI_PERF1 scroll 0 1442"])


def report(t):
    data = list(perf.rows(t, dict(zip="A"*64, exe="B"*64)))
    return {row["metric"]: row for row in perf.summarize(data)}


class Contract(unittest.TestCase):
    def test_delay_and_slow_frame(self):
        t = trace()
        baseline = report(t)
        t.update(readable=720, provider=755)
        t["events"][0] = "TEXZI_PERF1 body 0 700"
        t["events"][-1] = "TEXZI_PERF1 scroll 0 1526"
        changed = report(t)
        self.assertEqual(baseline["window"]["p95"], changed["window"]["p95"])
        for key in ("body", "readable"):
            self.assertEqual(changed[key]["p95"] - baseline[key]["p95"], 100)
        self.assertEqual(changed["provider"]["p95"], 255)
        self.assertEqual(changed["editable"]["p95"], 320)
        self.assertEqual(baseline["scroll"]["p95"], 16)
        self.assertEqual(changed["scroll"]["p95"], 100)
        self.assertEqual(changed["change_source"]["p95"], 16)
        self.assertEqual(changed["change_large"]["p95"], 26)
        self.assertIsNone(changed["ime_source"]["p95"])

    def test_no_placeholder_save_or_idle_gap(self):
        t = trace()
        t.pop("provider")
        t["events"][0:3] = ["TEXZI_PERF1 change 804 804", "TEXZI_PERF1 superseded 804 815"]
        t["events"].extend(["TEXZI_PERF1 wheel 0 5000", "TEXZI_PERF1 scroll 0 5010"])
        result = report(t)
        self.assertIsNone(result["editable"]["p95"])
        self.assertIsNone(result["body"]["p50"])
        self.assertIsNone(result["change_source"]["p99"])
        self.assertIsNone(result["scroll"]["max"])
        self.assertEqual(result["window"]["skipped"], 1)
        t = trace()
        t["events"].extend(["TEXZI_PERF1 wheel 0 5000", "TEXZI_PERF1 scroll 0 5010"])
        self.assertEqual(report(t)["scroll"]["max"], 16)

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
                self.assertEqual(len(list(csv.DictReader(samples))), 120)
            self.assertNotEqual(subprocess.run(args, capture_output=True).returncode, 0)
            self.assertEqual(summary.read_bytes(), original)
            exe.write_bytes(b"other")
            with self.assertRaises(ValueError):
                perf.candidate(archive, exe, sha)


if __name__ == "__main__":
    unittest.main()
