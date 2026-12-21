#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Graft contributors
"""Packs Graft into one unsigned `.sprout` for one target (release workflow, #114).

Croft's `sprout` CLI has only `dev` and `validate` so far (no `pack`, no `sign`), so this does what
`sprout pack` will do, following Croft's package layout (croft-core `package.rs`): a zip with
`sprout.toml`, the icon, the views and `sidecar/<triple>/<binary>`. Unsigned means none of
`SIGNATURE`, `CHECKSUMS` and `PUBLIC_KEY`: Croft refuses a package that has `CHECKSUMS` without a
`SIGNATURE`. The checksums are published as `SHA256SUMS` next to the files instead.

    pack-sprout.py pack --triple aarch64-apple-darwin --sidecar path/to/graft-sidecar --out dist
    pack-sprout.py check dist/srctool.graft-0.1.0-aarch64-apple-darwin.sprout [--unpack DIR]
"""

from __future__ import annotations

import argparse
import re
import stat
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SIGNATURE_ENTRIES = {"CHECKSUMS", "SIGNATURE", "PUBLIC_KEY"}


def manifest_field(text: str, key: str) -> str:
    found = re.search(rf'^{key}\s*=\s*"([^"]*)"', text, re.M)
    if not found:
        sys.exit(f"sprout.toml has no top-level `{key}`")
    return found.group(1)


def packed_manifest(text: str, triple: str, binary: str) -> str:
    """The manifest as installed: Croft starts the sidecar from `sidecar/<triple>/`, not `bin/`."""
    command = f'command = {{ "{triple}" = "sidecar/{triple}/{binary}" }}'
    changed, count = re.subn(r"^command\s*=\s*\"[^\"]*\"", command, text, count=1, flags=re.M)
    if count != 1:
        sys.exit("sprout.toml has no [sidecar] command to replace")
    return changed


def shipped_files(manifest: str) -> list[Path]:
    """What the manifest points at: every file under each view's build folder (`entry = "views/x/dist/index.html"`),
    and each MCP tool's input schema (`input = "protocol/mcp/x.json"`). Nothing else of the repository is packed."""
    files: set[Path] = set()
    for entry in re.findall(r'^entry\s*=\s*"([^"]+)"', manifest, re.M):
        folder = (ROOT / entry).parent
        found = [p for p in folder.rglob("*") if p.is_file()]
        if not found:
            sys.exit(f"{folder.relative_to(ROOT).as_posix()} is empty: run `pnpm -r build` first")
        files.update(found)
    for schema in re.findall(r'^input\s*=\s*"([^"]+)"', manifest, re.M):
        if not (ROOT / schema).is_file():
            sys.exit(f"the manifest names {schema}, which doesn't exist")
        files.add(ROOT / schema)
    return sorted(files)


def add(archive: zipfile.ZipFile, name: str, data: bytes, executable: bool = False) -> None:
    info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))  # same bytes for the same input
    info.compress_type = zipfile.ZIP_DEFLATED
    info.external_attr = ((0o755 if executable else 0o644) | stat.S_IFREG) << 16
    archive.writestr(info, data)


def pack(triple: str, sidecar: Path, out: Path, tag: str | None) -> Path:
    manifest = (ROOT / "sprout.toml").read_text()
    ident, version = manifest_field(manifest, "id"), manifest_field(manifest, "version")
    if tag is not None and tag != f"v{version}":
        sys.exit(f"tag {tag} doesn't match sprout.toml version {version}")
    binary = "graft-sidecar.exe" if "windows" in triple else "graft-sidecar"
    files = shipped_files(manifest)
    out.mkdir(parents=True, exist_ok=True)
    target = out / f"{ident}-{version}-{triple}.sprout"
    with zipfile.ZipFile(target, "w") as archive:
        add(archive, "sprout.toml", packed_manifest(manifest, triple, binary).encode())
        icon = re.search(r'^icon\s*=\s*"([^"]*)"', manifest, re.M)  # Graft has none yet
        if icon:
            add(archive, icon.group(1), (ROOT / icon.group(1)).read_bytes())
        add(archive, "LICENSE", (ROOT / "LICENSE").read_bytes())
        for path in files:
            add(archive, path.relative_to(ROOT).as_posix(), path.read_bytes())
        add(archive, f"sidecar/{triple}/{binary}", sidecar.read_bytes(), executable=True)
    return target


def check(package: Path, unpack: Path | None) -> None:
    """The rules Croft's package reader applies to an unsigned package, before it unpacks."""
    with zipfile.ZipFile(package) as archive:
        names = archive.namelist()
        if archive.testzip() is not None:
            sys.exit("a damaged entry")
        for name in names:
            parts = Path(name).parts
            if name.startswith("/") or ".." in parts or "\\" in name:
                sys.exit(f"`{name}` would be written outside the sprout's folder")
            if stat.S_ISLNK(archive.getinfo(name).external_attr >> 16):
                sys.exit(f"`{name}` is a link")
        if "sprout.toml" not in names:
            sys.exit("the package has no sprout.toml")
        if SIGNATURE_ENTRIES & set(names):
            sys.exit("an unsigned package must not carry CHECKSUMS, SIGNATURE or PUBLIC_KEY")
        manifest = archive.read("sprout.toml").decode()
        triple = re.search(r'command\s*=\s*\{\s*"([^"]+)"\s*=\s*"([^"]+)"', manifest)
        if not triple or triple.group(2) not in names:
            sys.exit("the manifest's sidecar command is not a file in the package")
        entries = re.findall(r'^entry\s*=\s*"([^"]+)"', manifest, re.M)
        inputs = re.findall(r'^input\s*=\s*"([^"]+)"', manifest, re.M)
        missing = [name for name in entries + inputs if name not in names]
        if missing:
            sys.exit(f"files the manifest names are missing from the package: {missing}")
        if unpack is not None:
            archive.extractall(unpack)
            (unpack / triple.group(2)).chmod(0o755)
    print(f"ok: {package.name} ({len(names)} entries, sidecar for {triple.group(1)}, unsigned)")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    one = sub.add_parser("pack")
    one.add_argument("--triple", required=True)
    one.add_argument("--sidecar", type=Path, required=True)
    one.add_argument("--out", type=Path, default=ROOT / "dist-sprout")
    one.add_argument("--tag", help="the release tag; must be v<version of sprout.toml>")
    two = sub.add_parser("check")
    two.add_argument("package", type=Path)
    two.add_argument("--unpack", type=Path, help="also unpack here, for `sprout validate`")
    args = parser.parse_args()
    if args.command == "pack":
        print(pack(args.triple, args.sidecar, args.out, args.tag))
    else:
        check(args.package, args.unpack)


if __name__ == "__main__":
    main()
