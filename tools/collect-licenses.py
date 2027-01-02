"""Collect the license texts of everything linked into the program.

Reads Cargo.lock through `cargo metadata` and the local cargo cache, offline.
Writes target/THIRD-PARTY-LICENSES.txt and lists packages that ship no license text.
Python 3.11+. Optional argument: output file.
"""
import html
import json
import re
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parents[1]
APP = "kikita-wow-addon-manager"
PLATFORM = "x86_64-pc-windows-msvc"
# Packages that publish no license file: texts copied from their repositories.
SUPPLIED = {"clipboard-win": "clipboard-win.txt", "lyon_algorithms": "lyon.txt", "lyon_extra": "lyon.txt",
            "lyon_geom": "lyon.txt", "lyon_path": "lyon.txt", "rspolib": "rspolib.txt", "taffy": "taffy.txt"}
NAMES = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense|ofl)", re.IGNORECASE)

meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--locked", "--offline",
     "--filter-platform", PLATFORM], cwd=root))
# `cargo tree` follows the enabled features; the resolve graph of metadata lists more.
tree = subprocess.check_output(
    ["cargo", "tree", "--locked", "--offline", "--package", APP, "--target", PLATFORM,
     "--edges", "normal,build", "--prefix", "none", "--format", "{p}"],
    cwd=root, encoding="utf-8")
used = {(parts[0], parts[1].lstrip("v")) for parts in map(str.split, tree.splitlines()) if len(parts) > 1}


def texts_in(folder):
    found = []
    for path in sorted(folder.iterdir()):
        if path.is_dir() and path.name.upper() == "LICENSES":
            found += sorted(p for p in path.iterdir() if p.is_file())
        elif path.is_file() and NAMES.match(path.name) and path.suffix != ".rs":
            found.append(path)
    return found


def license_files(package):
    folder = Path(package["manifest_path"]).parent
    found = texts_in(folder)
    if package.get("license_file"):
        named = (folder / package["license_file"]).resolve()
        if named.is_file() and named not in [p.resolve() for p in found]:
            found.append(named)
    # a git dependency keeps its license at the top of the checkout
    if not found and str(package.get("source")).startswith("git+"):
        for parent in folder.parents:
            if parent.parent.parent.name == "checkouts":
                return texts_in(parent)
    return found


listing, texts, missing = [], {}, []
for package in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
    if (package["name"], package["version"]) not in used:
        continue
    if package["source"] is None:
        continue  # our own crates and vendor/voice: see LICENSE
    label = f'{package["name"]} {package["version"]}'
    expression = package.get("license") or "see the license file"
    listing.append(f"{label} — {expression}")
    files = license_files(package)
    if not files and package["name"] in SUPPLIED:
        files = [root / "tools/licenses" / SUPPLIED[package["name"]]]
    if not files:
        missing.append(f'{label} — {expression} — {package.get("repository") or "no repository"}')
    for path in files:
        text = path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
        texts.setdefault(text, []).append(f"{label}: {path.name}")

out = ["Third-party licenses of Kikita WoW Addon Manager", "",
       "The program itself is GPL-3.0-or-later; Slint is used under GPL-3.0-only.",
       "The full GNU GPL version 3 text is at the end of this file.", "",
       "Packages (linked or used at build time):", *listing]
if missing:
    out += ["", "Packages published without a license text:", *missing]
for text, users in texts.items():
    out += ["", "=" * 78, *users, "=" * 78, text]
# The Rust standard library is linked in; its notices come with the toolchain.
sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], cwd=root, encoding="utf-8").strip())
notices = sysroot / "share/doc/rust/COPYRIGHT-library.html"
if notices.is_file():
    page = re.sub(r"<(style|script)\b.*?</\1>", "", notices.read_text(encoding="utf-8"), flags=re.DOTALL)
    page = html.unescape(re.sub(r"<[^>]+>", "", page))
    out += ["", "=" * 78, "Rust standard library", "=" * 78, re.sub(r"\n\s*\n\s*\n+", "\n\n", page).strip()]
else:
    missing.append(f"Rust standard library — {notices} not found")
for name in ("LICENSE", "LICENSE-MIT"):
    out += ["", "=" * 78, f"Kikita WoW Addon Manager: {name}", "=" * 78,
            (root / name).read_text(encoding="utf-8").strip()]

destination = Path(sys.argv[1]) if len(sys.argv) > 1 else root / "target/THIRD-PARTY-LICENSES.txt"
destination.parent.mkdir(parents=True, exist_ok=True)
destination.write_text("\n".join(out) + "\n", encoding="utf-8")
sys.stdout.reconfigure(encoding="utf-8")
print(f"{destination}: {len(listing)} packages, {len(texts)} texts, {len(missing)} without a text")
for line in missing:
    print("  missing:", line)
