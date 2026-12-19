"""Offline synthetic input tests. No real signing or installer execution."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import windows_installer as pkg


def pe(subsystem):
    header = bytearray(300)
    header[:2] = b"MZ"
    header[60] = 128
    header[128:134] = b"PE\0\0\x64\x86"
    header[152:154] = b"\x0b\x02"
    header[220] = subsystem
    return bytes(header)


class InstallerTest(unittest.TestCase):
    def setUp(self):
        isolated = tempfile.TemporaryDirectory()
        self.addCleanup(isolated.cleanup)
        self.root = Path(isolated.name)
        self.archive = self.root / "texzi-123abcd-win-x64.zip"
        self.out = self.root / "out"
        self.tag = "v0.7.0"
        with zipfile.ZipFile(self.archive, "x") as z:
            for name in ("RUN.md", "LICENSE", "licenses/foo/NOTICE", "SHA256SUMS.txt", "sbom.json"):
                z.writestr(name, name.encode())
            z.writestr("build-identity.txt", f"version=0.7.0\r\ntarget={pkg.TARGET}\r\n")
            z.writestr("texzi-app.exe", pe(2))
            z.writestr("texzi.exe", pe(3))
        self.sha = pkg.sha(self.archive.read_bytes())
        self.payload = pkg.read_candidate(self.archive, self.sha, self.tag)
        pkg.prepare(self.payload, self.tag, self.root / "source", self.out)
        self.setup, self.package = pkg.filenames(self.tag)
        (self.out / self.setup).write_bytes(b"synthetic setup marker")
        blank = patch.dict(os.environ, {"TEXZI_NSH_PUBLIC_KEY": ""})
        blank.start()
        self.addCleanup(blank.stop)
        record = pkg.seal_inputs(self.payload, self.tag, self.out, self.sha)
        (self.out / "installer-inputs.json").write_bytes(record)
        self.approval = pkg.sha(record)
        self.dest = self.root / "released"

    def publish_set(self, sig=""):
        pkg.release(self.payload, self.tag, self.out, self.archive, self.sha,
                    self.approval, sig, self.dest)

    def test_installer_without_key_never_publishes_an_unsigned_feed(self):
        self.publish_set()
        self.assertEqual({x.name for x in self.dest.iterdir()}, {self.setup, "SHA256SUMS.txt"})
        checksums = (self.dest / "SHA256SUMS.txt").read_text().splitlines()
        self.assertEqual(checksums[0], f"{self.sha.upper()}  {self.archive.name}")
        self.assertEqual(checksums[1], f"{pkg.sha((self.out / self.setup).read_bytes()).upper()}  {self.setup}")

    def test_version_pinned_and_zip_bytes_shared(self):
        signed_input = json.loads((self.out / pkg.MANIFEST).read_bytes())
        entry = signed_input["platforms"]["windows-x86_64"]
        self.assertEqual(entry["url"], "https://github.com/AiurArtanis/texzi/releases/download/v0.7.0/texzi-v0.7.0-win-x64.nsh.zip")
        self.assertEqual(entry["sha256"], pkg.sha((self.out / self.package).read_bytes()))
        with zipfile.ZipFile(self.archive) as z:
            self.assertNotIn(pkg.INDEX, z.namelist())
            for member in z.namelist():
                self.assertEqual(z.read(member), (self.root / "source" / "App" / member).read_bytes())
        with self.assertRaises(ValueError):
            pkg.read_candidate(self.archive, self.sha, "v0.7.1")

    def test_installer_inventory_has_exact_portable_file_set_and_hashes(self):
        rows = self.payload[pkg.INDEX].decode("ascii").splitlines()
        self.assertEqual(rows[:3], [pkg.APP_ID, pkg.TARGET, "0.7.0"])
        with zipfile.ZipFile(self.archive) as z:
            self.assertEqual(rows[3:], [f"{pkg.sha(z.read(n))}  {n}" for n in sorted(z.namelist())])

    def test_wrong_or_extra_paths(self):
        for name in ("licenses/../file", "licenses/LPT1.txt", "licenses/CON", "C:/app",
                     "licenses/a.", "licenses/file:stream", "licenses//empty", "licenses/a\\b", "memo.md"):
            self.assertFalse(pkg.safe(name), name)
        with zipfile.ZipFile(self.archive, "a") as z:
            z.writestr("LICENSES/foo/notice", "duplicate")
        with self.assertRaises(ValueError):
            pkg.read_candidate(self.archive, pkg.sha(self.archive.read_bytes()), self.tag)

    def test_bad_approval_key_or_replaced_bytes(self):
        with self.assertRaises(ValueError):
            self.publish_set("untrusted")
        with patch.dict(os.environ, {"TEXZI_NSH_PUBLIC_KEY": "not-base64"}):
            with self.assertRaises(ValueError):
                self.publish_set()
        for name in ("installer-inputs.json", self.setup, pkg.MANIFEST):
            old = (self.out / name).read_bytes()
            (self.out / name).write_bytes(old + b"x")
            with self.assertRaises(ValueError):
                self.publish_set()
            (self.out / name).write_bytes(old)
        with zipfile.ZipFile(self.out / self.package, "a") as z:
            z.writestr("App/extra", b"extra")
        with self.assertRaises(ValueError):
            self.publish_set()
        self.assertFalse(self.dest.exists())


if __name__ == "__main__":
    unittest.main()
