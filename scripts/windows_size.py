"""Measure linked motion payloads and ZIP contents without executing either PE."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import zipfile


def inspect_pe(data):
    start = struct.unpack_from("<I", data, 60)[0]
    if data[start:start+4] != b"PE\0\0":
        raise ValueError("expected PE")
    count = struct.unpack_from("<H", data, start + 6)[0]
    offset = start + 24 + struct.unpack_from("<H", data, start + 20)[0]
    sections = {}
    for i in range(count):
        name, _, _, size, pos = struct.unpack_from("<8sIIII", data, offset + i * 40)
        name = name.rstrip(b"\0").decode("ascii")
        sections[name] = size
        if name == ".rdata":
            ro = data[pos:pos+size]
    return sections, ro


def motion(ro):
    root = Path(__file__).resolve().parents[1] / "crates/texzi-app/assets/origami-icons/motion"
    result = {}
    seen = set()
    for table in ("index", "editions"):
        names = re.findall(r'include_str!\("([^"]+\.frames)"\)', (root / (table + ".rs")).read_text())
        copies = {}
        extra = size = 0
        for name in names:
            frame = (root / name).read_bytes()
            if frame in seen:
                continue
            seen.add(frame)
            n = ro.count(frame)
            copies[n] = copies.get(n, 0) + 1
            size += len(frame) * n
            extra += len(frame) * max(n - 1, 0)
        result[table] = dict(entries=len(names), unique_payloads_by_copies=copies,
                             bytes_found=size, repeated_bytes=extra)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--compression-ms", type=int)
    args = parser.parse_args()
    report = {}
    if args.candidate.suffix.lower() == ".zip":
        with zipfile.ZipFile(args.candidate) as archive:
            report["zip"] = args.candidate.stat().st_size
            report["compression_ms"] = args.compression_ms
            report["entries"] = len(archive.infolist())
            report["identity"] = archive.read("build-identity.txt").decode("ascii").splitlines()
            for name in ("texzi-app.exe", "texzi.exe", "licenses/", "other"):
                items = [i for i in archive.infolist() if (
                    "licenses/" if i.filename.startswith("licenses/") else
                    i.filename if i.filename in ("texzi-app.exe", "texzi.exe") else "other"
                ) == name]
                report[name] = [sum(i.file_size for i in items), sum(i.compress_size for i in items)]
            gui = archive.read("texzi-app.exe")
            report["cli_sections"], _ = inspect_pe(archive.read("texzi.exe"))
    else:
        gui = args.candidate.read_bytes()
    report["gui_bytes"] = len(gui)
    report["gui_sha256"] = hashlib.sha256(gui).hexdigest()
    report["gui_sections"], ro = inspect_pe(gui)
    report["motion"] = motion(ro)
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    main()
