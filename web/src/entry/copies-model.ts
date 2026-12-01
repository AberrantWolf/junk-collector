import type { components } from '../generated/api';

// What the Copies tab saves, kept free of React so it can be tested alone.
// Each function turns what a person typed into the request body, and keeps
// every stored fact the form does not show (map coordinates of a purchase,
// a part's own data carrier) exactly as it was. Owned by chunk E3.

type S = components['schemas'];
type Item = S['PresentedItem'];
type Specimen = S['PresentedSpecimen'];
type Component = S['Component'];
type Loan = S['Loan'];
export type Money = S['Money'];
export type Condition = S['Condition'];
export type Ownership = S['ActiveOwnership'];
export type Possession = S['Possession'];
export type ReturnedPossession = S['ReturnedPossession'];
export type PartKind = S['ComponentKind'];
type CarrierKind = S['CarrierKind'];
type Choice<Id extends string> = { id: Id; label: string };
export type Result<T> = { ok: true; value: T } | { ok: false; message: string };

// ---- Money -------------------------------------------------------------

// How many digits after the decimal point a currency uses (JPY 0, USD 2).
// An unknown code counts as 2, the most common.
export function currencyDigits(currency: string): number {
  try {
    return (
      new Intl.NumberFormat('en', { style: 'currency', currency }).resolvedOptions()
        .maximumFractionDigits ?? 2
    );
  } catch {
    return 2;
  }
}
export function validCurrency(code: string): boolean {
  if (!/^[A-Z]{3}$/.test(code)) return false;
  try {
    new Intl.NumberFormat('en', { style: 'currency', currency: code });
    return true;
  } catch {
    return false;
  }
}
// A typed price as whole minor units (cents, yen). Read as text, never as a
// floating-point number, so 19.99 is exactly 1999. Empty means no price.
// A single comma with no point is a decimal comma, as in 19,99.
export function parsePrice(amount: string, currency: string): Result<Money | null> {
  const typed = amount.trim();
  if (!typed) return { ok: true, value: null };
  const code = currency.trim().toUpperCase();
  if (!validCurrency(code))
    return { ok: false, message: 'Enter a three-letter currency code, such as USD, EUR or JPY.' };
  const comma = typed.includes(',');
  const text = /^\d+,\d+$/.test(typed) ? typed.replace(',', '.') : typed;
  const digits = currencyDigits(code);
  const pattern = digits ? new RegExp(`^\\d+(?:\\.\\d{1,${digits}})?$`) : /^\d+$/;
  if (!pattern.test(text)) {
    if (comma)
      return {
        ok: false,
        message: `Write the price without thousands separators, such as ${digits ? '1234.50' : '1234'}.`,
      };
    if (!/^\d+(?:\.\d+)?$/.test(text))
      return {
        ok: false,
        message: digits
          ? 'Write the price as a number, such as 19.99.'
          : 'Write the price as a whole number, such as 2400.',
      };
    return {
      ok: false,
      message: digits
        ? `A price in ${code} has at most ${digits} digits after the point.`
        : `A price in ${code} is a whole number.`,
    };
  }
  const [whole, part = ''] = text.split('.');
  const minor = Number(whole) * 10 ** digits + Number(part.padEnd(digits, '0') || '0');
  if (!Number.isSafeInteger(minor)) return { ok: false, message: 'That price is too large.' };
  return { ok: true, value: { currency: code, minor_units: minor } };
}
// A stored price as the text a form shows, so saving it again gives back
// the same minor units.
export function priceText(money: Money | null | undefined): string {
  if (!money) return '';
  const digits = currencyDigits(money.currency);
  const sign = money.minor_units < 0 ? '-' : '';
  const units = String(Math.abs(money.minor_units)).padStart(digits + 1, '0');
  return digits ? `${sign}${units.slice(0, -digits)}.${units.slice(-digits)}` : `${sign}${units}`;
}
export function formatPrice(money: Money): string {
  try {
    return new Intl.NumberFormat(undefined, { style: 'currency', currency: money.currency }).format(
      Number(priceText(money)),
    );
  } catch {
    return `${priceText(money)} ${money.currency}`;
  }
}
// A first guess at someone's currency from their browser's language, used
// until they type one. Euro countries share one entry.
const euro = [
  'AT',
  'BE',
  'CY',
  'DE',
  'EE',
  'ES',
  'FI',
  'FR',
  'GR',
  'HR',
  'IE',
  'IT',
  'LT',
  'LU',
  'LV',
  'MT',
  'NL',
  'PT',
  'SI',
  'SK',
];
const regionCurrencies: Record<string, string> = {
  US: 'USD',
  GB: 'GBP',
  JP: 'JPY',
  CA: 'CAD',
  AU: 'AUD',
  NZ: 'NZD',
  CH: 'CHF',
  SE: 'SEK',
  NO: 'NOK',
  DK: 'DKK',
  PL: 'PLN',
  CZ: 'CZK',
  HU: 'HUF',
  KR: 'KRW',
  CN: 'CNY',
  TW: 'TWD',
  HK: 'HKD',
  SG: 'SGD',
  IN: 'INR',
  BR: 'BRL',
  MX: 'MXN',
  ZA: 'ZAR',
  IL: 'ILS',
  TR: 'TRY',
  ...Object.fromEntries(euro.map((region) => [region, 'EUR'])),
};
// The currency to show beside a price as it is typed. A currency is only
// shown with a price: typing the first digit fills in the person's usual
// currency, and clearing the price clears it again, unless they typed or
// chose the currency themselves.
export function currencyForPrice(
  amount: string,
  currency: string,
  chosen: boolean,
  usual: string,
): string {
  if (!amount.trim()) return chosen ? currency : '';
  return currency.trim() ? currency : usual;
}
export function currencyForLanguage(language: string | undefined): string {
  try {
    const region = language ? new Intl.Locale(language).maximize().region : undefined;
    return (region && regionCurrencies[region]) || 'USD';
  } catch {
    return 'USD';
  }
}

// ---- Words -------------------------------------------------------------

export const conditions: Choice<Condition>[] = [
  { id: 'unknown', label: 'Not recorded' },
  { id: 'sealed', label: 'Sealed' },
  { id: 'excellent', label: 'Excellent' },
  { id: 'good', label: 'Good' },
  { id: 'fair', label: 'Fair' },
  { id: 'poor', label: 'Poor' },
  { id: 'incomplete', label: 'Incomplete' },
];
export const ownerships: Choice<Ownership>[] = [
  { id: 'owned', label: 'Owned' },
  { id: 'borrowed', label: 'Borrowed from someone' },
  { id: 'unknown', label: 'Not sure' },
];
export const whereabouts: Choice<ReturnedPossession>[] = [
  { id: 'present', label: 'In the collection' },
  { id: 'elsewhere', label: 'Somewhere else' },
  { id: 'unknown', label: 'Not sure where' },
];
const label = <Id extends string>(choices: Choice<Id>[], id: Id) =>
  choices.find((choice) => choice.id === id)?.label ?? id.replaceAll('_', ' ');
const conditionLabel = (value: Condition) => label(conditions, value);
const possessionLabel = (value: Possession) =>
  value === 'lent' ? 'Lent out' : label(whereabouts, value);
// A day such as 2026-09-10 in the reader's own style. Kept as the day it
// names, whatever the time zone.
export function formatDay(day: string): string {
  const [year, month, date] = day.split('-').map(Number);
  if (!year || !month || !date) return day;
  return new Date(year, month - 1, date).toLocaleDateString(undefined, {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
  });
}
// One line under a copy's name: only what was recorded.
export function copySummary(specimen: Specimen): string {
  const facts: string[] = [];
  if (specimen.condition !== 'unknown') facts.push(conditionLabel(specimen.condition));
  if (specimen.ownership.state === 'borrowed') facts.push('Borrowed');
  if (
    specimen.ownership.state !== 'disposed' &&
    specimen.possession !== 'present' &&
    specimen.possession !== 'lent'
  )
    facts.push(possessionLabel(specimen.possession));
  return facts.join(' · ');
}

// ---- Saving --------------------------------------------------------------

// A form remembers the entry revision it was opened on and sends that, so a
// draft made from an older version gets a clash instead of overwriting a
// change saved since (in another tab, or by another form on this page).
export type Opened<F> = F & { revision: number; initial: string };
export function openForm<F extends { draft: unknown }>(form: F, revision: number): Opened<F> {
  return { ...form, revision, initial: JSON.stringify(form.draft) };
}
// After a clash the person may keep what they typed: the form moves onto the
// newer version, and saving again names that version.
export function keepAfterClash<F extends { revision: number }>(form: F, latest: number): F {
  return { ...form, revision: latest };
}
export function withRevision(form: { revision: number }, value: object) {
  return { expected_revision: form.revision, ...value };
}
export const formChanged = (form: { draft: unknown; initial: string }) =>
  JSON.stringify(form.draft) !== form.initial;

// ---- Copies ------------------------------------------------------------

export type CopyDraft = {
  label: string;
  condition: Condition;
  ownership: Ownership;
  possession: Possession;
  bought: boolean;
  date: string;
  store: string;
  currency: string;
  price: string;
  notes: string;
};
export function copyDraft(specimen: Specimen | undefined): CopyDraft {
  if (!specimen)
    return {
      label: '',
      condition: 'unknown',
      ownership: 'owned',
      possession: 'present',
      bought: false,
      date: '',
      store: '',
      currency: '',
      price: '',
      notes: '',
    };
  const acquisition = specimen.acquisition;
  return {
    label: specimen.label,
    condition: specimen.condition,
    ownership: specimen.ownership.state === 'disposed' ? 'unknown' : specimen.ownership.state,
    possession: specimen.possession,
    bought: !!acquisition,
    date: acquisition?.date || '',
    store: acquisition?.source || '',
    currency: acquisition?.cost?.currency || '',
    price: priceText(acquisition?.cost),
    notes: specimen.private_notes || '',
  };
}
export const activeLoan = (specimen: Specimen): Loan | undefined =>
  specimen.loans?.find((loan) => !loan.returned_at);
export const pastLoans = (specimen: Specimen): Loan[] =>
  (specimen.loans || [])
    .filter((loan) => loan.returned_at)
    .sort((a, b) => b.lent_at.localeCompare(a.lent_at));
// The body for creating or editing a copy. `current` is the copy as saved
// now (not as it was when the form opened), so a fact the form does not show
// is sent back unchanged.
export function copyDetails(draft: CopyDraft, current?: Specimen): Result<S['SpecimenDetails']> {
  const name = draft.label.trim();
  if (!name) return { ok: false, message: 'Give the copy a name.' };
  let acquisition: S['Acquisition'] | null = null;
  if (draft.bought) {
    const price = parsePrice(draft.price, draft.currency);
    if (!price.ok) return price;
    acquisition = {
      date: draft.date || null,
      source: draft.store.trim() || null,
      cost: price.value,
      coordinates: current?.acquisition?.coordinates ?? null,
    };
  }
  // A copy on loan stays lent until the loan is returned.
  const possession: Possession =
    current && activeLoan(current)
      ? 'lent'
      : draft.possession === 'lent'
        ? 'present'
        : draft.possession;
  return {
    ok: true,
    value: {
      label: name,
      condition: draft.condition,
      ownership: draft.ownership,
      possession,
      acquisition,
      private_notes: draft.notes.trim() ? draft.notes : null,
    },
  };
}
// Unticking "Bought" on a copy that has purchase details deletes them; the
// page asks first.
export const removesPurchase = (draft: CopyDraft, current?: Specimen) =>
  !!current?.acquisition && !draft.bought;

// ---- Parts -------------------------------------------------------------

const dataCarriers: Partial<Record<PartKind, CarrierKind>> = {
  cartridge: 'cartridge',
  optical_disc: 'optical_disc',
  tape: 'tape',
  memory_card: 'card',
  other_data: 'other',
};
// A part that holds data (a disc, a cartridge) has a data carrier: the thing
// imported files can be linked to. The server refuses one on a case or booklet.
const holdsData = (kind: PartKind) => kind in dataCarriers;
export type PartDraft = { label: string; kind: PartKind; position: string };
export function partDraft(
  component: Component | undefined,
  kinds: Choice<PartKind>[],
  next: number,
): PartDraft {
  return component
    ? { label: component.label, kind: component.kind, position: String(component.position) }
    : { label: '', kind: kinds[0]?.id ?? 'other_physical', position: String(next) };
}
export function nextPosition(specimen: Specimen): number {
  return specimen.components.reduce((max, component) => Math.max(max, component.position), 0) + 1;
}
// The body for adding or editing a part. The carrier follows the part:
// a new part that holds data gets one named like the part. An existing
// carrier keeps its own name and kind unless they simply followed the part,
// and an existing part saved without a carrier keeps having none.
export function partDetails(draft: PartDraft, current?: Component): Result<S['ComponentDetails']> {
  const name = draft.label.trim();
  if (!name) return { ok: false, message: 'Give the part a name.' };
  const position = /^\d+$/.test(draft.position.trim()) ? Number(draft.position) : NaN;
  if (!Number.isInteger(position) || position < 0 || position > 65535)
    return { ok: false, message: 'Position is a whole number from 0 to 65535.' };
  let carrier: S['CarrierDetails'] | null = null;
  if (holdsData(draft.kind)) {
    const kindChanged = !!current && current.kind !== draft.kind;
    const old = current?.carrier;
    if (old)
      carrier = {
        label: old.label === current!.label ? name : old.label,
        kind: kindChanged ? dataCarriers[draft.kind]! : old.kind,
      };
    else if (!current || kindChanged) carrier = { label: name, kind: dataCarriers[draft.kind]! };
  }
  return { ok: true, value: { label: name, kind: draft.kind, position, carrier } };
}
// What stops a part being removed or losing its carrier: imported files or
// attachments that point at it.
export function partUse(
  item: Item,
  component: Component,
): { files: boolean; attachments: boolean } {
  const carrier = component.carrier?.id;
  return {
    files: item.captures.some(
      (capture) =>
        capture.association.component_id === component.id ||
        (!!carrier && capture.association.carrier_id === carrier),
    ),
    attachments: item.assets.some(
      (asset) => asset.subject.kind === 'component' && asset.subject.component_id === component.id,
    ),
  };
}
// Part kinds to offer: the collection type's own, plus the part's current
// kind when the type does not list it, so opening the form never changes it.
// A part whose carrier holds imported files keeps a kind that holds data.
export function partKindChoices(
  typeKinds: Choice<PartKind>[],
  allKinds: Choice<PartKind>[],
  current?: PartKind,
  mustHoldData = false,
): Choice<PartKind>[] {
  const choices =
    current && !typeKinds.some((kind) => kind.id === current)
      ? [
          ...typeKinds,
          allKinds.find((kind) => kind.id === current) ?? {
            id: current,
            label: current.replaceAll('_', ' '),
          },
        ]
      : typeKinds;
  return mustHoldData ? choices.filter((kind) => holdsData(kind.id)) : choices;
}

// ---- Copies that are gone ---------------------------------------------

export type GoneWay = 'sold' | 'given' | 'lost' | 'other';
export const goneWays: { id: GoneWay; label: string; possession?: ReturnedPossession }[] = [
  { id: 'sold', label: 'Sold', possession: 'elsewhere' },
  { id: 'given', label: 'Given away', possession: 'elsewhere' },
  { id: 'lost', label: 'Lost', possession: 'unknown' },
  { id: 'other', label: 'Something else' },
];
export type GoneDraft = {
  way: GoneWay;
  date: string;
  details: string;
  possession: ReturnedPossession;
};
// The stored reason is one line of text: "Sold", or "Sold: to a friend".
export function goneReason(way: GoneWay, details: string): string {
  const text = details.trim();
  const named = goneWays.find((value) => value.id === way && way !== 'other');
  return named ? (text ? `${named.label}: ${text}` : named.label) : text;
}
export function readGoneReason(reason: string): { way: GoneWay; details: string } {
  for (const way of goneWays) {
    if (way.id === 'other') continue;
    if (reason === way.label) return { way: way.id, details: '' };
    if (reason.startsWith(`${way.label}: `))
      return { way: way.id, details: reason.slice(way.label.length + 2) };
  }
  return { way: 'other', details: reason };
}
export function goneDraft(specimen: Specimen, today: string): GoneDraft {
  if (specimen.ownership.state === 'disposed') {
    const { way, details } = readGoneReason(specimen.ownership.reason);
    return {
      way,
      details,
      date: specimen.ownership.date,
      possession: specimen.possession === 'lent' ? 'unknown' : specimen.possession,
    };
  }
  return { way: 'sold', details: '', date: today, possession: 'elsewhere' };
}
export function goneCommand(draft: GoneDraft): Result<S['DisposeSpecimenCommand']> {
  if (!draft.date) return { ok: false, message: 'Enter the date.' };
  const reason = goneReason(draft.way, draft.details);
  if (!reason) return { ok: false, message: 'Say what happened to the copy.' };
  return {
    ok: true,
    value: {
      date: draft.date,
      reason,
      possession: goneWays.find((way) => way.id === draft.way)?.possession ?? draft.possession,
    },
  };
}

// Undoing a record that a copy is gone restores how it was held before. A
// record made before that was kept needs the person to say it.
// Its fields start empty: nothing is recorded that the person didn't choose.
export type UndoDraft = { ownership: Ownership | ''; possession: ReturnedPossession | '' };
export const emptyUndoDraft: UndoDraft = { ownership: '', possession: '' };
export const undoNeedsHolding = (specimen: Specimen) =>
  specimen.ownership.state === 'disposed' && !specimen.ownership.before;
export function undoCommand(
  specimen: Specimen,
  draft: UndoDraft,
): Result<S['UndoDisposalCommand']> {
  if (!undoNeedsHolding(specimen)) return { ok: true, value: {} };
  if (!draft.ownership || !draft.possession)
    return { ok: false, message: 'Choose whether you own it and where it is.' };
  return { ok: true, value: { ownership: draft.ownership, possession: draft.possession } };
}

// ---- Deleting a copy ---------------------------------------------------

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
// What deleting a copy's record takes with it, and why it can't be deleted
// now (the server refuses the same). Imported files, attachments and other
// copies are never deleted with it.
export function copyDeletion(
  item: Pick<Item, 'captures' | 'assets'>,
  specimen: Specimen,
): { blocked: string | null; goes: string[] } {
  const parts = new Set(specimen.components.map((component) => component.id));
  const carriers = new Set(
    specimen.components.flatMap((component) => (component.carrier ? [component.carrier.id] : [])),
  );
  const files = item.captures.some(
    ({ association: a }) =>
      a.specimen_id === specimen.id ||
      (!!a.component_id && parts.has(a.component_id)) ||
      (!!a.carrier_id && carriers.has(a.carrier_id)),
  );
  const attachments = item.assets.some(
    (asset) =>
      (asset.subject.kind === 'specimen' && asset.subject.specimen_id === specimen.id) ||
      (asset.subject.kind === 'component' && parts.has(asset.subject.component_id)),
  );
  const blocked = activeLoan(specimen)
    ? 'It is lent out. Mark it as returned first, so you don’t lose track of who has it.'
    : files
      ? 'Imported files belong to it. Delete them on the Files tab, which can delete this copy with them.'
      : attachments
        ? 'Attachments belong to it or its parts. Delete them on the Attachments tab first.'
        : null;
  const loans = specimen.loans?.length ?? 0;
  const goes = [
    specimen.components.length > 0 && count(specimen.components.length, 'part', 'parts'),
    loans > 0 && count(loans, 'past loan', 'past loans'),
    !!specimen.acquisition && 'its purchase details',
    !!specimen.private_notes && 'its private note',
  ].filter((value): value is string => !!value);
  return { blocked, goes };
}

// ---- Imports bought as files -------------------------------------------

type Capture = S['PresentedCapture'];
export const purchaseRecorded = (purchase?: S['DigitalPurchase'] | null) =>
  !!purchase &&
  Object.values(purchase).some((value) => value !== null && value !== undefined && value !== '');
// Whether an import is files someone could have bought (a download), whose
// purchase belongs on the import. A rip of a disc or cartridge belongs to a
// physical copy, and its price is that copy's. An import already holding
// purchase details is always listed, so they stay visible and editable.
export function boughtAsFiles(
  item: Pick<Item, 'digital_audio' | 'specimens'>,
  capture: Pick<Capture, 'association' | 'purchase'>,
): boolean {
  if (purchaseRecorded(capture.purchase)) return true;
  const { specimen_id, component_id, carrier_id } = capture.association;
  if (specimen_id || component_id || carrier_id) return false;
  // Imports of discs and cartridges give the entry its own copy; downloads don't.
  return item.digital_audio || item.specimens.length === 0;
}
