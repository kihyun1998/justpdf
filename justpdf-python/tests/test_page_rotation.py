import struct
import unittest
from pathlib import Path

import justpdf

FIXTURES = Path(__file__).parents[2] / "justpdf-core/tests/fixtures"
EXPECTED = [
    tuple(map(int, line.split()))
    for line in (FIXTURES / "rotated_pages.txt").read_text().splitlines()
]


def png_size(png):
    return struct.unpack(">II", png[16:24])


class PageRotation(unittest.TestCase):
    def setUp(self):
        self.doc = justpdf.open(str(FIXTURES / "rotated_pages.pdf"))

    def test_size_is_before_rotation_and_the_image_is_after_it(self):
        self.assertEqual(len(self.doc), len(EXPECTED))
        for index, (rotation, *image) in enumerate(EXPECTED):
            with self.subTest(page=index):
                page = self.doc.page(index)
                self.assertEqual((page.width, page.height), (600, 200))
                self.assertEqual(page.rotation, rotation)
                png = self.doc.render_page(index, dpi=72)
                self.assertEqual(png_size(png), tuple(image))

    def test_repr_shows_the_rotation_the_getter_returns(self):
        self.assertEqual(
            repr(self.doc.page(1)), "Page(width=600.0, height=200.0, rotation=270)"
        )


if __name__ == "__main__":
    unittest.main()
