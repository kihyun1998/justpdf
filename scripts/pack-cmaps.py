#!/usr/bin/env python3
"""Write justpdf-core/cmaps/adobe/ from checkouts of two Adobe repositories.

Usage: python3 scripts/pack-cmaps.py <cmap-resources checkout> <mapping-resources-pdf checkout>

<name>.z are the CMap files of cmap-resources outside deprecated/, and
ucs2/<name>.z the Adobe-*-UCS2 files of mapping-resources-pdf. Each file becomes
one zlib stream at level 9, its bytes unchanged, and each folder gets its
repository's licence. Files from an earlier run are replaced.
"""

import shutil
import sys
import zlib
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "justpdf-core" / "cmaps" / "adobe"


def pack(source, pattern, licence, out):
    cmaps = sorted(source.glob(pattern))
    if not cmaps:
        sys.exit(f"no {pattern} under {source}")
    names = {path.name for path in cmaps}
    if len(names) != len(cmaps):
        sys.exit("two CMap files have the same name")

    out.mkdir(exist_ok=True)
    for old in out.glob("*.z"):
        old.unlink()
    for path in cmaps:
        (out / f"{path.name}.z").write_bytes(zlib.compress(path.read_bytes(), 9))
    shutil.copyfile(source / licence, out / licence)
    print(f"{len(cmaps)} CMaps in {out}")


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    cmap_resources, mapping_resources = map(Path, sys.argv[1:])
    pack(cmap_resources, "Adobe-*/CMap/*", "LICENSE.md", OUT)
    pack(mapping_resources, "pdf2unicode/Adobe-*-UCS2", "LICENSE.txt", OUT / "ucs2")


if __name__ == "__main__":
    main()
