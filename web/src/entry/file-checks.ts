import type { components } from '../generated/api';

// Which expert file checks an import offers (Files tab → Expert checks),
// worked out from the checks the server lists for the entry, never from
// the entry's type. A type whose checks this page doesn't know gets none.
// Tested by tests/file-checks-model.mjs.

type Capability = components['schemas']['CapabilityAffordance'];
type File = { name: string };
export type CheckFocus = 'structure' | 'accuraterip' | 'files';

// The checks this page can run, by the server's check id, with the words
// for choosing one.
export const checkLabels: Record<string, string> = {
  'org.junk.music.import-analysis': 'Analyze digital audio',
  'org.junk.games.cd-audio': 'Inspect game CD audio',
  'org.junk.games.hash': 'Hash game data',
  'org.junk.games.inspect-ines': 'Inspect iNES structure',
  'org.junk.games.hash-tracks': 'Hash raw 2352-byte tracks',
  'org.junk.games.catalog-verification': 'Compare with a DAT snapshot',
  'org.junk.music.cd-structure': 'Inspect CD structure',
  'org.junk.music.accuraterip-verification': 'Verify audio with AccurateRip',
};
const digitalAnalysis = 'org.junk.music.import-analysis';
// AccurateRip's Check now is on the import's card, not in this list.
const runElsewhere = new Set(['org.junk.music.accuraterip-verification']);
// The check a focused opening starts on, first one the entry has.
const structureChecks = ['org.junk.music.cd-structure', 'org.junk.games.cd-audio'];
// The check chosen when nothing else says which, first one offered.
const usualChecks = ['org.junk.games.hash', 'org.junk.music.cd-structure'];
// Catalogs a check compares against, by the provider that holds them.
const catalogProviders: Record<string, string> = {
  'org.junk.games.catalog-verification': 'org.junk.providers.local-dat',
  'org.junk.music.accuraterip-verification': 'org.junk.providers.accuraterip',
};

// Loose digital audio files with no disc layout (no .cue or .toc).
export function looseDigitalAudio(files: File[]): boolean {
  return (
    files.some((file) => /\.(wav|flac|mp3)$/i.test(file.name)) &&
    !files.some((file) => /\.(cue|toc)$/i.test(file.name))
  );
}
// Whether the entry has any check this page can run.
export function hasFileChecks(capabilities: Capability[]): boolean {
  return capabilities.some((value) => value.id in checkLabels);
}
// The checks offered for one import's files.
export function offeredChecks(capabilities: Capability[], files: File[]): Capability[] {
  const digital = looseDigitalAudio(files);
  return capabilities.filter(
    (value) =>
      value.id in checkLabels &&
      !runElsewhere.has(value.id) &&
      (value.id !== digitalAnalysis || digital),
  );
}
// The check selected when the import's checks open: the focused one, else
// the one chosen last time if still offered, else the usual one, else the
// first that can run.
export function firstCheck(
  capabilities: Capability[],
  files: File[],
  focus?: CheckFocus,
  saved?: unknown,
): string {
  const has = (id: string) => capabilities.some((value) => value.id === id);
  if (focus === 'files') return has(digitalAnalysis) ? digitalAnalysis : '';
  if (focus) return structureChecks.find(has) ?? '';
  const offered = offeredChecks(capabilities, files);
  const offers = (id: string) => offered.some((value) => value.id === id);
  if (typeof saved === 'string' && offers(saved)) return saved;
  const usual = [...(looseDigitalAudio(files) ? [digitalAnalysis] : []), ...usualChecks].find(
    offers,
  );
  return usual ?? offered.find((value) => value.availability.state === 'available')?.id ?? '';
}
// The catalog providers whose snapshots the entry's checks compare against.
export function catalogSnapshotProviders(capabilities: Capability[]): string[] {
  return [
    ...new Set(
      capabilities.flatMap((value) =>
        catalogProviders[value.id] ? [catalogProviders[value.id]] : [],
      ),
    ),
  ];
}
