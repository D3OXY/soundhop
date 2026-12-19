"""Build both apps and package only release files with their license notices."""
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
from zipfile import ZIP_DEFLATED, ZipFile

os.chdir(Path(__file__).resolve().parents[1])
dist = Path(os.environ.get("SOUNDHOP_DIST", "dist"))
output = dist / "release"


def notices(target):
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version", "1", "--locked",
        "--filter-platform", target,
    ]))
    groups = {}
    for package in metadata["packages"]:
        if not package["source"]:
            continue
        name = package["name"] + "-" + package["version"]
        directory = Path(package["manifest_path"]).parent
        files = {p.name.upper(): p for p in directory.iterdir() if p.is_file()}
        # dasp_sample ships its MIT license only at the upstream workspace root.
        # RustAudio/dasp@97c3bb9b2363c0b46ac1633858bf1054fd02a980, LICENSE-MIT
        if name == "dasp_sample-0.11.0":
            files["LICENSE-MIT"] = Path("scripts/dasp_sample-0.11.0.LICENSE")
        primary = files.get("LICENSE-MIT") or files.get("LICENSE")
        if not primary:
            raise ValueError(f"Review the license for {name} before distributing")
        parts = [primary] + [files[key] for key in (
            "COPYRIGHT", "NOTICE", "LICENSE-UNICODE", "LICENSE-THIRD-PARTY"
        ) if key in files]
        text = "\n\n".join(p.read_text().strip() for p in parts)
        groups.setdefault(text, []).append(name)
    return "\n\n".join(", ".join(names) + "\n\n" + body for body, names in groups.items())


def package(platform, target, files):
    archive = output / f"Soundhop-{platform}.zip"
    with ZipFile(archive, "w", compression=ZIP_DEFLATED) as bundle:
        for name, content in files.items():
            if os.fsencode(Path.home()) in content:
                raise ValueError(f"Local path in {name}")
            bundle.writestr(name, content)
            executable = name.endswith(("/Soundhop", ".exe"))
            bundle.getinfo(name).external_attr = (0o100755 if executable else 0o100644) << 16
        bundle.write("LICENSE")
        bundle.writestr("THIRD-PARTY.txt", notices(target))
        bundle.write(sysroot / "share/doc/rust/COPYRIGHT-library.html", "Rust-LICENSES.html")
    return f"{sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n"


if __name__ == "__main__":
    subprocess.run(["./build.sh"], check=True)
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    output.mkdir(exist_ok=True)
    mac = {"SoundhopMicrophone.pkg": (dist / "SoundhopMicrophone.pkg").read_bytes()}
    for path in ("Info.plist", "MacOS/Soundhop", "Resources/Soundhop.icns",
                 "_CodeSignature/CodeResources"):
        name = "Soundhop.app/Contents/" + path
        mac[name] = (dist / name).read_bytes()
    with ZipFile(dist / "Soundhop-Windows.zip") as windows:
        exe = windows.read("Soundhop.exe")
    checksums = package("macOS-arm64", "aarch64-apple-darwin", mac)
    checksums += package("Windows-x64", "x86_64-pc-windows-msvc", {"Soundhop.exe": exe})
    (output / "SHA256SUMS.txt").write_text(checksums)
    print(checksums)
