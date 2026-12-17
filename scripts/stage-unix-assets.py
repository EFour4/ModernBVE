"""Stage only the public UI resources and license notices for a native build."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parent.parent
REFERENCE = Path(os.environ.get("OPENBVE_REFERENCE", ROOT.parent / "reference/OpenBVE-master"))


def cargo_notices(directory):
    version = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    host = next(line.split()[1] for line in version.splitlines() if line.startswith("host:"))
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host],
        cwd=ROOT,
    ))
    with (directory / "Rust.txt").open("w", encoding="utf-8") as text:
        text.write("Rust dependencies and source downloads\n")
        text.write("Symphonia (c) The Project Symphonia Developers. Unmodified MPL-2.0 sources "
                   "at the URLs below. License at https://mozilla.org/MPL/2.0/\n")
        for package in metadata["packages"]:
            if not package["source"]:
                continue
            name, version = package["name"], package["version"]
            text.write(f"{name}-{version}   {package['license']}   "
                       f"https://crates.io/api/v1/crates/{name}/{version}/download\n")
            source = Path(package["manifest_path"]).parent
            for path in source.iterdir():
                if path.name.upper().startswith(("COPYING", "LICENCE", "LICENSE", "NOTICE")):
                    if path.is_file() and not path.is_symlink():
                        out = directory / "rust" / f"{name}-{version}"
                        out.mkdir(parents=True, exist_ok=True)
                        shutil.copyfile(path, out / path.name)


def stage(destination):
    assets = destination / "assets"
    assets.mkdir(parents=True)
    source = REFERENCE / "assets"
    for group in ("Languages", "In-game", "Controls", "Menu", "Compatibility"):
        allowed = {".xlf", ".png", ".cfg", ".controls", ".wav"}
        if group == "Compatibility":
            allowed.update({".csv", ".b3d", ".xml", ".bmp", ".dat", ".txt"})
        for path in (source / group).rglob("*"):
            if path.suffix.lower() not in allowed:
                continue
            if path.is_file() and not path.is_symlink():
                out = assets / path.relative_to(source)
                out.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, out)
    for required in ("Languages/en-US.xlf", "Languages/zh-HK.xlf", "Languages/ja-JP.xlf",
                     "Controls/Default.controls", "In-game/Default/interface.cfg", "Menu/icon_folder.png",
                     "Compatibility/Signals/Japanese.xml", "Compatibility/Signals/Japanese/signal_post.csv",
                     "Compatibility/Signals/Graphics/light_red.png"):
        if not (assets / required).is_file():
            raise SystemExit(f"OpenBVE UI file missing: {source / required}")
    shutil.copyfile(ROOT / "crates/openbve-app/branding/ModernBVE-128.png", assets / "ModernBVE-128.png")
    shutil.copyfile(ROOT / "crates/openbve-app/branding/ModernBVE.png", assets / "ModernBVE.png")
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    (destination / "README.md").write_text(
        readme.replace("crates/openbve-app/branding/", "assets/"), encoding="utf-8"
    )
    for name in ("LICENSE", "LICENSE-OpenBVE-BSD", "LICENSE-Studio-MIT", "LICENSE-Fidelity-MIT",
                 "CHANGELOG.md", "RELEASE_NOTES.md"):
        shutil.copyfile(ROOT / name, destination / name)
    notices = destination / "licenses"
    notices.mkdir()
    cargo_notices(notices)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: stage-unix-assets.py DESTINATION")
    stage(Path(sys.argv[1]))
