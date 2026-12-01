// Model tests for the Attachments tab: which files can be attached, what a
// new attachment is called and belongs to, what a failed upload may change
// before it is sent again, and that a delete names exactly one attachment.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  entryPoints: [source + 'entry/attachments-model.ts'],
  bundle: true,
  write: false,
  format: 'esm',
  platform: 'neutral',
});
const model = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

const MiB = 1024 * 1024;
const file = (name, size = 1000, type = '') => ({ name, size, type });

// Kinds come from the browser's type, or from the name when it gives none.
{
  assert.equal(model.fileKind(file('a.png', 1, 'image/png')), 'image');
  assert.equal(model.fileKind(file('scan.JPEG')), 'image', 'an upper-case ending without a type');
  assert.equal(model.fileKind(file('manual.pdf', 1, 'application/pdf')), 'document');
  assert.equal(model.fileKind(file('notes.txt', 1, 'text/plain; charset=utf-8')), 'document');
  assert.equal(
    model.fileKind(file('notes.txt', 1, 'application/octet-stream')),
    'document',
    'a generic type falls back to the name',
  );
  assert.equal(
    model.fileKind(file('photo.png', 1, 'image/gif')),
    undefined,
    'a stated type wins over the name',
  );
  assert.equal(model.fileKind(file('song.flac')), undefined);
  assert.equal(model.fileKind(file('README')), undefined);
}

// Files the server would turn away are caught before anything is sent.
{
  assert.equal(
    model.fileProblem(file('ok.png', 20 * MiB, 'image/png')),
    undefined,
    'exactly the limit is allowed',
  );
  assert.match(model.fileProblem(file('big.png', 20 * MiB + 1, 'image/png')), /big\.png.*20 MiB/);
  assert.match(model.fileProblem(file('huge.pdf', 300 * MiB, 'application/pdf')), /300 MiB/);
  assert.match(model.fileProblem(file('empty.txt', 0, 'text/plain')), /empty/);
  assert.match(model.fileProblem(file('song.flac', 10)), /song\.flac/);
  assert.ok(
    model.fileProblem(file('manual.pdf', 10, 'application/pdf'), ['image']),
    'a cover takes pictures only',
  );
  assert.equal(model.fileProblem(file('front.webp', 10, 'image/webp'), ['image']), undefined);
}

// Names and download names.
{
  assert.equal(model.labelFromName('Booklet scan.JPG'), 'Booklet scan');
  assert.equal(model.labelFromName('.hidden'), '.hidden', 'a leading dot is not an ending');
  assert.equal(model.labelFromName('archive.tar.gz'), 'archive.tar');
  assert.equal(model.downloadName('Booklet', 'application/pdf'), 'Booklet.pdf');
  assert.equal(
    model.downloadName('Booklet.pdf', 'application/pdf'),
    'Booklet.pdf',
    'an ending already there is not doubled',
  );
  assert.equal(model.downloadName('front.jpeg', 'image/jpeg'), 'front.jpeg');
  assert.equal(
    model.downloadName('a/b: c?', 'text/plain; charset=utf-8'),
    'a-b- c-.txt',
    'characters file systems refuse are replaced',
  );
  assert.equal(model.downloadName('  ', 'application/pdf'), 'document.pdf');
  assert.equal(model.downloadName('...', 'image/png'), 'picture.png');
}

const item = {
  id: 'item-1',
  collection_id: 'col-1',
  specimens: [
    {
      id: 'copy-a',
      label: 'CD',
      components: [
        { id: 'part-1', position: 1, label: 'Disc' },
        { id: 'part-2', position: 2, label: '' },
      ],
    },
    { id: 'copy-b', label: '', components: [] },
  ],
  captures: [
    {
      id: 'import-1',
      created_at: '2026-03-03T12:00:00Z',
      origin: { kind: 'server_folder', folder: 'music' },
    },
    { id: 'import-2', created_at: '2026-03-03T13:00:00Z', origin: { kind: 'upload' } },
  ],
  assets: [
    { id: 'cover', kind: 'cover', archived: false },
    { id: 'photo', kind: 'photo', archived: false },
    { id: 'scan', kind: 'scan', archived: false },
    { id: 'other', kind: 'other', archived: false },
    { id: 'doc', kind: 'document', archived: false },
    { id: 'gone', kind: 'photo', archived: true },
  ],
};

// Covers belong to Identity and removed attachments are never listed.
{
  const groups = model.attachmentGroups(item);
  assert.deepEqual(
    groups.pictures.map((asset) => asset.id),
    ['photo', 'scan', 'other'],
  );
  assert.deepEqual(
    groups.documents.map((asset) => asset.id),
    ['doc'],
  );
}

// What a new attachment can belong to, and what an old one says it belongs to.
{
  const choices = model.subjectChoices(item);
  assert.deepEqual(
    choices.map((choice) => choice.value),
    ['item:item-1', 'specimen:copy-a', 'component:part-1', 'component:part-2', 'specimen:copy-b'],
  );
  assert.equal(
    new Set(choices.map((choice) => choice.label)).size,
    choices.length,
    'every choice reads differently',
  );
  assert.equal(model.subjectLabel(item, { kind: 'item', item_id: 'item-1' }), 'This entry');
  assert.equal(
    model.subjectLabel(item, { kind: 'component', component_id: 'part-2' }),
    choices[3].label,
  );
  // An import is named by its date and source, never by its id.
  assert.match(
    model.subjectLabel(item, { kind: 'capture', capture_id: 'import-2' }),
    /^Imported .* by upload$/,
  );
  assert.match(
    model.subjectLabel(item, { kind: 'capture', capture_id: 'import-1' }),
    /^Imported .* from server folder “music”$/,
  );
  assert.equal(model.subjectLabel(item, { kind: 'capture', capture_id: 'gone' }), 'An import');
  assert.equal(model.subjectLabel(item, { kind: 'specimen', specimen_id: 'unknown' }), 'A copy');
  assert.equal(model.sharedWithOtherEntries({ kind: 'work', work_id: 'w' }), true);
  assert.equal(model.sharedWithOtherEntries({ kind: 'specimen', specimen_id: 'copy-a' }), false);
}

// New rows: documents start private, pictures shared; bad files are marked
// and never sent.
{
  let n = 0;
  const rows = model.stageFiles(
    [
      file('Receipt.pdf', 10, 'application/pdf'),
      file('Front.png', 10, 'image/png'),
      file('big.png', 21 * MiB, 'image/png'),
    ],
    item,
    () => `row-${++n}`,
  );
  assert.deepEqual(
    rows.map((row) => [row.name, row.kind, row.visibility, row.subject, !!row.problem]),
    [
      ['Receipt', 'document', 'curators', 'item:item-1', false],
      ['Front', 'photo', 'shared', 'item:item-1', false],
      ['big', 'photo', 'shared', 'item:item-1', true],
    ],
  );
  assert.deepEqual(rows.map(model.canSend), [true, true, false]);
  const request = model.uploadRequest({
    ...rows[1],
    name: '  ',
    subject: 'component:part-1',
    kind: 'scan',
  });
  assert.deepEqual(
    request,
    {
      subject: { kind: 'component', id: 'part-1' },
      kind: 'scan',
      visibility: 'shared',
      label: 'Front',
    },
    'an emptied name falls back to the file name',
  );
}

// A refused upload saved nothing: the row may change and gets a new key. A
// failure without a clear answer may have saved it: the row keeps its key
// and choices, so the retry cannot add a second copy.
{
  const row = {
    id: 'r',
    file: file('a.png', 10, 'image/png'),
    name: 'a',
    kind: 'photo',
    visibility: 'shared',
    subject: 'item:item-1',
    status: 'uploading',
    key: 'k1',
    locked: true,
  };
  const refused = model.afterFailure(row, { status: 413 }, 'Too large');
  assert.deepEqual(
    [refused.status, refused.key, refused.locked, refused.error],
    ['failed', undefined, false, 'Too large'],
  );
  // A 409 for a changed version or a reused key is a refusal…
  for (const code of ['revision_conflict', 'idempotency_conflict']) {
    const conflict = model.afterFailure(row, { status: 409, code }, 'Conflict');
    assert.deepEqual([conflict.key, conflict.locked], [undefined, false], code);
  }
  // …but "still being saved" is the first try under this key, which may yet
  // succeed: the key stays so the retry cannot add a second copy.
  const saving = model.afterFailure(
    row,
    { status: 409, code: 'command_in_progress' },
    'Already in progress',
  );
  assert.deepEqual([saving.status, saving.key, saving.locked], ['failed', 'k1', true]);
  assert.equal(saving.error, model.STILL_SAVING_MESSAGE);
  assert.equal(model.uploadRefused(409, 'command_in_progress'), false);
  assert.equal(model.stillSaving(409, 'command_in_progress'), true);
  assert.equal(model.stillSaving(409, 'revision_conflict'), false);
  for (const status of [undefined, 500, 502, 503]) {
    const unsure = model.afterFailure(row, { status }, 'Lost');
    assert.deepEqual(
      [unsure.status, unsure.key, unsure.locked],
      ['failed', 'k1', true],
      `status ${status}`,
    );
    assert.equal(model.canSend(unsure), true, 'it can be tried again');
  }
}

// The upload bar's label and reason count the same files: a batch of 3
// with 2 failures reads "2 attachments … 2 files were not added".
{
  assert.equal(model.uploadBarLabel(3, 'Harbour Lights'), '3 attachments for “Harbour Lights”');
  const two = model.stoppedUpload([{ error: 'A' }, { error: 'B' }], 'Harbour Lights');
  assert.match(two.label, /^2 attachments /);
  assert.match(two.reason, /^2 files were not added/);
  const one = model.stoppedUpload([{ error: 'Too large.' }], 'Harbour Lights');
  assert.match(one.label, /^1 attachment for/);
  assert.match(one.reason, /^Too large\./);
}

// A delete names one attachment and the version the person saw.
{
  assert.deepEqual(model.deleteRequest('col 1', { id: 'asset/1', revision: 3 }), {
    path: '/collections/col%201/assets/asset%2F1/purge',
    body: '{"expected_revision":3}',
  });
}

console.log('Attachments model tests passed.');
