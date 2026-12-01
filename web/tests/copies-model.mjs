// Model tests for what the Copies tab saves: prices are exact, a copy or part
// edit sends back every stored fact the form does not show, a copy on loan
// stays lent, and what became of a copy reads back the way it was written.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  entryPoints: [source + 'entry/copies-model.ts'],
  bundle: true,
  write: false,
  format: 'esm',
  platform: 'neutral',
});
const model = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

// Prices are read as text: no rounding, no floating-point drift.
{
  assert.deepEqual(model.parsePrice('19.99', 'USD'), {
    ok: true,
    value: { currency: 'USD', minor_units: 1999 },
  });
  assert.deepEqual(
    model.parsePrice('0.29', 'usd'),
    { ok: true, value: { currency: 'USD', minor_units: 29 } },
    'lower-case codes are accepted',
  );
  assert.deepEqual(model.parsePrice('2400', 'JPY'), {
    ok: true,
    value: { currency: 'JPY', minor_units: 2400 },
  });
  assert.deepEqual(
    model.parsePrice('5', 'KWD'),
    { ok: true, value: { currency: 'KWD', minor_units: 5000 } },
    'three-decimal currencies',
  );
  assert.deepEqual(
    model.parsePrice('  ', 'USD'),
    { ok: true, value: null },
    'an empty price is no price',
  );
  for (const [amount, currency] of [
    ['10.555', 'USD'],
    ['24.5', 'JPY'],
    ['-3', 'USD'],
    ['1e3', 'USD'],
    ['12.', 'USD'],
    ['1,000', 'USD'],
  ])
    assert.equal(model.parsePrice(amount, currency).ok, false, `${amount} ${currency} is refused`);
  assert.equal(model.parsePrice('10', 'US').ok, false, 'a currency code has three letters');
  assert.equal(
    model.parsePrice('99999999999999999999', 'USD').ok,
    false,
    'a price too large to store exactly is refused',
  );
  // Showing a stored price and saving it again gives back the same amount.
  for (const money of [
    { currency: 'USD', minor_units: 1999 },
    { currency: 'USD', minor_units: 5 },
    { currency: 'JPY', minor_units: 2400 },
    { currency: 'KWD', minor_units: 1 },
  ]) {
    const text = model.priceText(money);
    assert.deepEqual(
      model.parsePrice(text, money.currency),
      { ok: true, value: money },
      `${text} round-trips`,
    );
  }
  assert.equal(model.priceText({ currency: 'USD', minor_units: 5 }), '0.05');
}

// A first currency guess follows the browser's language.
{
  assert.equal(model.currencyForLanguage('ja-JP'), 'JPY');
  assert.equal(model.currencyForLanguage('de-DE'), 'EUR');
  assert.equal(model.currencyForLanguage('en-GB'), 'GBP');
  assert.equal(
    model.currencyForLanguage('ja'),
    'JPY',
    'a language without a region uses its likely region',
  );
  assert.equal(model.currencyForLanguage(undefined), 'USD');
  assert.equal(model.currencyForLanguage('not a language'), 'USD');
}

const specimen = (more = {}) => ({
  id: 's1',
  label: 'First pressing',
  condition: 'good',
  ownership: { state: 'owned' },
  possession: 'present',
  components: [],
  loans: [],
  private_notes: 'Keep the obi',
  acquisition: {
    date: '2026-09-10',
    source: 'Record shop',
    cost: { currency: 'USD', minor_units: 1999 },
    coordinates: { latitude: 35.6, longitude: 139.7 },
  },
  ...more,
});

// Editing a copy sends back what the form does not show.
{
  const current = specimen();
  const draft = model.copyDraft(current);
  assert.equal(draft.currency, 'USD', 'a stored price keeps its currency');
  const saved = model.copyDetails({ ...draft, notes: 'Keep the obi and the sticker' }, current);
  assert.equal(saved.ok, true);
  assert.deepEqual(
    saved.value.acquisition,
    current.acquisition,
    'purchase facts, including map coordinates, are unchanged',
  );
  assert.equal(saved.value.private_notes, 'Keep the obi and the sticker');
  // The form's coordinates come from the copy as saved now, not as opened.
  const moved = specimen({
    acquisition: { ...current.acquisition, coordinates: { latitude: 1, longitude: 2 } },
  });
  assert.deepEqual(model.copyDetails(draft, moved).value.acquisition.coordinates, {
    latitude: 1,
    longitude: 2,
  });
  // Unticking purchase details removes them, and the page is told to ask.
  const cleared = { ...draft, bought: false };
  assert.equal(model.copyDetails(cleared, current).value.acquisition, null);
  assert.equal(model.removesPurchase(cleared, current), true);
  assert.equal(model.removesPurchase(draft, current), false);
  assert.equal(model.removesPurchase(cleared, specimen({ acquisition: null })), false);
  // A bad price stops the save instead of dropping the price.
  assert.equal(model.copyDetails({ ...draft, price: '19.999' }, current).ok, false);
  assert.equal(
    model.copyDetails({ ...draft, label: '  ' }, current).ok,
    false,
    'a copy needs a name',
  );
}

// A new copy starts with nothing recorded, not even a currency.
{
  const draft = model.copyDraft(undefined);
  assert.equal(draft.currency, '', 'no currency is shown before a price');
  const saved = model.copyDetails({ ...draft, label: ' Spare ' }, undefined);
  assert.deepEqual(saved.value, {
    label: 'Spare',
    condition: 'unknown',
    ownership: 'owned',
    possession: 'present',
    acquisition: null,
    private_notes: null,
  });
  const bought = model.copyDetails(
    { ...draft, label: 'Spare', bought: true, currency: 'JPY', price: '2400', store: '' },
    undefined,
  );
  assert.deepEqual(bought.value.acquisition, {
    date: null,
    source: null,
    cost: { currency: 'JPY', minor_units: 2400 },
    coordinates: null,
  });
}

// A currency is shown only with a price: the first digit fills in the
// usual currency, clearing the price clears it, and a currency the person
// chose or that was saved with the price stays.
{
  assert.equal(model.currencyForPrice('', '', false, 'JPY'), '', 'no price, no currency');
  assert.equal(
    model.currencyForPrice('1', '', false, 'JPY'),
    'JPY',
    'the first digit fills in the usual currency',
  );
  assert.equal(
    model.currencyForPrice('12', 'EUR', false, 'JPY'),
    'EUR',
    'a currency already shown is kept',
  );
  assert.equal(
    model.currencyForPrice('', 'JPY', false, 'JPY'),
    '',
    'clearing the price clears a filled-in currency',
  );
  assert.equal(
    model.currencyForPrice('', 'EUR', true, 'JPY'),
    'EUR',
    'a chosen currency stays when the price is cleared',
  );
  assert.equal(model.currencyForPrice('  ', '', false, 'USD'), '', 'spaces are no price');
}

// A copy on loan stays lent until the loan is returned.
{
  const lent = specimen({
    possession: 'lent',
    loans: [{ id: 'l1', contact: 'Sam', lent_at: '2026-09-01', due_at: null, returned_at: null }],
  });
  assert.equal(
    model.copyDetails({ ...model.copyDraft(lent), possession: 'present' }, lent).value.possession,
    'lent',
  );
  assert.equal(model.activeLoan(lent).id, 'l1');
  const back = specimen({
    loans: [
      { id: 'a', contact: 'A', lent_at: '2025-01-01', returned_at: '2025-02-01' },
      { id: 'b', contact: 'B', lent_at: '2026-01-01', returned_at: '2026-02-01' },
    ],
  });
  assert.equal(model.activeLoan(back), undefined);
  assert.deepEqual(
    model.pastLoans(back).map((loan) => loan.id),
    ['b', 'a'],
    'newest loan first',
  );
}

// Parts: the data carrier follows the part without losing its own facts.
{
  const disc = {
    id: 'c1',
    label: 'Disc 1',
    kind: 'optical_disc',
    position: 1,
    carrier: { id: 'k1', label: 'Disc 1', kind: 'optical_disc' },
  };
  assert.deepEqual(
    model.partDetails({ label: 'Disc 1', kind: 'optical_disc', position: '1' }, undefined).value
      .carrier,
    { label: 'Disc 1', kind: 'optical_disc' },
    'a new disc gets a carrier',
  );
  assert.equal(
    model.partDetails({ label: 'Case', kind: 'case', position: '2' }, undefined).value.carrier,
    null,
    'a case has none',
  );
  assert.deepEqual(
    model.partDetails({ label: 'Disc one', kind: 'optical_disc', position: '1' }, disc).value
      .carrier,
    { label: 'Disc one', kind: 'optical_disc' },
    'a carrier named like its part follows a rename',
  );
  const labelled = { ...disc, carrier: { id: 'k1', label: 'MATRIX 123', kind: 'other' } };
  assert.deepEqual(
    model.partDetails({ label: 'Disc one', kind: 'optical_disc', position: '1' }, labelled).value
      .carrier,
    { label: 'MATRIX 123', kind: 'other' },
    'a carrier with its own name and kind keeps both',
  );
  assert.deepEqual(
    model.partDetails({ label: 'Disc one', kind: 'tape', position: '1' }, labelled).value.carrier,
    { label: 'MATRIX 123', kind: 'tape' },
    'changing the part kind changes the carrier kind',
  );
  assert.equal(
    model.partDetails({ label: 'Disc 1', kind: 'case', position: '1' }, disc).value.carrier,
    null,
    'a part that no longer holds data loses its carrier',
  );
  const bare = { ...disc, carrier: null };
  assert.equal(
    model.partDetails({ label: 'Disc 1', kind: 'optical_disc', position: '3' }, bare).value.carrier,
    null,
    'a part saved without a carrier keeps having none',
  );
  for (const position of ['-1', '1.5', '70000', ''])
    assert.equal(
      model.partDetails({ label: 'Disc', kind: 'case', position }, undefined).ok,
      false,
      `position ${position} is refused`,
    );
  assert.equal(
    model.nextPosition(specimen({ components: [disc, { ...disc, id: 'c2', position: 4 }] })),
    5,
  );
}

// Part kinds: the type's own, the current kind kept, and data-holding kinds
// only when imported files belong to the part.
{
  const all = [
    { id: 'cartridge', label: 'Cartridge' },
    { id: 'optical_disc', label: 'Disc' },
    { id: 'case', label: 'Case' },
    { id: 'booklet', label: 'Booklet' },
  ];
  const music = [all[1], all[2], all[3]];
  assert.deepEqual(
    model.partKindChoices(music, all).map((kind) => kind.id),
    ['optical_disc', 'case', 'booklet'],
  );
  assert.deepEqual(
    model.partKindChoices(music, all, 'cartridge').map((kind) => kind.id),
    ['optical_disc', 'case', 'booklet', 'cartridge'],
    'an existing kind the type does not list stays choosable',
  );
  assert.deepEqual(
    model.partKindChoices(music, all, 'optical_disc', true).map((kind) => kind.id),
    ['optical_disc'],
  );
  const item = {
    captures: [{ association: { carrier_id: 'k1' } }],
    assets: [{ subject: { kind: 'component', component_id: 'c2' } }],
  };
  assert.deepEqual(model.partUse(item, { id: 'c1', carrier: { id: 'k1' } }), {
    files: true,
    attachments: false,
  });
  assert.deepEqual(model.partUse(item, { id: 'c2', carrier: null }), {
    files: false,
    attachments: true,
  });
  assert.deepEqual(model.partUse(item, { id: 'c3', carrier: null }), {
    files: false,
    attachments: false,
  });
}

// What became of a copy is one line of text that reads back as written.
{
  assert.equal(model.goneReason('sold', ''), 'Sold');
  assert.equal(model.goneReason('given', ' to my sister '), 'Given away: to my sister');
  assert.equal(model.goneReason('other', 'Water damage'), 'Water damage');
  for (const reason of [
    'Sold',
    'Sold: to a friend',
    'Given away: to my sister',
    'Lost',
    'Lost: on the train',
    'Water damage',
    'Soldier figure swap',
  ])
    assert.equal(
      model.goneReason(...Object.values(model.readGoneReason(reason))),
      reason,
      `${reason} reads back unchanged`,
    );
  assert.deepEqual(
    model.goneCommand({ way: 'sold', date: '2026-09-12', details: '', possession: 'present' })
      .value,
    { date: '2026-09-12', reason: 'Sold', possession: 'elsewhere' },
  );
  assert.equal(
    model.goneCommand({ way: 'lost', date: '2026-09-12', details: '', possession: 'present' }).value
      .possession,
    'unknown',
  );
  assert.equal(
    model.goneCommand({
      way: 'other',
      date: '2026-09-12',
      details: 'Kept for parts',
      possession: 'present',
    }).value.possession,
    'present',
    '"something else" uses the chosen place',
  );
  assert.equal(
    model.goneCommand({ way: 'other', date: '2026-09-12', details: ' ', possession: 'present' }).ok,
    false,
    '"something else" needs words',
  );
  // Correcting opens with what was recorded.
  const gone = specimen({
    ownership: { state: 'disposed', date: '2026-09-12', reason: 'Given away: to my sister' },
    possession: 'elsewhere',
  });
  assert.deepEqual(model.goneDraft(gone, '2026-11-01'), {
    way: 'given',
    details: 'to my sister',
    date: '2026-09-12',
    possession: 'elsewhere',
  });
  assert.equal(model.goneDraft(specimen(), '2026-11-01').date, '2026-11-01');
}

// Summary lines say only what was recorded.
{
  assert.equal(model.copySummary(specimen({ condition: 'unknown' })), '');
  assert.equal(
    model.copySummary(
      specimen({ condition: 'sealed', ownership: { state: 'borrowed' }, possession: 'elsewhere' }),
    ),
    'Sealed · Borrowed · Somewhere else',
  );
  assert.match(model.formatDay('2026-09-10'), /2026/);
  assert.equal(model.formatDay('not a day'), 'not a day');
}
// Only downloads are listed under "Bought as files"; rips belong to copies.
{
  const none = { item_id: 'i', specimen_id: null, component_id: null, carrier_id: null };
  const download = { association: none, purchase: null };
  const rip = { association: { ...none, specimen_id: 's', carrier_id: 'k' }, purchase: null };
  assert.equal(
    model.boughtAsFiles({ digital_audio: true, specimens: [] }, download),
    true,
    'a download is listed',
  );
  assert.equal(
    model.boughtAsFiles({ digital_audio: false, specimens: [] }, download),
    true,
    'a game bought as files is listed',
  );
  assert.equal(
    model.boughtAsFiles({ digital_audio: false, specimens: [{}] }, download),
    false,
    'an import that made the entry its own copy is a rip',
  );
  assert.equal(
    model.boughtAsFiles({ digital_audio: true, specimens: [{}] }, rip),
    false,
    'a rip linked to a copy is not listed',
  );
  assert.equal(
    model.boughtAsFiles(
      { digital_audio: false, specimens: [{}] },
      {
        ...rip,
        purchase: {
          store: 'Shop',
          date: null,
          cost: null,
          source_url: null,
          order_reference: null,
        },
      },
    ),
    true,
    'recorded purchase details stay visible',
  );
}

// Each form sends the revision it opened on, not the page's newer one.
{
  const form = model.openForm({ kind: 'copy', draft: { label: 'A' } }, 4);
  assert.deepEqual(
    model.withRevision(form, { details: 1 }),
    { expected_revision: 4, details: 1 },
    'a form opened on revision 4 names 4 even after the page moves on',
  );
  assert.equal(model.formChanged(form), false);
  assert.equal(model.formChanged({ ...form, draft: { label: 'B' } }), true);
  const kept = model.keepAfterClash(form, 7);
  assert.equal(
    model.withRevision(kept, {}).expected_revision,
    7,
    'keeping what was typed after a clash saves onto the newer version',
  );
  assert.equal(form.revision, 4, 'the original form is not changed');
}

// Decimal commas are read exactly; thousands separators are refused with a reason.
{
  assert.deepEqual(model.parsePrice('19,99', 'EUR'), {
    ok: true,
    value: { currency: 'EUR', minor_units: 1999 },
  });
  assert.deepEqual(model.parsePrice('5,5', 'EUR'), {
    ok: true,
    value: { currency: 'EUR', minor_units: 550 },
  });
  const thousands = model.parsePrice('1,000', 'JPY');
  assert.equal(thousands.ok, false);
  assert.match(thousands.message, /thousands/);
  assert.equal(model.parsePrice('1.234,56', 'EUR').ok, false);
  assert.match(model.parsePrice('abc', 'USD').message, /number/);
}

// Deleting a copy is refused while it is lent or while files or attachments
// belong to it, for the copy itself and for any of its parts; another copy's
// files don't stop it. What goes with it is listed.
{
  const parts = [
    {
      id: 'c1',
      label: 'Disc 1',
      kind: 'optical_disc',
      position: 1,
      carrier: { id: 'k1', label: 'Disc 1', kind: 'optical_disc' },
    },
  ];
  const copy = specimen({
    components: parts,
    loans: [{ id: 'l1', contact: 'Sam', lent_at: '2026-09-01', returned_at: '2026-09-02' }],
  });
  const none = { captures: [], assets: [] };
  const free = model.copyDeletion(none, copy);
  assert.equal(free.blocked, null);
  assert.equal(free.goes.length, 4, 'parts, loans, purchase details and the note');
  assert.equal(
    model.copyDeletion(
      none,
      specimen({ components: [], loans: [], acquisition: null, private_notes: null }),
    ).goes.length,
    0,
  );
  for (const [why, item, value] of [
    [
      'lent',
      none,
      specimen({
        loans: [{ id: 'l2', contact: 'Alex', lent_at: '2026-09-03' }],
        possession: 'lent',
      }),
    ],
    ['files on the copy', { captures: [{ association: { specimen_id: 's1' } }], assets: [] }, copy],
    ['files on a part', { captures: [{ association: { component_id: 'c1' } }], assets: [] }, copy],
    ['files on a carrier', { captures: [{ association: { carrier_id: 'k1' } }], assets: [] }, copy],
    [
      'attachment on the copy',
      { captures: [], assets: [{ subject: { kind: 'specimen', specimen_id: 's1' } }] },
      copy,
    ],
    [
      'attachment on a part',
      { captures: [], assets: [{ subject: { kind: 'component', component_id: 'c1' } }] },
      copy,
    ],
  ])
    assert.ok(model.copyDeletion(item, value).blocked, `refused: ${why}`);
  assert.equal(
    model.copyDeletion(
      {
        captures: [{ association: { specimen_id: 's2', component_id: 'c9' } }],
        assets: [{ subject: { kind: 'specimen', specimen_id: 's2' } }],
      },
      copy,
    ).blocked,
    null,
    "another copy's files and attachments",
  );
}

// Undoing a disposal sends the kept state back untouched; only an older
// record without it sends what the person chose.
{
  const kept = specimen({
    ownership: {
      state: 'disposed',
      date: '2026-09-12',
      reason: 'Sold',
      before: { ownership: 'borrowed', possession: 'elsewhere' },
    },
    possession: 'elsewhere',
  });
  const older = specimen({
    ownership: { state: 'disposed', date: '2026-09-12', reason: 'Sold' },
    possession: 'elsewhere',
  });
  const draft = { ownership: 'owned', possession: 'present' };
  assert.equal(model.undoNeedsHolding(kept), false);
  assert.deepEqual(model.undoCommand(kept, model.emptyUndoDraft), { ok: true, value: {} });
  assert.equal(model.undoNeedsHolding(older), true);
  assert.deepEqual(model.undoCommand(older, draft), { ok: true, value: draft });
  // An older record needs both chosen; the form starts with neither.
  assert.equal(model.undoCommand(older, model.emptyUndoDraft).ok, false);
  assert.equal(model.undoCommand(older, { ...model.emptyUndoDraft, ownership: 'owned' }).ok, false);
  assert.equal(model.undoNeedsHolding(specimen()), false, 'a copy that is not gone');
}
console.log('Copies model tests passed');
