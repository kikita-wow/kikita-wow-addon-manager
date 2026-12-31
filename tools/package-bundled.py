"""Import approved distribution ZIPs without rebuilding or modifying their sources.

Run sync-voice.mjs and package-voice.mjs first for Voice. Other packages
must already exist in their repositories' dist directories.
"""
import hashlib
import json
import re
import shutil
import zipfile
from pathlib import Path

manager = Path(__file__).resolve().parents[1]
catalog = json.loads((manager / "addons.json").read_text(encoding="utf-8-sig"))
manifest_path = manager / "bundled/manifest.json"
previous = json.loads(manifest_path.read_text(encoding="utf-8"))
manifest = []
for item in catalog:
    asset = item["asset"]
    destination = manager / "bundled" / asset
    if item["folder"] == "KikitaWoWVoiceInput":
        entry = next(row for row in previous if row["folder"] == item["folder"])
        if hashlib.sha256(destination.read_bytes()).hexdigest() != entry["sha256"]:
            raise RuntimeError("SHA-256 встроенного Voice не совпадает")
        manifest.append(entry)
        continue
    repo = manager.parent / item["repo"].split("/")[-1]
    source = repo / "dist" / asset
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    sums = (repo / "dist/SHA256SUMS.txt").read_text(encoding="utf-8-sig")
    if not any(line.split() == [digest, asset] for line in sums.splitlines()):
        raise RuntimeError(f"SHA-256 не совпадает: {source}")
    with zipfile.ZipFile(source) as archive:
        names = archive.namelist()
        if any(not n.startswith(item["folder"] + "/") or "\\" in n or ".." in n.split("/") for n in names):
            raise RuntimeError(f"Недопустимый путь: {source}")
        toc = archive.read(item["folder"] + "/" + item["toc"]).decode("utf-8-sig")
        if "## Interface: 30300" not in toc.splitlines():
            raise RuntimeError(f"Неверный Interface: {source}")
        version = re.search(r"^## Version:\s*(\S+)", toc, re.M)[1]
        folder = repo / item["folder"]
        if not folder.is_dir():
            folder = repo
        for name in ("Bindings.xml", "State.lua"):
            if (folder / name).is_file() and item["folder"] + "/" + name not in names:
                raise RuntimeError(f"В ZIP отсутствует {name}: {source}")
    shutil.copyfile(source, destination)
    manifest.append({"version": version, "folder": item["folder"], "asset": asset, "sha256": digest})
manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
arms = "\n".join(
    '        "{folder}" => (\n            "{version}",\n            "{sha256}",\n'
    '            include_bytes!("../bundled/{asset}"),\n        ),'.format(**row)
    for row in manifest
)
rust_path = manager / "src/bundled.rs"
rust = rust_path.read_text(encoding="utf-8-sig")
start, end = rust.index('        "KikitaWoW'), rust.index("        _ =>")
rust_path.write_text(rust[:start] + arms + "\n" + rust[end:], encoding="utf-8")
print("Проверено пакетов:", len(manifest))
