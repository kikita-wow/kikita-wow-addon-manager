"""Rebuild bundled packages from the adjacent, checked ecosystem repositories."""
import hashlib
import json
import re
import shutil
import tomllib
import zipfile
from pathlib import Path

manager = Path(__file__).resolve().parents[1]
repos = manager.parent
catalog = json.loads((manager / "addons.json").read_text(encoding="utf-8-sig"))
manifest = []
for item in catalog:
    repo = repos / item["repo"].split("/")[-1]
    output = manager / "bundled" / item["asset"]
    if item["kind"] == "voice":
        executable = repo / "target/release/KikitaWoWVoice.exe"
        if not executable.is_file():
            raise SystemExit("Build Voice with cargo build --release --locked first")
        shutil.copyfile(executable, output)
        version = tomllib.loads((repo / "Cargo.toml").read_text(encoding="utf-8-sig"))["package"]["version"]
    else:
        source = repo / item["folder"]
        if not source.is_dir():
            source = repo
        toc = (source / item["toc"]).read_text(encoding="utf-8-sig")
        version = re.search(r"^## Version:\s*(\S+)", toc, re.M)[1]
        files = {source / item["toc"]}
        for line in toc.splitlines():
            line = line.strip()
            if line and not line.startswith("#"):
                files.add(source / line.replace("\\", "/"))
        for directory in ("Lib", "Media"):
            files.update(p for p in (source / directory).rglob("*") if p.is_file())
        with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for file in sorted(files):
                entry = zipfile.ZipInfo(item["folder"] + "/" + file.relative_to(source).as_posix())
                entry.external_attr = 0o100644 << 16
                entry.compress_type = zipfile.ZIP_DEFLATED
                archive.writestr(entry, file.read_bytes())
            license_entry = zipfile.ZipInfo(item["folder"] + "/LICENSE")
            license_entry.external_attr = 0o100644 << 16
            license_entry.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(license_entry, (repo / "LICENSE").read_bytes())
        dist = repo / "dist"
        dist.mkdir(exist_ok=True)
        shutil.copyfile(output, dist / item["asset"])
    manifest.append({"version": version, "folder": item["folder"], "asset": item["asset"],
                     "sha256": hashlib.sha256(output.read_bytes()).hexdigest()})
(manager / "bundled/manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
arms = "\n".join('        "{folder}" => (\n            "{version}",\n            "{sha256}",\n'
                 '            include_bytes!("../bundled/{asset}"),\n        ),'.format(**row) for row in manifest)
rust = (manager / "src/bundled.rs").read_text(encoding="utf-8-sig")
start = rust.index('        "KikitaWoW')
end = rust.index('        _ =>')
(manager / "src/bundled.rs").write_text((rust[:start] + arms + "\n" + rust[end:]).rstrip() + "\n", encoding="utf-8")
print("Rebuilt", len(manifest), "bundled packages and SHA-256 manifest")
