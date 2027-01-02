"""Offline contract tests of the collector and its format. They measure nothing."""
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import mock
import contextlib
import csv
import io
import json
import sys
import unittest

import markdown_editing_work as work
from windows_performance_fixtures import corpus

FAKE = '''
import json, os, sys
keys = int(os.environ["TEXZI_WORK_KEYS"])
base = int(os.environ.get("FAKE_US", "1000"))
rounds = [dict(round=i, text="defghij "[i % 8], handled_us=base, committed_us=base + 1,
               settled_us=base + 2 + (90_000 if i == 7 and os.environ.get("FAKE_SLOW") else 0),
               outlined_us=base + 120_000 if os.environ["TEXZI_WORK_VIEW"] == "outline" else None,
               complete_reads=0, partial_reads=1, partial_bytes=120, prepared=2,
               prepared_bytes=80, laid_out=1, laid_out_bytes=40, items=3)
          for i in range(keys - int(os.environ.get("FAKE_MISSING", "0")))]
with open(os.environ["TEXZI_WORK_OUT"], "x", encoding="utf-8", newline="\\n") as out:
    for line in [dict(schema=1, opened_us=5, caret_top=200.0, idle_items=0, idle_prepared=0,
                      rounds=len(rounds)), *rounds]:
        print(json.dumps(line), file=out)
sys.exit(int(os.environ.get("FAKE_EXIT", "0")))
'''


class Contract(unittest.TestCase):
    def setUp(self):
        self.temporary = TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.fake = self.root / "fake.py"
        self.fake.write_text(FAKE, encoding="utf-8")

    def run_fake(self, name, keys=40, sample="short.md", view="rich", **environment):
        out = self.root / name
        with (mock.patch.object(work, "command", lambda exe: [sys.executable, str(self.fake)]),
              mock.patch.dict("os.environ", {k: str(v) for k, v in environment.items()}),
              mock.patch.object(sys, "argv", [
                  "work", "run", "--exe", str(self.fake), "--out", str(out), "--samples",
                  sample, "--places", "middle", "--views", view, "--keys", str(keys)]),
              contextlib.redirect_stdout(io.StringIO())):
            return out, work.main()

    def compare(self, before, after):
        """The exit code of the command, and what it prints."""
        table, errors = io.StringIO(), io.StringIO()
        with (mock.patch.object(sys, "argv", ["work", "compare", str(before), str(after)]),
              contextlib.redirect_stdout(table), contextlib.redirect_stderr(errors)):
            return work.main(), table.getvalue(), errors.getvalue()

    def assert_unfinished(self, before, after, *reasons):
        code, table, errors = self.compare(before, after)
        self.assertEqual(code, 1)
        self.assertIn("unfinished: short.md middle rich", errors)
        rows = list(csv.reader(io.StringIO(table)))[1:]
        # No number of such a group stands among the results.
        self.assertEqual(rows, [["short.md", "middle", "rich", "unfinished", *reasons, "", ""]])

    def edit(self, folder, change):
        path = folder / "run.json"
        result = json.loads(path.read_text(encoding="utf-8"))
        change(result["groups"])
        path.write_text(json.dumps(result), encoding="utf-8")

    def test_places_are_between_letters_of_every_sample(self):
        samples = {name: data for name, data in corpus() if name.endswith(".md")}
        samples["headings.md"] = work.headings()
        self.assertEqual(set(samples),
                         {"short.md", "single.md", "table.md", "mixed.md", "headings.md"})
        for name, data in samples.items():
            places = [work.anchor(name, data, place) for place in work.PLACES]
            self.assertEqual(places, sorted(places))
            for at in places:
                self.assertTrue(data[at - 1:at + 1].isalpha(), name)
            self.assertLess(places[0], 200)
            self.assertLess(abs(places[1] - len(data) // 2), 400)
            self.assertLess(len(data) - places[2], 400)
        # The outline reads up to 256 KiB and 512 headings.
        self.assertLess(len(samples["headings.md"]), 256 * 1024)
        self.assertLess(samples["headings.md"].count(b"# Heading"), 512)

    def test_a_run_keeps_every_round_and_can_be_compared(self):
        before, code = self.run_fake("before")
        self.assertEqual(code, 0)
        result, groups = work.load(before)
        group = groups["short.md", "middle", "rich"]
        self.assertEqual((group["rounds"], group["complete"]), (40, True))
        self.assertEqual(result["samples"]["short.md"]["bytes"], 1_180_000)
        self.assertEqual(group["summary"]["settled_us"]["p95"], 1002)
        after, _ = self.run_fake("after", FAKE_US=1100)
        rows, slower, unfinished = work.compare(before, after, 1.25)
        self.assertEqual((slower, unfinished), ([], []))
        self.assertIn(("short.md", "middle", "rich", "settled_us", 1002, 1102, 1002, 1102), rows)

    def test_the_outline_is_waited_for_in_headings_only(self):
        folder, code = self.run_fake("outline", sample="headings.md", view="outline")
        self.assertEqual(code, 0)
        _, groups = work.load(folder)
        summary = groups["headings.md", "middle", "outline"]["summary"]
        self.assertEqual(summary["outlined_us"]["p95"], 121_000)
        raw = (folder / "raw" / "headings-middle-outline.ndjson").read_text(encoding="utf-8")
        for bad in (raw.replace("121000", "null", 1), raw.replace("121000", "900", 1)):
            with self.assertRaises(work.Invalid):
                work.read_rounds(bad, 40, outline=True)
        with self.assertRaises(work.Invalid):
            work.read_rounds(raw, 40)
        # No other sample has an entry to wait for.
        with contextlib.redirect_stderr(io.StringIO()):
            folder, code = self.run_fake("none", view="outline")
        self.assertEqual(code, 1)
        self.assertEqual(work.load(folder)[1], {})

    def test_one_slow_key_and_a_slower_build_are_found(self):
        before, _ = self.run_fake("before")
        slow, _ = self.run_fake("slow", FAKE_SLOW=1)
        _, groups = work.load(slow)
        values = groups["short.md", "middle", "rich"]["summary"]["settled_us"]
        self.assertEqual((values["p50"], values["max"]), (1002, 91_002))
        worse, _ = self.run_fake("worse", FAKE_US=2000)
        _, slower, unfinished = work.compare(before, worse, 1.25)
        self.assertEqual((slower, unfinished), ([("short.md", "middle", "rich")], []))

    def test_missing_rounds_and_failures_are_kept_but_never_pass(self):
        before, _ = self.run_fake("before")
        short, code = self.run_fake("short", FAKE_MISSING=1)
        self.assertEqual(code, 1)
        _, groups = work.load(short)
        self.assertFalse(groups["short.md", "middle", "rich"]["complete"])
        failed, code = self.run_fake("failed", FAKE_EXIT=3)
        self.assertEqual(code, 1)
        self.assert_unfinished(before, failed, "ok", "failed: exit code 3")
        self.assert_unfinished(failed, before, "failed: exit code 3", "ok")

    def test_only_whole_runs_of_the_same_keys_are_compared(self):
        whole, _ = self.run_fake("whole")
        again, _ = self.run_fake("again")
        short, _ = self.run_fake("short", FAKE_MISSING=1)
        shorter, _ = self.run_fake("shorter", FAKE_MISSING=1)
        self.assert_unfinished(whole, short, "ok", "39 of 40 keys")
        self.assert_unfinished(short, whole, "39 of 40 keys", "ok")
        self.assert_unfinished(short, shorter, "39 of 40 keys", "39 of 40 keys")
        # The rounds of a short run stay, for a diagnosis.
        raw = (short / "raw" / "short-middle-rich.ndjson").read_text(encoding="utf-8")
        self.assertEqual(len(work.read_rounds(raw, 40)[1]), 39)
        code, table, errors = self.compare(whole, again)
        self.assertEqual((code, errors), (0, ""))
        self.assertIn("short.md,middle,rich,settled_us,1002,1002,1002,1002", table)
        worse, _ = self.run_fake("worse", FAKE_US=2000)
        code, _, errors = self.compare(whole, worse)
        self.assertEqual((code, errors), (1, "slower: short.md middle rich\n"))
        # The other way round it is faster.
        self.assertEqual(self.compare(worse, whole)[0], 0)

    def test_a_comparison_without_groups_is_refused(self):
        with contextlib.redirect_stderr(io.StringIO()):
            before, _ = self.run_fake("before", view="outline")
            after, _ = self.run_fake("after", view="outline")
        code, table, errors = self.compare(before, after)
        self.assertEqual((code, table), (1, ""))
        self.assertIn("neither run has a group", errors)
        whole, _ = self.run_fake("whole")
        self.assertIn("the groups differ", self.compare(whole, after)[2])

    def test_a_changed_mark_does_not_make_a_run_whole(self):
        whole, _ = self.run_fake("whole")
        short, _ = self.run_fake("short", FAKE_MISSING=1)
        self.edit(short, lambda groups: groups[0].update(complete=True, measured=40))
        self.assert_unfinished(whole, short, "ok", "39 of 40 keys")
        # Nor does a changed count of the rounds, or a failure that was taken out.
        self.edit(short, lambda groups: groups[0].update(rounds=40))
        code, table, errors = self.compare(whole, short)
        self.assertEqual((code, table), (1, ""))
        self.assertIn("other summary", errors)
        failed, _ = self.run_fake("failed", FAKE_EXIT=3)
        self.edit(failed, lambda groups: groups[0].pop("failure"))
        code, table, errors = self.compare(whole, failed)
        self.assertEqual((code, table), (1, ""))
        self.assertIn("neither rounds nor a failure", errors)
        for name, mark in enumerate([False, None, "true", 1]):
            marked, _ = self.run_fake(f"marked-{name}")
            self.edit(marked, lambda groups: groups[0].update(complete=mark))
            self.assert_unfinished(whole, marked, "ok", "40 of 40 keys, but not marked complete")
            self.edit(marked, lambda groups: groups[0].pop("complete"))
            self.assert_unfinished(marked, whole, "40 of 40 keys, but not marked complete", "ok")

    def test_changed_rounds_and_other_samples_are_refused(self):
        before, _ = self.run_fake("before")
        after, _ = self.run_fake("after")
        raw = after / "raw" / "short-middle-rich.ndjson"
        good = raw.read_text(encoding="utf-8")
        raw.write_text(good.replace('"settled_us": 1002', '"settled_us": 1003', 1), encoding="utf-8",
                       newline="\n")
        with self.assertRaises(work.Invalid):
            work.compare(before, after, 1.25)
        raw.write_text(good, encoding="utf-8", newline="\n")
        work.compare(before, after, 1.25)
        path = after / "run.json"
        result = json.loads(path.read_text(encoding="utf-8"))
        result["samples"]["short.md"]["sha256"] = "0" * 64
        path.write_text(json.dumps(result), encoding="utf-8")
        with self.assertRaises(work.Invalid):
            work.compare(before, after, 1.25)

    def test_rounds_that_are_cut_off_or_out_of_order_are_refused(self):
        folder, _ = self.run_fake("one", keys=9)
        good = (folder / "raw" / "short-middle-rich.ndjson").read_text(encoding="utf-8")
        work.read_rounds(good, 9)
        lines = good.splitlines(keepends=True)
        for bad in [
            good[:-1], "", lines[0], "".join(lines[:-1]), "".join([lines[0], *lines[2:], lines[1]]),
            good.replace('"round": 3', '"round": 4'), good.replace('"text": "d"', '"text": "x"', 1),
            good.replace('"handled_us": 1000', '"handled_us": 9000', 1),
            good.replace('"laid_out": 1', '"laid_out": -1', 1), good.replace(', "items": 3', "", 1),
            good.replace('"items": 3', '"items": 3.5', 1),
            good.replace('"idle_items": 0, ', "", 1), good.replace('"schema": 1', '"schema": 2'),
        ]:
            self.assertNotEqual(bad, good)
            with self.assertRaises(work.Invalid):
                work.read_rounds(bad, 9)
        with self.assertRaises(work.Invalid):
            work.read_rounds(good, 8)


if __name__ == "__main__":
    unittest.main()
