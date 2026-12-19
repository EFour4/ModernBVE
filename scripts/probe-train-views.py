"""Compare equivalent cab and exterior inputs on the same ModernBVE executable."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
TRAIN = ROOT / "crates/openbve-parity/tests/fixtures/train/train.dat"
ROUTE = ROOT / "crates/openbve-app/demo/route.csv"
BODY = "CreateMeshBuilder\nCube,1.2,1.6,10\nTranslate,0,2.2,0\nSetColor,200,30,15\n"
PANEL = "CreateMeshBuilder\nCube,1,.2,.1\nTranslate,0,1.22,10.45\nSetColor,50,20,230\n"
ANIMATION = "[Object]\nStates=console.csv\n"
INCLUDE = ("<openBVE><PanelAnimated><Include><FileName>console.animated</FileName>"
           "</Include></PanelAnimated></openBVE>")
EXTERIOR = "[Exterior]\n" + "".join(f"{i} = body.csv\n" for i in range(5))
TRAIN_XML = ("<openBVE><Train>" + "".join(
    f"<Car><Length>21</Length><MotorCar>{motor}</MotorCar></Car>"
    for motor in ("false", "true", "false", "true", "false")
) + "</Train></openBVE>")


def capture(exe, output, label, view, files):
    folder = output / label
    folder.mkdir()
    shutil.copyfile(TRAIN, folder / "train.dat")
    for name, text in files.items():
        (folder / name).write_text(text, encoding="utf-8")
    frame = output / f"{label}.png"
    args = [exe, f"/route={ROUTE}", f"/train={folder}", "--backend", "dx12",
            "--rt", "off", "--graphics", "classic", "--no-plugins", "--console",
            "--capture-size", "960", "540", "--headless-frames", "5",
            "--preview", view, "--dump-frame", frame]
    with (output / f"{label}.log").open("wb") as log:
        subprocess.run(args, cwd=exe.parent, stdin=subprocess.DEVNULL, stdout=log,
                       stderr=subprocess.STDOUT, timeout=120, check=True,
                       creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    data = frame.read_bytes()
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        raise ValueError(f"Invalid frame {frame}")
    digest = hashlib.sha256(data).hexdigest()
    print(label, digest[:16], flush=True)
    return digest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=ROOT / "target/release/ModernBVE.exe")
    parser.add_argument("--strict", action="store_true")
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    target = ROOT / "target/runtime"
    target.mkdir(parents=True, exist_ok=True)
    output = Path(tempfile.mkdtemp(prefix="view-audit-", dir=target))
    print(output, flush=True)

    # Plugin.cs:531-562 and PanelAnimatedXmlParser.cs:138-156.
    def cab(name, **files):
        return capture(exe, output, name, "hud", {"console.csv": PANEL, **files})

    empty = cab("no-panel")
    direct = cab("direct", **{"panel.animated": ANIMATION})
    if empty == direct or direct != cab("repeat", **{"panel.animated": ANIMATION}):
        raise RuntimeError("Cab controls indistinguishable or unstable")
    results = {}
    for xml in ("panel.xml", "panel.animated.xml"):
        included = cab(xml, **{xml: INCLUDE, "console.animated": ANIMATION})
        results[xml] = included == direct
        if included == empty:
            print(xml, "identical to no-panel control")

    # Plugin.cs:307-326. A valid train.xml preempts extensions.cfg.
    def outside(name, files):
        return capture(exe, output, name, "exterior", {"body.csv": BODY, **files})

    xml_only = outside("xml-only", {"train.xml": TRAIN_XML})
    ext_only = outside("extensions-only", {"extensions.cfg": EXTERIOR})
    if xml_only == ext_only:
        raise RuntimeError("Exterior controls indistinguishable")
    both = outside("both", {"train.xml": TRAIN_XML, "extensions.cfg": EXTERIOR})
    results["train.xml precedence"] = both == xml_only
    if both == ext_only:
        print("combined exterior identical to extensions-only control")
    for name, matched in results.items():
        print("MATCH" if matched else "DIFF", name)
    return int(args.strict and not all(results.values()))


if __name__ == "__main__":
    raise SystemExit(main())
