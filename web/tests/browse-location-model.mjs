// Model tests for the app's addresses: a copied link opens the same view, and
// a hand-edited or old address falls back to something that works.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadSource } from './support/load-source.mjs';
const { readLocation, browseUrl, placeOf } = await loadSource('shell/browse-location');
const at = (url) => readLocation(new URL(url, 'https://collector.example'));

test('a shared link opens the same view it was copied from', () => {
  for (const url of [
    '/',
    // Sorts and filters every type offers; a type's own ones are known only once it registers.
    '/?collection=c1&search=blue&sort=recently_added&filter=wishlist&item=i1',
    '/review?collection=c1&reason=no_match&system=snes&tab=polish',
    '/review?tab=progress&intake=k1&ingest=g1&attention=all',
    '/imports?attach=i9',
    '/lists?list=l1',
    '/library-care/music-preparation?opus_bitrate_kbps=96&attention=all',
    '/activity',
    '/entry/i1/tracks?from=review&queue=q1&collection=c1',
    '/settings/music/storage?collection=c1',
  ])
    assert.equal(browseUrl(at(url)), url, url);
});

test('unknown values fall back to defaults instead of reaching the server', () => {
  const view = at('/?sort=drop_table&filter=everything&opus_bitrate_kbps=999');
  assert.equal(view.sort, 'title');
  assert.equal(view.filter, 'all');
  assert.equal(view.preparationPreset, 'flac');
  assert.equal(at('/nowhere').page, 'library');
  assert.equal(at('/entry').page, 'library', 'an entry address without an id opens the Library');
  assert.equal(
    at('/entry/%E0%A4%A').item,
    '%E0%A4%A',
    'a malformed escape is kept as written instead of failing',
  );
});

test('filters that belong to one page are not carried onto another', () => {
  const review = at('/review?reason=no_match&system=snes&tab=polish&intake=k1');
  assert.equal(browseUrl({ ...review, page: 'library' }), '/');
  const imports = at('/imports?attach=i9');
  assert.equal(browseUrl({ ...imports, page: 'metadata' }), '/review');
});

test('old addresses still open their page', () => {
  assert.equal(
    browseUrl(at('/library-care/metadata?reason=lookup_failed')),
    '/review?reason=lookup_failed',
  );
  assert.equal(browseUrl(at('/review/')), '/review', 'a trailing slash is ignored');
});

test('an entry opened from Review stays under Review in the sidebar', () => {
  assert.equal(placeOf(at('/entry/i1?from=review')), 'metadata');
  assert.equal(placeOf(at('/entry/i1')), 'library');
  assert.equal(placeOf(at('/activity')), 'settings');
});

test('Library Credits view addresses round-trip and do not leak onto other pages', () => {
  const url = '/?collection=c1&view=credits&role=producer&person=musicbrainz%3A123';
  const parsed = at(url);
  assert.equal(parsed.view, 'credits');
  assert.equal(parsed.role, 'producer');
  assert.equal(parsed.person, 'musicbrainz:123');
  assert.equal(browseUrl(parsed), url);
  assert.equal(browseUrl({ ...parsed, page: 'metadata' }), '/review?collection=c1');
});
