const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const { WasmDocument } = require('../pkg/justpdf_wasm.js');

const FIXTURES = path.join(__dirname, '../../justpdf-core/tests/fixtures');
const PDF = fs.readFileSync(path.join(FIXTURES, 'rotated_pages.pdf'));
const EXPECTED = fs
  .readFileSync(path.join(FIXTURES, 'rotated_pages.txt'), 'utf8')
  .trim()
  .split('\n')
  .map((line) => line.trim().split(' ').map(Number));

const pngSize = (png) => {
  const view = new DataView(png.buffer, png.byteOffset);
  return [view.getUint32(16), view.getUint32(20)];
};

const thrown = (f) => {
  try {
    f();
  } catch (e) {
    return e;
  }
  return assert.fail('nothing was thrown');
};

test('the page size is before rotation and the image is after it', () => {
  const doc = new WasmDocument(PDF);
  assert.equal(doc.page_count, EXPECTED.length);
  EXPECTED.forEach(([rotation, ...image], index) => {
    const page = `page ${index}`;
    assert.deepEqual([doc.page_width(index), doc.page_height(index)], [600, 200], page);
    assert.equal(doc.page_rotation(index), rotation, page);
    assert.deepEqual(pngSize(doc.render_page_png(index, 72)), image, page);
  });
});

test('the rotation of a page past the last one throws as its size does', () => {
  const doc = new WasmDocument(PDF);
  const size = thrown(() => doc.page_width(EXPECTED.length));
  assert.match(size.message, /out of range/);
  const rotation = thrown(() => doc.page_rotation(EXPECTED.length));
  assert.deepEqual([rotation.code, rotation.message], [size.code, size.message]);
});
