const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const zlib = require('node:zlib');

const { WasmDocument, WasmMerger } = require('../pkg/justpdf_wasm.js');

const FIXTURES = path.join(__dirname, '../../justpdf-core/tests/fixtures');
const LOCKED = fs.readFileSync(path.join(FIXTURES, 'aes256_r5_user_owner.pdf'));
const PASSWORD = 'userpw';
const A4_SHORT = 595.2756;
const A4_LONG = 841.8898;

/** A PDF of the given objects, the first of them the catalog. */
const pdf = (...objects) => {
  let body = '%PDF-1.7\n';
  const offsets = objects.map((object, index) => {
    const offset = body.length;
    body += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return offset;
  });
  const entries = offsets.map((offset) => `${String(offset).padStart(10, '0')} 00000 n \n`);
  const size = objects.length + 1;
  const xref = `xref\n0 ${size}\n0000000000 65535 f \n${entries.join('')}`;
  const trailer = `trailer\n<< /Size ${size} /Root 1 0 R >>\nstartxref\n${body.length}\n%%EOF\n`;
  return Buffer.from(body + xref + trailer, 'latin1');
};

/** A one-page PDF that shows `text`, with `catalog` in its catalog. */
const page = (text, catalog = '', ...objects) => {
  const content = `BT /F1 12 Tf 10 10 Td (${text}) Tj ET`;
  return pdf(
    `<< /Type /Catalog /Pages 2 0 R ${catalog} >>`,
    '<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 100] >>',
    '<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>',
    `<< /Length ${content.length} >>\nstream\n${content}\nendstream`,
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
    ...objects,
  );
};

const signed = () => page('Signed', '/AcroForm << /Fields [] /SigFlags 3 >>');

const segment = (marker, ...body) => [0xff, marker, 0, body.length + 2, ...body];

/** A flat gray JPEG of 16 × 8 pixels, to be seen under an EXIF `orientation`. */
const jpeg = (orientation) =>
  Uint8Array.from([
    ...[0xff, 0xd8],
    ...segment(
      0xe1,
      ...Buffer.from('Exif\0\0MM\0*'),
      ...[0, 0, 0, 8, 0, 1],
      ...[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, orientation, 0, 0],
      ...[0, 0, 0, 0],
    ),
    ...segment(0xdb, 0, ...Array(64).fill(8)),
    ...segment(0xc0, 8, 0, 8, 0, 16, 1, 1, 0x11, 0),
    ...segment(0xc4, 0x00, 1, ...Array(15).fill(0), 0),
    ...segment(0xc4, 0x10, 1, ...Array(15).fill(0), 0),
    ...segment(0xda, 1, 1, 0, 0, 63, 0),
    ...[0x0f, 0xff, 0xd9],
  ]);

const png = (width, height) => {
  const chunk = (name, body) => {
    const named = Buffer.concat([Buffer.from(name), body]);
    const [length, crc] = [Buffer.alloc(4), Buffer.alloc(4)];
    length.writeUInt32BE(body.length);
    crc.writeUInt32BE(zlib.crc32(named));
    return Buffer.concat([length, named, crc]);
  };
  const header = Buffer.from([0, 0, 0, width, 0, 0, 0, height, 8, 0, 0, 0, 0]);
  return Buffer.concat([
    Buffer.from('\x89PNG\r\n\x1a\n', 'latin1'),
    chunk('IHDR', header),
    chunk('IDAT', zlib.deflateSync(Buffer.alloc((width + 1) * height))),
    chunk('IEND', Buffer.alloc(0)),
  ]);
};

const unlocked = () => {
  const doc = new WasmDocument(LOCKED);
  doc.authenticate(PASSWORD);
  return doc;
};

const throwsCode = (f, code, index) => {
  assert.throws(f, (error) => {
    assert.ok(error instanceof Error, `${error} is no Error`);
    assert.ok(error.message.length > 0);
    assert.equal(error.code, code);
    assert.equal(error.index, index);
    assert.equal('index' in error, index !== undefined);
    return true;
  });
};

const sizes = (doc) =>
  Array.from({ length: doc.page_count }, (_, index) =>
    [doc.page_width(index), doc.page_height(index)].map((side) => Math.round(side * 100) / 100),
  );

test('an unlocked copy opens without the password and shows the same', () => {
  const doc = unlocked();
  const copy = new WasmDocument(doc.unlocked_copy());
  assert.equal(copy.is_encrypted, false);
  assert.equal(copy.page_count, doc.page_count);
  assert.equal(copy.text(), doc.text());
  assert.deepEqual(copy.render_page_png(0, 72), doc.render_page_png(0, 72));
});

test('an unlocked copy of an append-only signed document needs an opt-in', () => {
  const doc = new WasmDocument(signed());
  throwsCode(() => doc.unlocked_copy(), 'signed_document');
  throwsCode(() => doc.unlocked_copy(false), 'signed_document');
  assert.equal(new WasmDocument(doc.unlocked_copy(true)).text().trim(), 'Signed');
});

test('documents and photos are merged in the order they are added', () => {
  const locked = unlocked();
  const merger = new WasmMerger();
  merger.add_document(new WasmDocument(page('First')));
  merger.add_image(jpeg(6));
  merger.add_document(locked);
  merger.add_image(png(30, 40));
  const merged = new WasmDocument(merger.build());

  assert.equal(merged.is_encrypted, false);
  assert.deepEqual(sizes(merged), [
    [200, 100],
    [A4_LONG / 2, A4_LONG].map((side) => Math.round(side * 100) / 100),
    ...sizes(locked),
    [A4_SHORT, (A4_SHORT * 4) / 3].map((side) => Math.round(side * 100) / 100),
  ]);
  assert.equal(merged.page_text(0).trim(), 'First');
  assert.equal(merged.page_text(2), locked.page_text(0));
});

test('a merge names the input it refuses and goes on without it', () => {
  const merger = new WasmMerger();
  throwsCode(() => merger.build(), 'empty_merge');
  merger.add_document(new WasmDocument(page('First')));
  throwsCode(() => merger.add_image(Buffer.from('GIF89a')), 'invalid_image', 1);
  throwsCode(() => merger.add_image(jpeg(1).slice(0, 60)), 'invalid_image', 1);
  throwsCode(() => merger.add_document(new WasmDocument(LOCKED)), 'encrypted_document', 1);
  merger.add_document(new WasmDocument(signed()));
  throwsCode(() => merger.build(), 'signed_document', 1);
  throwsCode(() => merger.build(false), 'signed_document', 1);
  const merged = new WasmDocument(merger.build(true));
  assert.deepEqual(
    [0, 1].map((index) => merged.page_text(index).trim()),
    ['First', 'Signed'],
  );
});

test('every error is an Error with a code', () => {
  const locked = new WasmDocument(LOCKED);
  throwsCode(() => new WasmDocument(Buffer.from('no PDF')), 'pdf_error');
  throwsCode(() => locked.authenticate('wrong'), 'incorrect_password');
  throwsCode(() => locked.text(), 'encrypted_document');
  throwsCode(() => locked.unlocked_copy(), 'encrypted_document');

  const doc = new WasmDocument(page('One page'));
  for (const read of ['page_text', 'page_width', 'page_height', 'page_rotation']) {
    throwsCode(() => doc[read](1), 'page_out_of_range');
  }
  throwsCode(() => doc.render_page_png(1, 72), 'page_out_of_range');
  throwsCode(() => doc.render_page_png(0, -1), 'pdf_error');
});

test('the facts about a document tell what a copy or a merge would lose', () => {
  const FACTS = ['signatures_append_only', 'has_outlines', 'has_form_fields', 'has_attachments'];
  const facts = (data) => {
    const doc = new WasmDocument(data);
    return FACTS.filter((fact) => {
      assert.equal(typeof doc[fact], 'boolean');
      return doc[fact];
    });
  };
  const outline = page(
    'Outline',
    '/Outlines 6 0 R',
    '<< /Type /Outlines /First 7 0 R /Last 7 0 R /Count 1 >>',
    '<< /Title (Chapter) /Parent 6 0 R /Dest [3 0 R /Fit] >>',
  );
  const field = (fields) =>
    page('Field', `/AcroForm << /Fields ${fields} >>`, '<< /FT /Tx /T (name) >>', '[6 0 R]');
  const attachment = page(
    'Attachment',
    '/Names << /EmbeddedFiles << /Names [(a.txt) 6 0 R] >> >>',
    '<< /Type /Filespec /F (a.txt) /EF << /F 7 0 R >> >>',
    '<< /Type /EmbeddedFile /Length 1 >>\nstream\na\nendstream',
  );
  const filespec = '<< /Type /Filespec /F (a.txt) >>';
  const indirectAttachment = page(
    'Attachment',
    '/Names << /EmbeddedFiles << /Names 6 0 R >> >>',
    `[(a.txt) ${filespec}]`,
  );
  const loopingOutline = page(
    'Outline',
    '/Outlines << /First 6 0 R /Last 6 0 R >>',
    '<< /Title (Chapter) /First 6 0 R /Last 6 0 R >>',
  );
  assert.deepEqual(facts(page('Plain')), []);
  assert.deepEqual(facts(page('Empty', '/Outlines << >> /AcroForm << /Fields [] >>')), []);
  assert.deepEqual(facts(signed()), ['signatures_append_only']);
  assert.deepEqual(facts(outline), ['has_outlines']);
  assert.deepEqual(facts(field('[6 0 R]')), ['has_form_fields']);
  assert.deepEqual(facts(field('7 0 R')), ['has_form_fields']);
  assert.deepEqual(facts(attachment), ['has_attachments']);
  assert.deepEqual(facts(indirectAttachment), ['has_attachments']);
  assert.deepEqual(facts(loopingOutline), ['has_outlines']);
  assert.deepEqual(facts(page('Gone', '/Outlines << /First 9 0 R >>')), []);

  const locked = new WasmDocument(LOCKED);
  for (const fact of FACTS) {
    throwsCode(() => locked[fact], 'encrypted_document');
  }
  locked.authenticate(PASSWORD);
  for (const fact of FACTS) {
    assert.equal(locked[fact], false);
  }
});
