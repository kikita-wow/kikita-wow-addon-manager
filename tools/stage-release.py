"""Stage the manager release assets after committing sources."""
import hashlib
import json
import shutil
import subprocess
import sys
import tomllib
import zipfile
from pathlib import Path

manager = Path(__file__).resolve().parents[1]
version = tomllib.loads((manager / "app/Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
stage = manager / f"target/release-staging-{version}"
stage.mkdir(exist_ok=True)
source_name = f"kikita-wow-addon-manager-{version}-corresponding-source.zip"
licenses = "THIRD-PARTY-LICENSES.txt"
subprocess.run([sys.executable, str(manager / "tools/collect-licenses.py"), str(manager / "target" / licenses)], check=True)
specs = {
    "manager": (manager, version, [
        (manager / "target/release/KikitaWoWAddonManager.exe", "KikitaWoWAddonManager.exe"),
        (manager / "target" / source_name, source_name),
        (manager / "target" / licenses, licenses),
    ]),
}
manifest = {}
for key, (repo, release_version, files) in specs.items():
    commit = subprocess.check_output(["git", "-C", str(repo), "rev-parse", "HEAD"], text=True).strip()
    dest = stage / key
    dest.mkdir(exist_ok=True)
    assets = []
    for source, name in files:
        if name == source_name:
            with zipfile.ZipFile(source) as archive:
                prefix = f"kikita-wow-addon-manager-{version}/"
                for required in ("Cargo.toml", "app/Cargo.toml", "Cargo.lock", "LICENSE", "DEPENDENCY-NOTICES.txt", "BUILD-SOURCE.txt"):
                    archive.getinfo(prefix + required)
        shutil.copyfile(source, dest / name)
        digest = hashlib.sha256((dest / name).read_bytes()).hexdigest()
        assets.append({"path": f"{key}/{name}", "sha256": digest})
    (dest / "SHA256SUMS.txt").write_text("".join(
        f'{a["sha256"]}  {Path(a["path"]).name}\n' for a in assets), encoding="utf-8")
    shutil.copyfile(repo / "RELEASE_NOTES.md", dest / "release-notes.md")
    manifest[key] = {"version": release_version, "commit": commit, "assets": assets,
                     "notes": f"{key}/release-notes.md", "checksums": f"{key}/SHA256SUMS.txt"}
(stage / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
print(stage)
