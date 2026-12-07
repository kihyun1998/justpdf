"""Usage: make-ccitt-fixture.py <out-dir>  (needs Pillow built with libtiff)"""
import io
import os
import sys

from PIL import Image, TiffImagePlugin, features

WHITE, BLACK = 0, 1
T4OPTIONS, T4_2D_ENCODING = 292, 1


def encode(img, compression, tiffinfo=None):
    TiffImagePlugin.STRIP_SIZE = 1 << 30
    buf = io.BytesIO()
    img.save(buf, "TIFF", compression=compression, tiffinfo=tiffinfo or {})
    tiff = Image.open(io.BytesIO(buf.getvalue()))
    (offset,), (length,) = tiff.tag_v2[273], tiff.tag_v2[279]
    return buf.getvalue()[offset : offset + length]


def image_from_runs(width, rows):
    img = Image.new("1", (width, len(rows)), WHITE)
    for y, runs in enumerate(rows):
        x, colour = 0, WHITE
        for run in runs:
            for _ in range(run):
                img.putpixel((x, y), colour)
                x += 1
            colour = BLACK if colour == WHITE else WHITE
        assert x == width, (y, x)
    return img


def every_code_rows(width):
    lengths = list(range(64)) + list(range(64, 2561, 64))
    return [(v, v, width - 2 * v) for v in lengths]


def every_mode_rows():
    black = [
        [(10, 20), (30, 40), (100, 180)],
        [(10, 20), (30, 40), (100, 180)],
        [(11, 21), (32, 42), (103, 183)],
        [(10, 20), (30, 40), (100, 180)],
        [(30, 40), (100, 180)],
        [(0, 5), (30, 40), (150, 200)],
        [],
        [(0, 200)],
        [(x, x + 1) for x in range(50, 70, 2)] + [(199, 200)],
        [(1, 2)],
        [(20, 50), (60, 120)],
        [(20, 120)],
        [(20, 150), (170, 180)],
        [(50, 60), (100, 110)],
        [(5, 50), (100, 110)],
    ]
    return [runs_of(200, row) for row in black]


def runs_of(width, black):
    runs, x = [], 0
    for start, end in black:
        runs += [start - x, end - start]
        x = end
    return runs + [width - x]


def write(out_dir, name, data):
    path = os.path.join(out_dir, name)
    with open(path, "wb") as f:
        f.write(data)
    print(path, len(data), "bytes")


def main(out_dir):
    print("Pillow", Image.__version__, "libtiff", features.version("libtiff"))
    width = 5121
    every_code = image_from_runs(width, every_code_rows(width))
    write(out_dir, "ccitt_g3_every_code.bin", encode(every_code, "group3"))
    every_mode = image_from_runs(200, every_mode_rows())
    write(out_dir, "ccitt_g4_every_mode.bin", encode(every_mode, "group4"))
    write(
        out_dir,
        "ccitt_g3_2d.bin",
        encode(every_mode, "group3", {T4OPTIONS: T4_2D_ENCODING}),
    )


if __name__ == "__main__":
    main(sys.argv[1])
