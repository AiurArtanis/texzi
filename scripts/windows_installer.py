"""Produce/verify the installer inputs from one already approved MSVC ZIP.

No signing key is read here. latest.json is a signing request, not a feed
until its detached signature is checked against the CI-pinned public key.
"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import zipfile

APP_ID = "dev.texzi.windows"
MANUAL_BUILD = "v0.7.2-build2"
ROOT_FILES = {"texzi-app.exe", "texzi.exe", "RUN.md", "LICENSE", "sbom.json",
              "SHA256SUMS.txt", "build-identity.txt"}
MANIFEST = "latest.json"
INDEX = "texzi-install.sha256"
TARGET = "x86_64-pc-windows-msvc"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def encode(obj):
    return (json.dumps(obj, sort_keys=True, separators=(",", ":")) + "\n").encode()


def safe(name):
    if name not in ROOT_FILES and not name.startswith("licenses/"):
        return False
    for part in name.split("/"):
        if (not part or not part.isascii() or not part.isprintable() or part.endswith((" ", "."))
                or part.startswith(".nsh-updater-") or re.search(r'[\\:*?"<>|]', part)
                or re.fullmatch(r"(CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|COM\d|LPT\d)",
                                part.split(".")[0].rstrip(), re.I)):
            return False
    return True


def read_candidate(archive, expected, tag):
    require((tag == MANUAL_BUILD or
             re.fullmatch(r"v(?:0|[1-9]\d{0,4})(?:\.(?:0|[1-9]\d{0,4})){2}(?:-dev\.[0-9]+)?", tag))
            and all(int(v) < 65536 for v in tag[1:].split("-")[0].split(".")), "x.y.z version required")
    require(sha(archive.read_bytes()) == expected.lower(), "wrong approved ZIP SHA-256")
    payload, seen = {}, set()
    with zipfile.ZipFile(archive) as z:
        require(len(z.infolist()) <= 8191 and
                sum(i.file_size for i in z.infolist()) <= 1023 * 1024**2, "unexpected ZIP size")
        for entry in z.infolist():
            name = entry.filename
            require(entry.orig_filename == name and name.lower() not in seen and
                    (entry.external_attr >> 16) & 0o170000 != 0o120000,
                    "ambiguous, duplicate or symlink member")
            seen.add(name.lower())
            if entry.is_dir():
                require(safe(name + "dir"), "unexpected directory")
                continue
            require(safe(name), "unexpected payload path: " + name)
            payload[name] = z.read(entry)
    require(ROOT_FILES <= payload.keys(), "missing release member")
    identity = payload["build-identity.txt"].decode("ascii").splitlines()
    for field, value in (("version", tag[1:]), ("target", TARGET)):
        require([s for s in identity if s.startswith(field + "=")] == [field + "=" + value],
                "wrong version or target")
    for exe, subsystem in (("texzi-app.exe", 2), ("texzi.exe", 3)):
        pe = payload[exe]
        off = int.from_bytes(pe[60:64], "little")
        require(pe[:2] == b"MZ" and pe[off:off+6] == b"PE\0\0\x64\x86" and
                pe[off+24:off+26] == b"\x0b\x02" and
                pe[off+92:off+94] == bytes([subsystem, 0]), "unexpected PE identity")
    rows = [APP_ID, TARGET, tag[1:]]
    rows.extend(f"{sha(data)}  {name}" for name, data in sorted(payload.items()))
    payload[INDEX] = ("\n".join(rows) + "\n").encode("ascii")
    return payload


def filenames(tag):
    stem = "texzi-" + tag + "-win-x64"
    return stem + "-setup.exe", stem + ".nsh.zip"


def metadata(tag, package):
    return encode(dict(id=APP_ID, version=tag[1:], platforms={"windows-x86_64": dict(
        url=f"https://github.com/AiurArtanis/texzi/releases/download/{tag}/{package.name}",
        size=package.stat().st_size, sha256=sha(package.read_bytes()))}))


def prepare(payload, tag, work, out):
    work.mkdir(parents=True)
    out.mkdir(parents=True)
    package = out / filenames(tag)[1]
    with zipfile.ZipFile(package, "x") as z:
        for name, data in sorted(payload.items()):
            path = work / "App" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            member = zipfile.ZipInfo("App/" + name)
            member.create_system = 0
            z.writestr(member, data, compress_type=zipfile.ZIP_DEFLATED)
    (out / MANIFEST).write_bytes(metadata(tag, package))


def public_key():
    key = os.getenv("TEXZI_NSH_PUBLIC_KEY", "").strip()
    if not key:
        return ""
    require(len(base64.b64decode(key, validate=True)) == 32, "invalid NSH public key")
    return key


def check_payload(payload, tag, out):
    setup, name = filenames(tag)
    package = out / name
    with zipfile.ZipFile(package) as z:
        require(len(z.infolist()) == len(payload), "wrong archive member count")
        for relative, data in payload.items():
            require(z.read("App/" + relative) == data, "repacked member mismatch")
    require((out / MANIFEST).read_bytes() == metadata(tag, package), "wrong NSH manifest")
    require((out / setup).is_file() and (out / setup).stat().st_size > 0, "missing installer")


def seal_inputs(payload, tag, out, zip_sha):
    check_payload(payload, tag, out)
    setup, name = filenames(tag)
    return encode(dict(tag=tag, portable=zip_sha.lower(), publicKey=public_key(),
                       files={n: sha((out / n).read_bytes()) for n in (setup, name, MANIFEST)}))


def verify_signature(public, signature, manifest, temp):
    # Equivalent to nsh_updater::verify at the locked f78eace revision.
    # Only detached public data enters this job. No code from the ZIP runs.
    raw = base64.b64decode(signature, validate=True)
    require(len(raw) == 64, "invalid NSH signature length")
    der = bytes.fromhex("302a300506032b6570032100") + base64.b64decode(public, validate=True)
    temp.mkdir()
    (temp / "public.der").write_bytes(der)
    (temp / "message").write_bytes(b"nsh-updater-manifest\0" + manifest)
    (temp / "signature").write_bytes(raw)
    subprocess.run(["openssl", "pkeyutl", "-verify", "-pubin", "-keyform", "DER",
                    "-inkey", "public.der", "-rawin", "-in", "message", "-sigfile", "signature"],
                   cwd=temp, check=True)


def release(payload, tag, out, archive, expected, ticket, signature, destination):
    # The release script marks this standalone build as a prerelease.
    require("-" not in tag or tag == MANUAL_BUILD, "unexpected preview installer")
    record = (out / "installer-inputs.json").read_bytes()
    require(sha(record) == ticket.lower(), "wrong installer approval")
    require(record == seal_inputs(payload, tag, out, expected), "unexpected build, key or asset")
    setup, package = filenames(tag)
    assets = {setup: (out / setup).read_bytes()}
    key = public_key()
    require(bool(key) == bool(signature), "a configured build needs a detached signature")
    if key:
        verify_signature(key, signature, (out / MANIFEST).read_bytes(),
                         destination.with_name("verify-signature"))
        assets.update({package: (out / package).read_bytes(),
                       MANIFEST: (out / MANIFEST).read_bytes(), MANIFEST + ".sig": signature.encode("ascii")})
    destination.mkdir()
    lines = [expected.upper() + "  " + archive.name]
    for name, data in assets.items():
        (destination / name).write_bytes(data)
        lines.append(sha(data).upper() + "  " + name)
    (destination / "SHA256SUMS.txt").write_bytes(("\n".join(lines) + "\n").encode("ascii"))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("mode", choices=["prepare", "inspect", "release"])
    for name in ("archive", "out", "work"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--approval")
    args = parser.parse_args()
    payload = read_candidate(args.archive, args.sha, args.tag)
    if args.mode == "prepare":
        prepare(payload, args.tag, args.work, args.out)
    elif args.mode == "inspect":
        record = seal_inputs(payload, args.tag, args.out, args.sha)
        with (args.out / "installer-inputs.json").open("xb") as f:
            f.write(record)
        print("installer-inputs.json SHA-256", sha(record))
    else:
        release(payload, args.tag, args.out, args.archive, args.sha, args.approval,
                os.getenv("TEXZI_NSH_SIGNATURE", "").strip(), args.work)


if __name__ == "__main__":
    main()
