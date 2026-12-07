"""Usage: make-ccitt-fixture.py <out-dir>  (needs Pillow built with libtiff)"""
import io
import os
import sys

from PIL import Image, TiffImagePlugin, features

WHITE, BLACK = 0, 1


def encode(img, compression):
    TiffImagePlugin.STRIP_SIZE = 1 << 30
    buf = io.BytesIO()
    img.save(buf, "TIFF", compression=compression)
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


def main(out_dir):
    print("Pillow", Image.__version__, "libtiff", features.version("libtiff"))
    width = 5121
    data = encode(image_from_runs(width, every_code_rows(width)), "group3")
    path = os.path.join(out_dir, "ccitt_g3_every_code.bin")
    with open(path, "wb") as f:
        f.write(data)
    print(path, len(data), "bytes")


if __name__ == "__main__":
    main(sys.argv[1])
