"""Build the built-in Advanced Login module from data only.

The game addon is built separately by its repository's tools/build.py.
"""
import hashlib
import json
import zipfile
from pathlib import Path

root = Path(__file__).resolve().parents[1]
manifest = {
    "format": "kikita-desktop-module", "formatVersion": 1,
    "id": "advanced-login", "title": "Kikita WoW Advanced Login",
    "version": "0.1.0", "apiVersion": 1, "implementation": "0.1.0",
    "resources": "advanced-login-wincred-v1",
}
output = root / "bundled/kikita-wow-advanced-login-module.zip"
with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED) as archive:
    for name, data in (("module.json", (json.dumps(manifest, indent=2) + "\n").encode()),
                       ("LICENSE", (root / "LICENSE").read_bytes())):
        entry = zipfile.ZipInfo(name)
        entry.compress_type = zipfile.ZIP_DEFLATED
        entry.external_attr = 0o100644 << 16
        archive.writestr(entry, data)
digest = hashlib.sha256(output.read_bytes()).hexdigest()
(root / "src/advanced_bundle.rs").write_text(
    f'const ADVANCED_DIGEST: &str = "{digest}";\n'
    'const ADVANCED_BYTES: &[u8] = include_bytes!("../bundled/kikita-wow-advanced-login-module.zip");\n',
    encoding="utf-8",
)
print(output)
