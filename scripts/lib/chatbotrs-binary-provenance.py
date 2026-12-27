#!/usr/bin/env python3
import hashlib
import json
import struct
import sys
import zlib

ROOT_PACKAGE = "chat-bot"
DEPENDENCY_SECTION = ".dep-v0"
LOCK_SECTION = ".chatbotrs.cargo-lock"
SECTION_LIMIT = 1 << 20
DEPENDENCY_LIMIT = 16 << 20
LOCK_LIMIT = 4 << 20
SECTION_COUNT_LIMIT = 4096
PACKAGE_LIMIT = 10000
ELF_HEADER_SIZE = 64
SECTION_HEADER_SIZE = 64
CRATES_IO_SOURCES = (
    "registry+https://github.com/rust-lang/crates.io-index",
    "sparse+https://index.crates.io/",
)


class ProvenanceError(Exception):
    pass


def read_exact(binary, offset, size):
    if size > SECTION_LIMIT:
        raise ProvenanceError(f"section of {size} bytes exceeds the {SECTION_LIMIT}-byte limit")
    binary.seek(offset)
    data = binary.read(size)
    if len(data) != size:
        raise ProvenanceError("section extends past the end of the binary")
    return data


def section_headers(binary):
    header = binary.read(ELF_HEADER_SIZE)
    if len(header) != ELF_HEADER_SIZE or header[:4] != b"\x7fELF":
        raise ProvenanceError("not an ELF binary")
    if header[4] != 2 or header[5] != 1:
        raise ProvenanceError("not a 64-bit little-endian ELF binary")
    (table_offset,) = struct.unpack_from("<Q", header, 0x28)
    entry_size, count, names_index = struct.unpack_from("<HHH", header, 0x3A)
    if entry_size != SECTION_HEADER_SIZE or not 0 < count <= SECTION_COUNT_LIMIT or names_index >= count:
        raise ProvenanceError("unsupported ELF section header table")
    binary.seek(table_offset)
    table = binary.read(entry_size * count)
    if len(table) != entry_size * count:
        raise ProvenanceError("section header table extends past the end of the binary")
    return [struct.unpack_from("<IIQQQQ", table, index * entry_size) for index in range(count)], names_index


def read_sections(path, wanted):
    with open(path, "rb") as binary:
        headers, names_index = section_headers(binary)
        names = read_exact(binary, headers[names_index][4], headers[names_index][5])
        found = {}
        for name_offset, _, _, _, offset, size in headers:
            end = names.find(b"\0", name_offset)
            if end < 0:
                raise ProvenanceError("section name extends past the name table")
            name = names[name_offset:end].decode("ascii", "replace")
            if name in wanted:
                if name in found:
                    raise ProvenanceError(f"duplicate section {name}")
                found[name] = read_exact(binary, offset, size)
    missing = sorted(set(wanted) - set(found))
    if missing:
        raise ProvenanceError(f"binary has no {', '.join(missing)} section")
    return found


def dependency_packages(compressed):
    decompressor = zlib.decompressobj()
    try:
        text = decompressor.decompress(compressed, DEPENDENCY_LIMIT)
    except zlib.error as error:
        raise ProvenanceError(f"dependency section is not zlib data: {error}") from None
    if decompressor.unconsumed_tail or not decompressor.eof:
        raise ProvenanceError(f"dependency section exceeds {DEPENDENCY_LIMIT} bytes or is truncated")
    try:
        document = json.loads(text)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ProvenanceError(f"dependency section is not JSON: {error}") from None
    packages = document.get("packages") if isinstance(document, dict) else None
    if not isinstance(packages, list) or not 0 < len(packages) <= PACKAGE_LIMIT:
        raise ProvenanceError("dependency section has no bounded package list")
    for package in packages:
        if not isinstance(package, dict) or not all(
            isinstance(package.get(key), str) for key in ("name", "version", "source")
        ):
            raise ProvenanceError("dependency section has a malformed package entry")
    return packages


def source_kind(source):
    if source is None:
        return "local"
    if source.startswith(CRATES_IO_SOURCES):
        return "crates.io"
    if source.startswith("git+"):
        return "git"
    return "registry"


def lock_entry(fields):
    if "name" not in fields or "version" not in fields:
        raise ProvenanceError("Cargo.lock has a package without name or version")
    return fields["name"], fields["version"], source_kind(fields.get("source"))


def locked_packages(lock_text):
    packages = set()
    fields = None
    for line in lock_text.splitlines():
        if line.startswith("["):
            if fields is not None:
                packages.add(lock_entry(fields))
            fields = {} if line == "[[package]]" else None
            continue
        key, separator, value = line.partition(" = ")
        if fields is None or not separator or key not in ("name", "version", "source"):
            continue
        try:
            fields[key] = json.loads(value)
        except json.JSONDecodeError:
            raise ProvenanceError(f"Cargo.lock has an unreadable {key} value") from None
        if not isinstance(fields[key], str):
            raise ProvenanceError(f"Cargo.lock has a non-string {key} value")
    if fields is not None:
        packages.add(lock_entry(fields))
    if not packages:
        raise ProvenanceError("Cargo.lock has no package list")
    return packages


def read_lock(path):
    with open(path, "rb") as lock:
        data = lock.read(LOCK_LIMIT + 1)
    if len(data) > LOCK_LIMIT:
        raise ProvenanceError(f"Cargo.lock exceeds {LOCK_LIMIT} bytes")
    return data


def verify(binary_path, lock_digest, locked):
    sections = read_sections(binary_path, (DEPENDENCY_SECTION, LOCK_SECTION))
    recorded = sections[LOCK_SECTION].decode("ascii", "replace").strip()
    if recorded != lock_digest:
        raise ProvenanceError(f"binary was built from Cargo.lock sha256 {recorded}, checkout has {lock_digest}")
    packages = dependency_packages(sections[DEPENDENCY_SECTION])
    roots = [package["name"] for package in packages if package.get("root") is True]
    if roots != [ROOT_PACKAGE]:
        raise ProvenanceError(f"binary root package is {roots}, expected [{ROOT_PACKAGE!r}]")
    unknown = sorted(
        f"{package['name']} {package['version']} ({package['source']})"
        for package in packages
        if (package["name"], package["version"], package["source"]) not in locked
    )
    if unknown:
        raise ProvenanceError(f"{len(unknown)} embedded packages are not in Cargo.lock: {', '.join(unknown[:10])}")
    return len(packages)


def main(argv):
    if len(argv) < 3:
        print("usage: chatbotrs-binary-provenance.py BINARY [BINARY ...] CARGO_LOCK", file=sys.stderr)
        return 2
    path = argv[-1]
    try:
        lock_bytes = read_lock(path)
        digest = hashlib.sha256(lock_bytes).hexdigest()
        locked = locked_packages(lock_bytes.decode("utf-8"))
        for path in argv[1:-1]:
            count = verify(path, digest, locked)
            print(f"verified {count} embedded packages against Cargo.lock sha256 {digest}")
    except (OSError, UnicodeDecodeError, ProvenanceError) as error:
        print(f"chatbotrs-binary-provenance: {path}: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
