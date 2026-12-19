"""Report lookup candidates for manual review against the sibling C# tree.

A literal match establishes neither support nor parity. Consumers that use
derived tables (such as stations and sections) also need individual review.
Run with Python 3.10+ from any working directory.
"""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = ROOT.parent / "reference/OpenBVE-master/source"
APP = ROOT / "crates/openbve-app/src"
ROUTE = ROOT / "crates/openbve-formats/src/route"


def source(path):
    return path.read_text(encoding="utf-8-sig")


def rust(directory):
    return "\n".join(source(path) for path in sorted(directory.rglob("*.rs")))


def report(label, expected, candidates):
    missing = sorted(expected - candidates)
    print(f"{label}   {len(expected)} names   {len(missing)} unmatched", *missing)


def runtime_coverage(runtime):
    """Find likely hand-off gaps between a parser, the launcher and the engine."""
    # C# keys can also be consumed indirectly or use a different Rust spelling.
    # Only inspect files implementing train.xml, not tests or unrelated parsers.
    xml_dir = REFERENCE / "Plugins/Train.OpenBve/Train/XML"
    # The reference includes legacy-encoded comments. All enum identifiers
    # are ASCII. Keep undecodable bytes as separators instead of joining words.
    readers = "\n".join(p.read_bytes().decode("ascii", errors="replace")
                        for p in sorted(xml_dir.glob("*.cs")))
    readers = re.sub(r"//[^\n]*|/\*.*?\*/", "", readers, flags=re.S)
    xml_keys = set(re.findall(r"\bTrainXMLKey\.(\w+)", readers.lower(), re.I))
    xml_sections = set(re.findall(r"\bTrainXMLSection\.(\w+)", readers.lower(), re.I))
    train = ROUTE.parent / "train"
    xml = "\n".join(source(p).split("#[cfg(test)]")[0] for p in
                    (train / "train_xml.rs", train / "supervision.rs"))
    labels = set(re.findall(r'"([a-z0-9_]+)"', xml.lower()))
    report("Train XML keys", xml_keys, labels)
    report("Train XML sections", xml_sections, labels)

    fields = source(ROUTE / "settings.rs").split("pub struct Settings {")[1].split("\n}")[0]
    settings = set(re.findall(r"\bpub (\w+):", fields))
    # Count field reads through aliases too. Skip method calls and assignments.
    # A shared name on another type can still obscure a missing consumer.
    code = re.sub(r'//[^\n]*|"(?:\\.|[^"\\\n])*"', "", runtime + rust(ROUTE))
    accesses = set(re.findall(r"\.\s*(\w+)\b(?!\s*(?:\(|=[^=]))", code))
    report("Route settings without a field read", settings, accesses)

    rows = source(APP / "launcher/form/options.txt").splitlines()
    options = {line.split(";", 1)[0].lower() for line in rows
               if re.match(r"^(?!action\.)\w+\.\w+;", line)}
    consumers = "\n".join(source(p).split("#[cfg(test)]\nmod tests")[0]
                          for p in sorted(APP.rglob("*.rs"))
                          if "launcher" not in p.parts and p.name != "tests.rs")
    tokens = set(re.findall(r'"([a-z0-9_.]+)"', consumers.lower()))
    report("Launcher keys without a matching app literal", options,
           {k for k in options if k in tokens or k.split(".", 1)[1] in tokens})


def main():
    if not REFERENCE.is_dir():
        raise SystemExit("Missing sibling reference/OpenBVE-master/source")
    print("Static cross-check only. Review unmatched names and test behavior separately.")
    route = rust(ROUTE)
    keys = set(re.findall(r'"([a-zA-Z0-9_.]+)"', route.lower()))
    for path in sorted((REFERENCE / "Plugins/Route.CsvRw/Namespaces").rglob("*.Commands.cs")):
        namespace = path.stem.split(".")[0].lower()
        names = set(re.findall(r"(?m)^\s*(\w+)\s*(?=,|=|\s*\})", source(path)))
        matches = {name for name in names if name.lower() in keys
                   or f"{namespace}.{name.lower()}" in keys}
        report(namespace, names, matches)

    enum = source(ROUTE / "events.rs").split("pub enum Event {")[1].split("\n}")[0]
    variants = set(re.findall(r"(?m)^    (\w+)(?=[({, ])", enum))
    runtime = "\n".join(rust(ROOT / f"crates/openbve-{name}/src")
                        for name in ("app", "sim", "render", "audio", "plugin-host"))
    runtime_coverage(runtime)
    report("Route event references", variants, set(re.findall(r"\bEvent::(\w+)", runtime)))

    control = source(REFERENCE / "OpenBveApi/Interface/Input/Commands.CommandInfo.cs")
    names = set(re.findall(r'new CommandInfo\([^"]+"([A-Z_0-9]+)"', control))
    editor = source(APP / "launcher/form/controls/catalog.rs").split("];")[0]
    report("Control editor", names, set(re.findall(r'"([A-Z0-9_]+)"', editor)))
    inputs = source(APP / "desktop/input.rs").split("#[cfg(test)]\nmod tests")[0]
    tokens = set(re.findall(r'"([A-Z0-9_]+)"', inputs))
    if 'strip_prefix("SECURITY_")' in inputs:
        tokens.update("SECURITY_" + t for t in list(tokens) if len(t) <= 2)
    report("Desktop input", names, tokens)

    loader = source(REFERENCE / "Plugins/Train.OpenBve/Sound/SoundCfg.Bve4.cs")
    groups = set(re.findall(r"case SoundCfgSection\.(\w+)", loader.lower(), re.I))
    app_sound = source(APP / "sound.rs") + rust(APP / "sound")
    report("BVE4 audio groups", groups, set(re.findall(r"\b\w+\b", app_sound.lower())))


if __name__ == "__main__":
    main()
