"""Prepare the folder that `owner build` signs: the program file and products.json.

Usage: make-catalog.py <tag> <exe> <output folder>. Python 3.11+.
The tag must match the version of app/Cargo.toml. Versions that must not be used any
more are listed in tools/revoked.json: [{"version": "...", "reason": {"ru": "...", "en": "..."}}].
"""
import json
import re
import shutil
import sys
import time
import tomllib
from pathlib import Path

root = Path(__file__).resolve().parents[1]
tag, exe, out = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
package = tomllib.loads((root / "app/Cargo.toml").read_text(encoding="utf-8"))["package"]
name, version = package["name"], package["version"]
if tag != f"v{version}":
    sys.exit(f"Tag {tag} does not match version {version}")
sources = json.loads((root / "crates/net/data/sources.json").read_text(encoding="utf-8"))
if not sources["keys"] or not sources["catalog"]:
    sys.exit("sources.json has no public key or catalog address")


def bullets(heading):
    text = (root / "RELEASE_NOTES.md").read_text(encoding="utf-8")
    found = re.search(rf"^## {re.escape(heading)}\n(.*?)(?=^## |\Z)", text, re.MULTILINE | re.DOTALL)
    lines = re.findall(r"^- (.+)$", found.group(1), re.MULTILINE) if found else []
    if not lines:
        sys.exit(f"RELEASE_NOTES.md has no list under “{heading}”")
    return "\n".join(lines)


out.mkdir(parents=True, exist_ok=True)
shutil.copyfile(exe, out / exe.name)
product = {
    "kind": "program", "id": name, "version": version, "platform": "windows-x86_64",
    "url": f'{sources["repository"]}/releases/download/{tag}/{exe.name}', "file": exe.name,
    "notes": {"ru": bullets("Что нового"), "en": bullets("What's new")},
    "revoked": json.loads((root / "tools/revoked.json").read_text(encoding="utf-8")),
}
# Minutes since 1970: always grows and stays below the limit of the catalog format.
catalog = {"serial": int(time.time()) // 60, "products": [product]}
(out / "products.json").write_text(json.dumps(catalog, ensure_ascii=False, indent=2), encoding="utf-8")
print(out)
