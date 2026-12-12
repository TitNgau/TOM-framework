#!/usr/bin/env python3
"""Package a clean, committed release and its already verified macOS arm64 build."""
import argparse
import csv
import gzip
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tomllib


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def output(*args):
    return subprocess.check_output(args, text=True)


def digest(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def write_hashes(root):
    files = sorted(p for p in root.rglob("*") if p.is_file())
    (root / "SHA256SUMS").write_text("".join(
        f"{digest(path)}  {path.relative_to(root).as_posix()}\n" for path in files
    ))


def notices(metadata, root):
    workspace = set(metadata["workspace_members"])
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    pending = list(workspace)
    visited = set()
    while pending:
        key = pending.pop()
        if key not in visited:
            visited.add(key)
            pending.extend(d["pkg"] for d in nodes[key]["deps"])
    with Path("docs/dependency-notices.tsv").open() as handle:
        declarations = {(r["package"], r["version"]): r["license declaration"]
                        for r in csv.DictReader(handle, delimiter="\t")}
    inventory = []
    for package in sorted((packages[key] for key in visited - workspace), key=lambda row: row["name"]):
        name, version, license_text = (package[k] for k in ("name", "version", "license"))
        assert declarations[(name, version)] == license_text
        source = Path(package["manifest_path"]).parent
        paths = {file for file in source.iterdir()
                 if file.is_file() and file.name.upper().startswith((
                     "LICENSE", "LICENCE", "COPYING", "UNLICENSE", "COPYRIGHT", "NOTICE"
                 ))}
        if package["license_file"]:
            path = (source / package["license_file"]).resolve()
            assert path.is_relative_to(source) and path.is_file()
            paths.add(path)
        assert paths, name
        folder = root / "third-party" / f"{name}-{version}"
        folder.mkdir(parents=True)
        for path in paths:
            shutil.copyfile(path, folder / path.name)
        inventory.append((name, version, license_text, f"https://crates.io/crates/{name}/{version}"))
    with (root / "third-party/inventory.tsv").open("w", newline="") as handle:
        writer = csv.writer(handle, delimiter="\t")
        writer.writerow(("crate", "version", "license", "source"))
        writer.writerows(inventory)


def normalize(member):
    member.mtime = member.uid = member.gid = 0
    member.uname = member.gname = ""
    return member


def source_archive(destination, name, commit):
    path = destination / f"{name}-source.tar.gz"
    run("git", "archive", "--format=tar.gz", f"--prefix={name}/", f"--output={path}", commit)
    with tarfile.open(path) as archive, (destination / "public-files.csv").open("w", newline="") as handle:
        writer = csv.writer(handle)
        writer.writerow(("archive", "path", "bytes", "sha256"))
        for member in archive:
            if member.isfile():
                relative = Path(member.name).relative_to(name)
                blob = archive.extractfile(member)
                writer.writerow((path.name, relative, member.size, hashlib.file_digest(blob, "sha256").hexdigest()))
            else:
                assert member.isdir(), member.name


def binary_archive(destination, name, commit, args, version):
    archive_name = f"{name}-macos-arm64"
    root = destination / archive_name
    binaries = root / "bin"
    binaries.mkdir(parents=True)
    for filename in ("tom", "tom-exchange"):
        shutil.copy2(args.build / filename, binaries / filename)
        assert json.loads(output(binaries / filename, "--version")) == {"version": version}
    build_writer = Path("tools/production-media/build-mp3-writer.sh")
    run("bash", build_writer, binaries / "tom-mp3-writer", env={
        **os.environ, "TOM_LAME_PREFIX": str(args.lame),
    })
    writer = binaries / "tom-mp3-writer"
    linked = [line.split()[0] for line in output("otool", "-L", writer).splitlines()[1:]]
    dependency, = [value for value in linked if Path(value).name == "libmp3lame.0.dylib"]
    run("install_name_tool", "-change", dependency, "@rpath/libmp3lame.0.dylib", writer)
    for path in sorted(binaries.iterdir()):
        run("codesign", "--force", "--sign", "-", "--timestamp=none", path)
        run("codesign", "--verify", "--strict", path)
        assert output("lipo", "-archs", path).strip() == "arm64"
        links = [line.split()[0] for line in output("otool", "-L", path).splitlines()[1:]]
        assert all(link.startswith(("/usr/lib/", "/System/Library/"))
                   or (path == writer and link == "@rpath/libmp3lame.0.dylib") for link in links), links
    for filename in ("LICENSE", "NOTICE", "docs/third-party.md", "tools/tom-sdk.py",
                     "tools/production-media/reference.py", "tools/production-media/build-frame-reader.sh",
                     "tools/production-media/build-mp3-writer.sh", "tools/production-media/build-adapters.sh"):
        target = root / filename
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(filename, target)
    for directory in ("adapters/ffmpeg", "examples/production-quickstart", "examples/general-media",
                      "tools/production-media/acceptance", "docs/3.0"):
        shutil.copytree(directory, root / directory, ignore=shutil.ignore_patterns("__pycache__"))
    shutil.copy2("tools/release/install-macos-arm64.sh", root / "install-macos-arm64.sh")
    shutil.copy2("tools/release/example-production-policy.json", root / "example-production-policy.json")
    (root / "source-commit.txt").write_text(commit + "\n")
    (root / "README.md").write_text(
        "# TOM Framework for Apple Silicon macOS\n\n"
        "Install FFmpeg, LAME, Python and Apple Command Line Tools. "
        "Run `bash install-macos-arm64.sh INSTALL_PREFIX`, then follow the "
        "[quickstart](docs/3.0/quickstart.md). The script compiles the FFmpeg frame helper "
        "against local libraries and sets the library path for the packaged MP3 helper. "
        "The package uses ad hoc signatures.\n\n"
        "See [third-party notices](docs/third-party.md) and "
        "[source and support](https://github.com/TitNgau/TOM-framework/tree/v3.0.0).\n"
    )
    notices(json.loads(args.metadata.read_text()), root)
    lame_notices = root / "third-party/LAME"
    lame_notices.mkdir()
    for filename in ("LICENSE", "COPYING"):
        shutil.copy2(args.lame / filename, lame_notices / filename)
    write_hashes(root)
    path = destination / f"{archive_name}.tar.gz"
    with path.open("wb") as stream, gzip.GzipFile(fileobj=stream, filename="", mtime=0) as zipped:
        with tarfile.open(fileobj=zipped, mode="w") as archive:
            archive.add(root, arcname=root.name, filter=normalize)
    with tarfile.open(path) as archive, (destination / "public-files.csv").open("a", newline="") as handle:
        writer_rows = csv.writer(handle)
        for member in archive:
            if member.isfile():
                relative = Path(member.name).relative_to(archive_name)
                writer_rows.writerow((path.name, relative, member.size,
                                      hashlib.file_digest(archive.extractfile(member), "sha256").hexdigest()))
            else:
                assert member.isdir(), member.name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("build", "metadata", "lame", "out"):
        parser.add_argument(f"--{field}", required=True, type=lambda value: Path(value).resolve())
    args = parser.parse_args()
    assert not output("git", "status", "--porcelain"), "package from a clean release checkout"
    commit = output("git", "rev-parse", "HEAD").strip()
    with Path("Cargo.toml").open("rb") as handle:
        version = tomllib.load(handle)["workspace"]["package"]["version"]
    name = f"tom-framework-{version}"
    args.out.mkdir()
    source_archive(args.out, name, commit)
    binary_archive(args.out, name, commit, args, version)


if __name__ == "__main__":
    main()
