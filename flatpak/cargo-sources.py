#!/usr/bin/env python3
"""Lists the crates of Cargo.lock as Flatpak sources, with their checksums.

Flatpak builds have no network access, so everything is downloaded before.
Run this after every change of Cargo.lock:

    flatpak/cargo-sources.py            writes flatpak/cargo-sources.json
    flatpak/cargo-sources.py --check    fails if that file is out of date
"""

import json
import pathlib
import sys
import tomllib

root = pathlib.Path(__file__).resolve().parent.parent
output = root / "flatpak" / "cargo-sources.json"
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"

sources = []
for package in tomllib.loads((root / "Cargo.lock").read_text())["package"]:
    if "source" not in package:
        continue  # FerroFiles itself
    name, version = package["name"], package["version"]
    if package["source"] != CRATES_IO:
        sys.exit(f"{name}: only crates from crates.io are supported")
    folder = f"cargo/vendor/{name}-{version}"
    sources.append({
        "type": "archive",
        "archive-type": "tar-gzip",
        "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
        "sha256": package["checksum"],
        "dest": folder,
    })
    sources.append({
        "type": "inline",
        "contents": json.dumps({"package": package["checksum"], "files": {}}),
        "dest": folder,
        "dest-filename": ".cargo-checksum.json",
    })
sources.append({
    "type": "inline",
    "contents": "[source.vendored-sources]\ndirectory = \"cargo/vendor\"\n\n"
                "[source.crates-io]\nreplace-with = \"vendored-sources\"\n",
    "dest": "cargo",
    "dest-filename": "config.toml",
})

text = json.dumps(sources, indent=2) + "\n"
if "--check" in sys.argv[1:]:
    if not output.exists() or output.read_text() != text:
        sys.exit("flatpak/cargo-sources.json is out of date; run flatpak/cargo-sources.py")
else:
    output.write_text(text)
