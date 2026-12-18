"""Complement generate_fixtures.py with deterministic, equal-byte editing cases."""
import argparse
import hashlib
import json
from pathlib import Path


def corpus():
    yield "blank.txt", b""
    paragraph = ("中文 English 😀 | 0123456789 " + "x" * 24 + "\n\n").encode()
    many = paragraph * 20_000
    yield "short.md", many
    yield "single.md", many.replace(b"\n", b" ")
    yield "plain.txt", many
    header = b"| name | payload |\n| --- | --- |\n"
    row = "| 00000 | 中文 **bold** 00 |\n".encode()
    width, extra = divmod(len(many) - len(header) - 20_000 * len(row), 20_000)
    yield "table.md", header + b"".join(
        f"| {i:05d} | 中文 **bold** {i % 100:02d} ".encode() +
        b"x" * (width + (i < extra)) + b"|\n" for i in range(20_000))
    yield "mixed.md", ("# 标题\n\n- **甲** \x60b\x60\n  - [c](#d)\n\n"
                       "> quote\n\n~~~rs\nlet a = 1;\n~~~\n\n" * 2048).encode()


def generate(root):
    root.mkdir(parents=True, exist_ok=False)
    files = {}
    for name, content in corpus():
        (root / name).write_bytes(content)
        anchors = []
        if content:
            for start in (0, len(content) // 2, len(content) - 1):
                while content[start] & 0xC0 == 0x80:
                    start -= 1
                anchors.append(start)
        files[name] = dict(bytes=len(content), sha256=hashlib.sha256(content).hexdigest(),
                           utf8_offsets=anchors)
    (root / "manifest.json").write_text(json.dumps(
        dict(schema=1, files=files), indent=2), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("new_directory", type=Path)
    generate(parser.parse_args().new_directory)
