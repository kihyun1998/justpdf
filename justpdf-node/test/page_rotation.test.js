const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const { Document } = require('../justpdf.node');

const FIXTURES = path.join(__dirname, '../../justpdf-core/tests/fixtures');
const PDF = path.join(FIXTURES, 'rotated_pages.pdf');
const EXPECTED = fs
  .readFileSync(path.join(FIXTURES, 'rotated_pages.txt'), 'utf8')
  .trim()
  .split('\n')
  .map((line) => line.trim().split(' ').map(Number));

const pngSize = (png) => [png.readUInt32BE(16), png.readUInt32BE(20)];

test('the page size is before rotation and the image is after it', () => {
  const doc = Document.open(PDF);
  assert.equal(doc.pageCount, EXPECTED.length);
  EXPECTED.forEach(([rotation, ...image], index) => {
    const page = `page ${index}`;
    assert.deepEqual([doc.pageWidth(index), doc.pageHeight(index)], [600, 200], page);
    assert.equal(doc.pageRotation(index), rotation, page);
    assert.deepEqual(pngSize(doc.renderPage(index, 72)), image, page);
  });
});

test('the rotation of a page past the last one throws as its size does', () => {
  const doc = Document.open(PDF);
  let size;
  assert.throws(() => doc.pageWidth(EXPECTED.length), (e) => (size = e) instanceof Error);
  assert.throws(() => doc.pageRotation(EXPECTED.length), { message: size.message });
});
