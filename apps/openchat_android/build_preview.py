"""Package the Rust client with platform SDK tools. No Flutter, Gradle or app-store signing."""
import argparse
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
from zipfile import ZipFile, ZIP_DEFLATED

HERE = Path(__file__).resolve().parent
ABIS = ("arm64-v8a", "armeabi-v7a", "x86_64")


def run(*args):
    subprocess.run([str(a) for a in args], check=True)


def verify_payload(apk, abis, notices):
    machines = {"armeabi-v7a": (1, 40), "arm64-v8a": (2, 183), "x86_64": (2, 62)}
    with ZipFile(apk) as pkg:
        expected = {f"lib/{abi}/libweiyi_ffi.so" for abi in abis}
        if {n for n in pkg.namelist() if n.endswith(".so")} != expected:
            raise ValueError("Incorrect native library set")
        if pkg.read("assets/THIRD_PARTY_NOTICES.txt") != notices.read_bytes():
            raise ValueError("Third-party notices differ from source")
        for abi in abis:
            info = pkg.getinfo(f"lib/{abi}/libweiyi_ffi.so")
            data = pkg.read(info)
            cls, machine = machines[abi]
            if (data[:6] != b"\x7fELF" + bytes([cls, 1]) or struct.unpack_from("<H", data, 18)[0] != machine
                    or info.compress_type != ZIP_DEFLATED):
                raise ValueError(f"Wrong format, architecture or compression for {abi}")
            wide = cls == 2
            offset, = struct.unpack_from("<Q" if wide else "<I", data, 32 if wide else 28)
            stride, count = struct.unpack_from("<HH", data, 54 if wide else 42)
            fmt = "<IIQQQQQQ" if wide else "<IIIIIIII"
            if stride < struct.calcsize(fmt) or not count:
                raise ValueError(f"Invalid ELF program header: {abi}")
            headers = [struct.unpack_from(fmt, data, offset + i * stride) for i in range(count)]
            loads = [header[-1] for header in headers if header[0] == 1]
            if not loads or min(loads) < 16384:
                raise ValueError(f"Incompatible ELF LOAD alignment: {abi} {loads}")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--jni", type=Path, required=True, help="cargo ndk -o output directory")
    p.add_argument("--strip", type=Path, required=True, help="NDK llvm-strip executable")
    p.add_argument("--debug-keystore", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--abi", choices=("universal", *ABIS), default="universal")
    args = p.parse_args()
    if not args.debug_keystore.is_file():
        p.error("Supply an existing Android debug keystore; no replacement key will be generated")
    sdk = Path(os.environ["ANDROID_HOME"])
    bt = sdk / "build-tools" / os.getenv("OPENCHAT_BUILD_TOOLS", "36.0.0")
    platform = sdk / "platforms" / "android-36" / "android.jar"
    jdk = Path(os.environ["JAVA_HOME"]) / "bin"
    win = os.name == "nt"
    exe, bat = (".exe", ".bat") if win else ("", "")
    src = HERE / "src" / "main"
    if not (src/"assets"/"THIRD_PARTY_NOTICES.txt").is_file():
        p.error("Missing third-party notices for this source distribution")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        t = Path(temp)
        for d in ("classes", "generated", "dex"):
            (t/d).mkdir()
        run(bt/("aapt2"+exe), "compile", "--dir", src/"res", "-o", t/"res.zip")
        run(bt/("aapt2"+exe), "link", "-I", platform, "--manifest", src/"AndroidManifest.xml",
            "--java", t/"generated", "-A", src/"assets", "-o", t/"base.apk", t/"res.zip")
        java = [*sorted((src/"java").rglob("*.java")), *sorted((t/"generated").rglob("*.java"))]
        run(jdk/("javac"+exe), "-encoding", "UTF-8", "--release", "8",
            "-classpath", platform, "-d", t/"classes", *java)
        run(jdk/("jar"+exe), "cf", t/"classes.jar", "-C", t/"classes", ".")
        run(bt/("d8"+bat), "--release", "--min-api", "26", "--lib", platform,
            "--output", t/"dex", t/"classes.jar")
        with ZipFile(t/"base.apk", "a", compression=ZIP_DEFLATED, compresslevel=9) as pkg:
            pkg.write(t/"dex"/"classes.dex", "classes.dex")
            for abi in ABIS if args.abi == "universal" else (args.abi,):
                so = args.jni/abi/"libweiyi_ffi.so"
                run(args.strip, "--strip-unneeded", "-o", t/"client.so", so)
                pkg.write(t/"client.so", f"lib/{abi}/libweiyi_ffi.so")
        run(bt/("zipalign"+exe), "-P", "16", "-f", "4", t/"base.apk", t/"aligned.apk")
        run(bt/("apksigner"+bat), "sign", "--ks", args.debug_keystore,
            "--ks-key-alias", "androiddebugkey", "--ks-pass", "pass:android",
            "--key-pass", "pass:android", "--out", t/"preview.apk", t/"aligned.apk")
        run(bt/("apksigner"+bat), "verify", "--verbose", t/"preview.apk")
        run(bt/("zipalign"+exe), "-c", "-P", "16", "4", t/"preview.apk")
        verify_payload(t/"preview.apk", ABIS if args.abi == "universal" else (args.abi,),
                       src/"assets"/"THIRD_PARTY_NOTICES.txt")
        shutil.copyfile(t/"preview.apk", args.out)
        print(f"{args.out.name}: {args.out.stat().st_size} bytes ({args.abi})")


if __name__ == "__main__":
    main()
