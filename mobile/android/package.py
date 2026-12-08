"""Assemble an offline debug APK from two Cargo Android builds and the official NSH AAR."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import zipfile

src = Path(__file__).resolve().parent
parser = argparse.ArgumentParser()
for flag in ("jdk", "android-jar", "build-tools", "nsh", "aar", "cargo-target", "out"):
    parser.add_argument("--" + flag, type=Path, required=True)
args = parser.parse_args()
out = args.out.resolve()
out.mkdir(parents=True, exist_ok=True)
env = dict(os.environ, JAVA_HOME=str(args.jdk))
exe = ".exe" if os.name == "nt" else ""
jbin = args.jdk / "bin"
def run(*argv):
    subprocess.run([str(a) for a in argv], check=True, env=env)
def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()

classes = out / "java"
dex = out / "dex"
assets = out / "assets" / "nsh"
for folder in (classes,dex,assets):
    folder.mkdir(parents=True,exist_ok=True)
android = args.android_jar
tool = args.build_tools
with zipfile.ZipFile(args.aar) as aar:
    host = out / "nsh.jar"
    host.write_bytes(aar.read("classes.jar"))
    run(args.nsh,"build",src/"ui","--release","-o",assets)
    run(jbin/("javac"+exe),"-encoding","UTF-8","--release","8","-classpath",
        os.pathsep.join(map(str,(android,host))),"-d",classes,*sorted((src/"java").rglob("*.java")))
    local = out / "app.jar"
    run(jbin/("jar"+exe),"cf",local,"-C",classes,".")
    run(jbin/("java"+exe),"-cp",tool/"lib/d8.jar","com.android.tools.r8.D8","--release","--min-api","26",
        "--lib",android,"--output",dex,local,host)
    pkg = out / "base.apk"
    run(tool/("aapt2"+exe),"link","--manifest",src/"AndroidManifest.xml","--min-sdk-version","26",
        "--target-sdk-version","34","-I",android,"-A",out/"assets","-o",pkg)
    with zipfile.ZipFile(pkg,"a") as apk:
        for path in sorted(dex.glob("classes*.dex")):
            apk.write(path,path.name)
        for abi, target in (("arm64-v8a","aarch64-linux-android"),("x86_64","x86_64-linux-android")):
            filename="libtexzi_mobile_document.so"
            apk.write(args.cargo_target/target/"release"/filename, f"lib/{abi}/{filename}")
            apk.writestr(f"lib/{abi}/libnsh.so",aar.read(f"jni/{abi}/libnsh.so"))

aligned=out/"aligned.apk"
run(tool/("zipalign"+exe),"-f","-P","16","4",pkg,aligned)
key=out/"mobile-lab.p12"
if not key.exists():
    run(jbin/("keytool"+exe),"-genkeypair","-storetype","PKCS12","-keystore",key,"-alias","texzi-lab",
        "-storepass","android","-keypass","android","-keyalg","RSA","-keysize","3072",
        "-validity","365","-dname","CN=Texzi Mobile Lab")
result=out/"texzi-mobile-lab.apk"
signer=(jbin/("java"+exe),"-jar",tool/"lib/apksigner.jar")
run(*signer,"sign","--ks",key,"--ks-pass","pass:android","--out",result,aligned)
run(*signer,"verify","--verbose","--print-certs",result)
print(json.dumps(dict(apk=str(result),sha256=sha(result),size=result.stat().st_size,aarSHA256=sha(args.aar))))
