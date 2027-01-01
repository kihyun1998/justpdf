#!/usr/bin/env python3
"""Write justpdf-core/cmaps/adobe/<name>.z from an Adobe cmap-resources checkout.

Usage: python3 scripts/pack-cmaps.py <cmap-resources checkout>

Each CMap file outside deprecated/ becomes one zlib stream at level 9, its
bytes unchanged. Files from an earlier run are replaced.
"""

import shutil
import sys
import zlib
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "justpdf-core" / "cmaps" / "adobe"


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    source = Path(sys.argv[1])
    cmaps = sorted(source.glob("Adobe-*/CMap/*"))
    if not cmaps:
        sys.exit(f"no Adobe-*/CMap/* under {source}")
    names = {path.name for path in cmaps}
    if len(names) != len(cmaps):
        sys.exit("two CMap files have the same name")

    for old in OUT.glob("*.z"):
        old.unlink()
    for path in cmaps:
        (OUT / f"{path.name}.z").write_bytes(zlib.compress(path.read_bytes(), 9))
    shutil.copyfile(source / "LICENSE.md", OUT / "LICENSE.md")
    print(f"{len(cmaps)} CMaps")


if __name__ == "__main__":
    main()
