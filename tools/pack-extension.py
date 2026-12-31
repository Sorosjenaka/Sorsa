#!/usr/bin/env python3
"""Package the unpacked extension with manifest.json at the zip root."""

from __future__ import annotations

import json
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EXTENSION = ROOT / "extension"
RUNTIME_FILES = [
    "manifest.json",
    "background.js",
    "content.js",
    "content.css",
    "popup.html",
    "popup.js",
    "popup.css",
    "rules.json",
    "lib/core.js",
    "lib/selectors.js",
    "lib/session.js",
    "icons/icon-16.png",
    "icons/icon-32.png",
    "icons/icon-48.png",
    "icons/icon-128.png",
]


def extension_version() -> str:
    manifest = json.loads((EXTENSION / "manifest.json").read_text(encoding="utf-8"))
    version = str(manifest.get("version", "")).strip()
    if not version:
        raise SystemExit("extension/manifest.json has no version")
    return version


def pack(destination: Path) -> Path:
    missing = [name for name in RUNTIME_FILES if not (EXTENSION / name).is_file()]
    if missing:
        raise SystemExit("missing extension files: " + ", ".join(missing))
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.exists():
        destination.unlink()
    with zipfile.ZipFile(destination, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for name in RUNTIME_FILES:
            archive.write(EXTENSION / name, arcname=name)
    check(destination)
    return destination


def check(archive_path: Path) -> None:
    with zipfile.ZipFile(archive_path) as archive:
        names = archive.namelist()
    if "manifest.json" not in names:
        raise SystemExit(f"{archive_path} is missing manifest.json at the zip root")
    nested = [name for name in names if name.endswith("manifest.json") and name != "manifest.json"]
    if nested:
        raise SystemExit(f"{archive_path} nests manifest.json: {', '.join(nested)}")
    unexpected = [name for name in names if name not in RUNTIME_FILES]
    if unexpected:
        raise SystemExit(f"{archive_path} contains non-extension files: {', '.join(unexpected)}")


def main(argv: list[str]) -> None:
    if len(argv) >= 2 and argv[1] == "--check":
        if len(argv) != 3:
            raise SystemExit("usage: pack-extension.py --check ZIP")
        check(Path(argv[2]))
        print(f"ok {argv[2]}")
        return
    version = extension_version()
    destination = Path(argv[1]) if len(argv) == 2 else ROOT / "dist" / f"sorsa-lens-extension-{version}.zip"
    packed = pack(destination)
    print(packed)


if __name__ == "__main__":
    main(sys.argv)
