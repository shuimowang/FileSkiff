"""Check FileSkiff message templates. Run with Python 3, no extra packages."""

import ast
import json
import re
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
STRING = r"""("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')"""
CALL = re.compile(r"\b(?:t|fmt!)\(\s*" + STRING + r"\s*,\s*" + STRING)
LABEL = re.compile(r"^\s*" + STRING + r":\s*" + STRING, re.MULTILINE)


def messages():
    # Rust looks up exact keys. JS keeps padding outside the translated phrase.
    for tree, pattern in [("src", "*.rs"), ("ui", "*.js")]:
        for source in (ROOT / tree).rglob(pattern):
            code = source.read_text(encoding="utf-8")
            for match in CALL.finditer(code):
                key = ast.literal_eval(match[2])
                if tree == "ui":
                    key = key.strip()
                if key:
                    yield key
            if source.name == "i18n.js":
                for match in LABEL.finditer(code):
                    yield ast.literal_eval(match[2])
    # Choice keys for event types, counts and singulars in conditional expressions.
    yield from ("Created", "Deleted", "Changed", "Renamed", "Copied 1 path",
                "Copied {n} paths", "Renamed 1 item", "Renamed {n} items")
    for unit in ("item", "items", "file", "files", "folder", "folders", "byte",
                 "bytes", "match", "matches", "entry", "entries"):
        yield "{n} " + unit


def unique(entries):
    data = {}
    for key, value in entries:
        if key in data:
            raise ValueError(f"Duplicate key {key!r}")
        data[key] = value
    return data


def main():
    expected = set(messages())
    failures = []
    packs = sorted((ROOT / "locales").glob("*.json"))
    if not packs:
        raise ValueError("Missing translation files")
    for path in packs:
        catalog = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)
        for key in sorted(expected - catalog.keys()):
            failures.append(f"{path.name} missing {key!r}")
        for key in sorted(catalog.keys() - expected):
            failures.append(f"{path.name} unused {key!r}")
        for key, value in catalog.items():
            tokens = r"\{[^}]*\}"
            if not value.strip() or re.findall(tokens, key) != re.findall(tokens, value):
                failures.append(f"{path.name} placeholder mismatch for {key!r}")
            if key.startswith("ARCHIVE_") and key.partition(":")[0] != value.partition(":")[0]:
                failures.append(f"{path.name} changed the error code in {key!r}")
        print(f"{path.name}  {len(catalog)} translations  {len(expected)} required")
    if failures:
        raise SystemExit("\n".join(failures))


if __name__ == "__main__":
    main()
