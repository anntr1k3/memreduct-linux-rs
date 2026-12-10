"""Preflight for a tagged release. Requires Python 3.11 or later."""

import argparse
import re
import tomllib
from pathlib import Path


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", help="release tag, such as v1.2.0")
    args = parser.parse_args()

    root = Path(__file__).resolve().parents[1]
    with (root / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["workspace"]["package"]["version"]

    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", args.tag):
        parser.error(f"expected a tag in vMAJOR.MINOR.PATCH format, got {args.tag!r}")
    if args.tag != f"v{version}":
        parser.error(f"tag {args.tag} does not match Cargo version {version}")

    notes = root / "docs" / "releases" / f"{args.tag}.md"
    if not notes.is_file() or not notes.read_text(encoding="utf-8").strip():
        parser.error(f"missing release notes in {notes.relative_to(root)}")

    print(f"{args.tag}: Cargo version and release notes match")


if __name__ == "__main__":
    main()
