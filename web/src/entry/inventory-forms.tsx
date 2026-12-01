import React, {
  useState,
  useId,
  api,
  isApiRequestError,
  requestErrorMessage,
  collectionType,
  type Choice,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { PriceInputs, rememberCurrency } from './purchase-fields';
import {
  activeLoan,
  copyDeletion,
  emptyUndoDraft,
  undoCommand,
  undoNeedsHolding,
  type UndoDraft,
  formChanged,
  keepAfterClash,
  openForm,
  withRevision,
  type Opened,
  conditions,
  copyDetails,
  copyDraft,
  copySummary,
  formatDay,
  formatPrice,
  goneCommand,
  goneDraft,
  goneWays,
  nextPosition,
  ownerships,
  partDetails,
  partDraft,
  partKindChoices,
  partUse,
  pastLoans,
  removesPurchase,
  whereabouts,
  type CopyDraft,
  type GoneDraft,
  type PartDraft,
  type PartKind,
  type Possession,
  type ReturnedPossession,
} from './copies-model';

// Physical copies of one entry: what each copy is made of, who has it, and
// what became of copies that are gone. Every change names the revision the
// page last saw, so two tabs cannot overwrite each other; a clash keeps the
// open form and asks. Owned by chunk E3.

type Specimen = components['schemas']['PresentedSpecimen'];
type Loan = components['schemas']['Loan'];
type LoanDraft = { contact: string; lentAt: string; dueAt: string };
type ReturnDraft = { returnedAt: string; possession: ReturnedPossession };
// Correcting a recorded loan. An empty return day on a returned loan makes it
// current again (a return recorded by mistake).
type LoanFixDraft = { contact: string; lentAt: string; dueAt: string; returnedAt: string };

type FormProps<D> = {
  draft: D;
  setDraft: (draft: D) => void;
  busy: boolean;
  onSubmit: (event: React.FormEvent) => void;
  onCancel: () => void;
};
const Buttons = ({
  busy,
  onCancel,
  save,
}: {
  busy: boolean;
  onCancel: () => void;
  save: string;
}) => (
  <div className="button-row">
    <button type="button" disabled={busy} onClick={onCancel}>
      Cancel
    </button>
    <button className="primary" disabled={busy}>
      {save}
    </button>
  </div>
);

export function CopyForm({
  draft,
  setDraft,
  specimen,
  busy,
  onSubmit,
  onCancel,
}: FormProps<CopyDraft> & { specimen?: Specimen }) {
  const lent = !!specimen && !!activeLoan(specimen);
  const set = (patch: Partial<CopyDraft>) => setDraft({ ...draft, ...patch });
  return (
    <form
      aria-label={specimen ? `Edit ${specimen.label}` : 'New copy'}
      className="ledger-form"
      onSubmit={onSubmit}
    >
      <h4>{specimen ? `Edit “${specimen.label}”` : 'New copy'}</h4>
      <fieldset disabled={busy}>
        <div className="form-grid">
          <label>
            Name
            <input
              required
              maxLength={4096}
              placeholder="For example: First pressing"
              value={draft.label}
              onChange={(e) => set({ label: e.target.value })}
            />
          </label>
          <label>
            Condition
            <select
              aria-label="Condition"
              value={draft.condition}
              onChange={(e) => set({ condition: e.target.value as CopyDraft['condition'] })}
            >
              {conditions.map((value) => (
                <option value={value.id} key={value.id}>
                  {value.label}
                </option>
              ))}
            </select>
          </label>
          <label>
            Ownership
            <select
              aria-label="Ownership"
              value={draft.ownership}
              onChange={(e) => set({ ownership: e.target.value as CopyDraft['ownership'] })}
            >
              {ownerships.map((value) => (
                <option value={value.id} key={value.id}>
                  {value.label}
                </option>
              ))}
            </select>
          </label>
          {lent ? (
            <p className="form-fact">
              <span>Where is it?</span>Lent out until it is marked as returned.
            </p>
          ) : (
            <label>
              Where is it?
              <select
                aria-label="Where is it?"
                value={draft.possession}
                onChange={(e) => set({ possession: e.target.value as Possession })}
              >
                {whereabouts.map((value) => (
                  <option value={value.id} key={value.id}>
                    {value.label}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
        <label className="inline-check">
          <input
            type="checkbox"
            checked={draft.bought}
            onChange={(e) => set({ bought: e.target.checked })}
          />{' '}
          Purchase details (private)
        </label>
        {draft.bought && (
          <div className="form-grid acquisition-fields">
            <label>
              Store
              <input
                maxLength={4096}
                value={draft.store}
                onChange={(e) => set({ store: e.target.value })}
              />
            </label>
            <label>
              Purchase date
              <input
                type="date"
                value={draft.date}
                onChange={(e) => set({ date: e.target.value })}
              />
            </label>
            <PriceInputs
              currency={draft.currency}
              price={draft.price}
              onCurrency={(currency) => set({ currency })}
              onPrice={(price, currency) => set({ price, currency })}
            />
          </div>
        )}
        <label>
          Private notes
          <textarea
            maxLength={4096}
            value={draft.notes}
            onChange={(e) => set({ notes: e.target.value })}
          />
        </label>
      </fieldset>
      <Buttons busy={busy} onCancel={onCancel} save={specimen ? 'Save copy' : 'Add copy'} />
    </form>
  );
}

export function PartForm({
  draft,
  setDraft,
  kinds,
  editing,
  locked,
  busy,
  onSubmit,
  onCancel,
}: FormProps<PartDraft> & { kinds: Choice<PartKind>[]; editing: boolean; locked: boolean }) {
  const set = (patch: Partial<PartDraft>) => setDraft({ ...draft, ...patch });
  return (
    <form
      aria-label={editing ? 'Edit part' : 'New part'}
      className="ledger-form inset"
      onSubmit={onSubmit}
    >
      <fieldset disabled={busy}>
        <div className="form-grid part-fields">
          <label>
            Name
            <input
              required
              maxLength={4096}
              placeholder="For example: Disc 1"
              value={draft.label}
              onChange={(e) => set({ label: e.target.value })}
            />
          </label>
          <label>
            Kind
            <select
              aria-label="Kind"
              value={draft.kind}
              onChange={(e) => set({ kind: e.target.value as PartKind })}
            >
              {kinds.map((value) => (
                <option value={value.id} key={value.id}>
                  {value.label}
                </option>
              ))}
            </select>
          </label>
          <label>
            Position
            <input
              required
              min="0"
              max="65535"
              step="1"
              type="number"
              value={draft.position}
              onChange={(e) => set({ position: e.target.value })}
            />
          </label>
        </div>
        {locked && (
          <p className="muted">
            Imported files belong to this part, so it stays a kind that holds data.
          </p>
        )}
      </fieldset>
      <Buttons busy={busy} onCancel={onCancel} save="Save part" />
    </form>
  );
}

export function LendForm({ draft, setDraft, busy, onSubmit, onCancel }: FormProps<LoanDraft>) {
  return (
    <form aria-label="Lend this copy" className="ledger-form inset" onSubmit={onSubmit}>
      <fieldset disabled={busy}>
        <div className="form-grid">
          <label>
            Lent to
            <input
              required
              maxLength={4096}
              value={draft.contact}
              onChange={(e) => setDraft({ ...draft, contact: e.target.value })}
            />
          </label>
          <label>
            Since
            <input
              required
              type="date"
              value={draft.lentAt}
              onChange={(e) => setDraft({ ...draft, lentAt: e.target.value })}
            />
          </label>
          <label>
            Due back (optional)
            <input
              type="date"
              min={draft.lentAt}
              value={draft.dueAt}
              onChange={(e) => setDraft({ ...draft, dueAt: e.target.value })}
            />
          </label>
        </div>
      </fieldset>
      <Buttons busy={busy} onCancel={onCancel} save="Lend" />
    </form>
  );
}
export function ReturnForm({
  draft,
  setDraft,
  lentAt,
  busy,
  onSubmit,
  onCancel,
}: FormProps<ReturnDraft> & { lentAt: string }) {
  return (
    <form aria-label="Mark as returned" className="ledger-form inset" onSubmit={onSubmit}>
      <fieldset disabled={busy}>
        <div className="form-grid">
          <label>
            Returned on
            <input
              required
              type="date"
              min={lentAt}
              value={draft.returnedAt}
              onChange={(e) => setDraft({ ...draft, returnedAt: e.target.value })}
            />
          </label>
          <label>
            Where is it now?
            <select
              aria-label="Where is it now?"
              value={draft.possession}
              onChange={(e) =>
                setDraft({ ...draft, possession: e.target.value as ReturnedPossession })
              }
            >
              {whereabouts.map((value) => (
                <option value={value.id} key={value.id}>
                  {value.label}
                </option>
              ))}
            </select>
          </label>
        </div>
      </fieldset>
      <Buttons busy={busy} onCancel={onCancel} save="Mark as returned" />
    </form>
  );
}
export function GoneForm({
  draft,
  setDraft,
  correcting,
  busy,
  onSubmit,
  onCancel,
}: FormProps<GoneDraft> & { correcting: boolean }) {
  const id = useId();
  const set = (patch: Partial<GoneDraft>) => setDraft({ ...draft, ...patch });
  return (
    <form
      aria-label={correcting ? 'Correct what happened' : 'Record that it’s gone'}
      className="ledger-form inset disposal-form"
      onSubmit={onSubmit}
    >
      <h5 id={`${id}-title`}>{correcting ? 'Correct what happened' : 'What happened to it?'}</h5>
      <fieldset disabled={busy}>
        <div className="gone-ways" role="radiogroup" aria-labelledby={`${id}-title`}>
          {goneWays.map((way) => (
            <label key={way.id} className="inline-check">
              <input
                type="radio"
                name="gone-way"
                checked={draft.way === way.id}
                onChange={() => set({ way: way.id })}
              />{' '}
              {way.label}
            </label>
          ))}
        </div>
        <div className="form-grid">
          <label>
            Date
            <input
              required
              type="date"
              value={draft.date}
              onChange={(e) => set({ date: e.target.value })}
            />
          </label>
          {draft.way === 'other' && (
            <label>
              Where is it now?
              <select
                aria-label="Where is it now?"
                value={draft.possession}
                onChange={(e) => set({ possession: e.target.value as ReturnedPossession })}
              >
                {whereabouts.map((value) => (
                  <option value={value.id} key={value.id}>
                    {value.label}
                  </option>
                ))}
              </select>
            </label>
          )}
        </div>
        <label>
          {draft.way === 'other' ? 'What happened' : 'Details (optional)'}
          <textarea
            required={draft.way === 'other'}
            maxLength={4000}
            placeholder={
              draft.way === 'sold' ? 'For example: to a friend, for 20 dollars' : undefined
            }
            value={draft.details}
            onChange={(e) => set({ details: e.target.value })}
          />
        </label>
      </fieldset>
      <Buttons
        busy={busy}
        onCancel={onCancel}
        save={correcting ? 'Save correction' : 'Move to past copies'}
      />
    </form>
  );
}
// Undoing a record that a copy is gone. A record made before the copy's
// earlier state was kept asks how it is held now.
export function UndoForm({
  draft,
  setDraft,
  specimen,
  busy,
  onSubmit,
  onCancel,
}: FormProps<UndoDraft> & { specimen: Specimen }) {
  const ask = undoNeedsHolding(specimen);
  const set = (patch: Partial<UndoDraft>) => setDraft({ ...draft, ...patch });
  return (
    <form aria-label="Undo: it’s not gone" className="ledger-form inset" onSubmit={onSubmit}>
      <h5>Bring “{specimen.label}” back to your copies?</h5>
      <p className="muted">
        {ask
          ? 'What was recorded about it being gone is dropped. Its parts, loans and purchase details stay as they are. This record is older, so say how you hold it now.'
          : 'It goes back to how it was before it was recorded as gone, and what was recorded about that is dropped. Its parts, loans and purchase details stay as they are.'}
      </p>
      {ask && (
        <fieldset disabled={busy}>
          <div className="form-grid">
            <label>
              Ownership
              <select
                required
                aria-label="Ownership"
                value={draft.ownership}
                onChange={(e) => set({ ownership: e.target.value as UndoDraft['ownership'] })}
              >
                <option value="" disabled>
                  Choose…
                </option>
                {ownerships.map((value) => (
                  <option value={value.id} key={value.id}>
                    {value.label}
                  </option>
                ))}
              </select>
            </label>
            <label>
              Where is it?
              <select
                required
                aria-label="Where is it?"
                value={draft.possession}
                onChange={(e) => set({ possession: e.target.value as ReturnedPossession })}
              >
                <option value="" disabled>
                  Choose…
                </option>
                {whereabouts.map((value) => (
                  <option value={value.id} key={value.id}>
                    {value.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
        </fieldset>
      )}
      <Buttons busy={busy} onCancel={onCancel} save="Bring it back" />
    </form>
  );
}
// Deleting a copy's record is for good, so the panel names the copy and
// everything that goes with it, and what stays.
export function DeleteForm({
  specimen,
  goes,
  gone,
  busy,
  onSubmit,
  onCancel,
}: {
  specimen: Specimen;
  goes: string[];
  gone: boolean;
  busy: boolean;
  onSubmit: (event: React.FormEvent) => void;
  onCancel: () => void;
}) {
  return (
    <form
      aria-label={`Delete ${specimen.label}`}
      className="ledger-form inset disposal-form"
      onSubmit={onSubmit}
    >
      <h5>Delete “{specimen.label}” for good?</h5>
      <p>
        {goes.length
          ? `This deletes the copy’s record: ${goes.length > 1 ? `${goes.slice(0, -1).join(', ')} and ${goes.at(-1)}` : goes[0]}.`
          : 'This deletes the copy’s record.'}{' '}
        It can’t be undone. Imported files, attachments and the other copies stay.
      </p>
      {!gone && (
        <p className="muted">
          If you sold it, gave it away or lost it, use Record that it’s gone instead: that keeps its
          history and can be undone.
        </p>
      )}
      <div className="button-row">
        <button type="button" disabled={busy} onClick={onCancel}>
          Keep the copy
        </button>
        <button className="danger" disabled={busy}>
          Delete this copy
        </button>
      </div>
    </form>
  );
}
export function PastLoan({
  loan,
  busy,
  form,
  onCorrect,
}: {
  loan: Loan;
  busy: boolean;
  form?: React.ReactNode;
  onCorrect: () => void;
}) {
  if (form) return <li className="component-editing">{form}</li>;
  return (
    <li>
      <div>
        <strong>{loan.contact}</strong>
        <small>
          {formatDay(loan.lent_at)} to {formatDay(loan.returned_at!)}
          {loan.due_at ? ` · was due ${formatDay(loan.due_at)}` : ''}
        </small>
      </div>
      <div className="row-actions">
        <button
          type="button"
          disabled={busy}
          aria-label={`Correct the loan to ${loan.contact}`}
          onClick={onCorrect}
        >
          Correct
        </button>
      </div>
    </li>
  );
}
// Correcting a loan keeps it in the history with the same identity. A
// returned loan whose return day is cleared becomes current again, unless the
// copy is gone or lent to someone else.
export function LoanFixForm({
  draft,
  setDraft,
  returned,
  mustStayReturned,
  busy,
  onSubmit,
  onCancel,
}: FormProps<LoanFixDraft> & { returned: boolean; mustStayReturned: boolean }) {
  const set = (patch: Partial<LoanFixDraft>) => setDraft({ ...draft, ...patch });
  return (
    <form aria-label="Correct the loan" className="ledger-form inset" onSubmit={onSubmit}>
      <h5>Correct the loan</h5>
      <fieldset disabled={busy}>
        <div className="form-grid">
          <label>
            Lent to
            <input
              required
              maxLength={4096}
              value={draft.contact}
              onChange={(e) => set({ contact: e.target.value })}
            />
          </label>
          <label>
            Since
            <input
              required
              type="date"
              value={draft.lentAt}
              onChange={(e) => set({ lentAt: e.target.value })}
            />
          </label>
          <label>
            Due back (optional)
            <input
              type="date"
              min={draft.lentAt}
              value={draft.dueAt}
              onChange={(e) => set({ dueAt: e.target.value })}
            />
          </label>
          {returned && (
            <label>
              Returned on{mustStayReturned ? '' : ' (clear it if the copy was not returned)'}
              <input
                type="date"
                required={mustStayReturned}
                min={draft.lentAt}
                value={draft.returnedAt}
                onChange={(e) => set({ returnedAt: e.target.value })}
              />
            </label>
          )}
        </div>
      </fieldset>
      <Buttons busy={busy} onCancel={onCancel} save="Save correction" />
    </form>
  );
}
