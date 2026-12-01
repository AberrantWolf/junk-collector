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

import {
  CopyForm,
  DeleteForm,
  GoneForm,
  LendForm,
  LoanFixForm,
  PartForm,
  PastLoan,
  ReturnForm,
  UndoForm,
} from './inventory-forms';

type Item = components['schemas']['PresentedItem'];
type Specimen = components['schemas']['PresentedSpecimen'];
type Component = components['schemas']['Component'];
type Loan = components['schemas']['Loan'];
type LoanDraft = { contact: string; lentAt: string; dueAt: string };
type ReturnDraft = { returnedAt: string; possession: ReturnedPossession };
// Correcting a recorded loan. An empty return day on a returned loan makes it
// current again (a return recorded by mistake).
type LoanFixDraft = { contact: string; lentAt: string; dueAt: string; returnedAt: string };
// One form is open at a time. Each remembers the entry revision it opened on
// and sends that (see copies-model.ts `openForm`), plus the copy as it was
// then (`before`), to say whether a clash touched the same copy.
type FormBody =
  | { kind: 'copy'; specimenId?: string; draft: CopyDraft }
  | { kind: 'part'; specimenId: string; componentId?: string; draft: PartDraft }
  | { kind: 'lend'; specimenId: string; draft: LoanDraft }
  | { kind: 'return'; specimenId: string; loanId: string; draft: ReturnDraft }
  | { kind: 'loan'; specimenId: string; loanId: string; draft: LoanFixDraft }
  | { kind: 'gone'; specimenId: string; draft: GoneDraft }
  | { kind: 'undo'; specimenId: string; draft: UndoDraft }
  | { kind: 'delete'; specimenId: string; draft: null };
type Form = Opened<FormBody & { before: string }>;
type Props = {
  item: Item;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  onSaved: (item: Item, text: string) => void;
  onError: (error: unknown) => void;
};

const today = () => {
  const now = new Date();
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
};
const allPartKinds = collectionType(undefined).partKinds;
const clash = (error: unknown) => isApiRequestError(error) && error.code === 'revision_conflict';

export default function InventoryEditor({ item, busy, setBusy, onSaved, onError }: Props) {
  const [form, setForm] = useState<Form>();
  // The entry as saved now, after a save was refused because it changed.
  const [conflict, setConflict] = useState<Item>();
  const type = collectionType(item.domain.module);
  const live = item.specimens.filter((specimen) => specimen.ownership.state !== 'disposed');
  const gone = item.specimens.filter((specimen) => specimen.ownership.state === 'disposed');
  const specimenOf = (id: string | undefined, from: Item = item) =>
    from.specimens.find((specimen) => specimen.id === id);
  const dirty = !!form && formChanged(form);
  const setDraft = (draft: Form['draft']) =>
    setForm((current) => current && ({ ...current, draft } as Form));
  const latest = async () => api<Item>(`/items/${item.id}`);

  async function send(path: string, init: RequestInit, text: string) {
    setBusy(true);
    try {
      const saved = await api<Item>(path, init);
      setConflict(undefined);
      setForm(undefined);
      onSaved(saved, text);
    } catch (error) {
      if (clash(error)) {
        try {
          setConflict(await latest());
        } catch (refreshError) {
          onError(
            new Error(
              `${requestErrorMessage(error)} Loading the newer version also failed: ${requestErrorMessage(refreshError)}`,
            ),
          );
        }
      } else onError(error);
    } finally {
      setBusy(false);
    }
  }
  const body = (open: Form, value: object) => JSON.stringify(withRevision(open, value));
  const base = `/items/${item.id}/specimens`;
  function check<T>(
    result: { ok: true; value: T } | { ok: false; message: string },
  ): T | undefined {
    if (result.ok) return result.value;
    onError(new Error(result.message));
    return undefined;
  }
  // Leaving an open form asks first when something was typed in it.
  const mayLeaveForm = () => !dirty || window.confirm('Discard what you typed in the open form?');

  function open(next: FormBody) {
    if (!mayLeaveForm()) return;
    const specimenId = 'specimenId' in next ? next.specimenId : undefined;
    setConflict(undefined);
    setForm(
      openForm(
        { ...next, before: JSON.stringify(specimenOf(specimenId) ?? null) },
        item.revision,
      ) as Form,
    );
  }
  // Keeping the draft moves the form onto the newer version; saving again
  // then names that version.
  function keepDraft() {
    if (conflict && form) {
      onSaved(conflict, '');
      setForm(keepAfterClash(form, conflict.revision));
      setConflict(undefined);
    }
  }
  function discardDraft() {
    if (conflict) {
      onSaved(conflict, '');
      setConflict(undefined);
      setForm(undefined);
    }
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!form) return;
    if (form.kind === 'copy') {
      const current = specimenOf(form.specimenId);
      const details = check(copyDetails(form.draft, current));
      if (!details) return;
      if (
        removesPurchase(form.draft, current) &&
        !window.confirm(`Remove the purchase details of “${current!.label}”?`)
      )
        return;
      if (details.acquisition?.cost) rememberCurrency(details.acquisition.cost.currency);
      await send(
        form.specimenId ? `${base}/${form.specimenId}` : base,
        { method: form.specimenId ? 'PUT' : 'POST', body: body(form, { details }) },
        form.specimenId ? 'Copy saved.' : 'Copy added.',
      );
    } else if (form.kind === 'part') {
      const current = specimenOf(form.specimenId)?.components.find(
        (component) => component.id === form.componentId,
      );
      const details = check(partDetails(form.draft, current));
      if (!details) return;
      const path = `${base}/${form.specimenId}/components`;
      await send(
        form.componentId ? `${path}/${form.componentId}` : path,
        { method: form.componentId ? 'PUT' : 'POST', body: body(form, { details }) },
        form.componentId ? 'Part saved.' : 'Part added.',
      );
    } else if (form.kind === 'lend') {
      const { contact, lentAt, dueAt } = form.draft;
      if (dueAt && dueAt < lentAt) {
        onError(new Error('The due date is before the day it was lent.'));
        return;
      }
      await send(
        `${base}/${form.specimenId}/loans`,
        {
          method: 'POST',
          body: body(form, {
            command: { contact: contact.trim(), lent_at: lentAt, due_at: dueAt || null },
          }),
        },
        `Lent to ${contact.trim()}.`,
      );
    } else if (form.kind === 'return') {
      const { returnedAt, possession } = form.draft;
      const loan = specimenOf(form.specimenId)?.loans?.find((value) => value.id === form.loanId);
      if (loan && returnedAt < loan.lent_at) {
        onError(new Error('The return date is before the day it was lent.'));
        return;
      }
      await send(
        `${base}/${form.specimenId}/loans/${form.loanId}/return`,
        { method: 'POST', body: body(form, { command: { returned_at: returnedAt, possession } }) },
        'Marked as returned.',
      );
    } else if (form.kind === 'loan') {
      const { contact, lentAt, dueAt, returnedAt } = form.draft;
      if (dueAt && dueAt < lentAt) {
        onError(new Error('The due date is before the day it was lent.'));
        return;
      }
      if (returnedAt && returnedAt < lentAt) {
        onError(new Error('The return date is before the day it was lent.'));
        return;
      }
      const loan = specimenOf(form.specimenId)?.loans?.find((value) => value.id === form.loanId);
      if (
        loan?.returned_at &&
        !returnedAt &&
        !window.confirm(
          `Make the loan to ${contact.trim()} current again? The copy will show as lent.`,
        )
      )
        return;
      await send(
        `${base}/${form.specimenId}/loans/${form.loanId}/correct`,
        {
          method: 'POST',
          body: body(form, {
            command: {
              contact: contact.trim(),
              lent_at: lentAt,
              due_at: dueAt || null,
              returned_at: returnedAt || null,
            },
          }),
        },
        'Loan corrected.',
      );
    } else if (form.kind === 'gone') {
      const specimen = specimenOf(form.specimenId);
      if (!specimen) return;
      const command = check(goneCommand(form.draft));
      if (!command) return;
      const correcting = specimen.ownership.state === 'disposed';
      if (
        !correcting &&
        !window.confirm(
          `Move “${specimen.label}” to past copies? Its parts, loans and purchase details stay as its history. You can correct or undo it later.`,
        )
      )
        return;
      await send(
        `${base}/${form.specimenId}/dispose`,
        { method: 'POST', body: body(form, { command }) },
        correcting ? 'Correction saved.' : 'Moved to past copies.',
      );
    } else if (form.kind === 'undo') {
      const specimen = specimenOf(form.specimenId);
      if (!specimen) return;
      const command = check(undoCommand(specimen, form.draft));
      if (!command) return;
      await send(
        `${base}/${form.specimenId}/dispose/undo`,
        { method: 'POST', body: body(form, { command }) },
        `“${specimen.label}” is back with your copies.`,
      );
    } else {
      const specimen = specimenOf(form.specimenId);
      if (!specimen) return;
      await send(
        `${base}/${form.specimenId}?expected_revision=${form.revision}`,
        { method: 'DELETE' },
        `Deleted the copy “${specimen.label}”.`,
      );
    }
  }
  // Removing acts on the copy as the page shows it now. It closes an open
  // form only after asking, and a clash just loads the newer version.
  async function removePart(specimen: Specimen, component: Component) {
    if (!mayLeaveForm()) return;
    if (!window.confirm(`Remove the part “${component.label}” from “${specimen.label}”?`)) return;
    setForm(undefined);
    setConflict(undefined);
    setBusy(true);
    try {
      onSaved(
        await api<Item>(
          `${base}/${specimen.id}/components/${component.id}?expected_revision=${item.revision}`,
          { method: 'DELETE' },
        ),
        'Part removed.',
      );
    } catch (error) {
      if (clash(error)) {
        try {
          onSaved(await latest(), '');
        } catch {
          /* the error below still says what happened */
        }
        onError(
          new Error(
            `This ${type.nouns.entry.one} changed somewhere else, so “${component.label}” was not removed. The page now shows the newer version; remove it again if it should still go.`,
          ),
        );
      } else onError(error);
    } finally {
      setBusy(false);
    }
  }

  const formProps = { busy, onSubmit: submit, onCancel: () => setForm(undefined) };
  const formFor = (specimenId: string, kind: Form['kind']) =>
    form && form.kind === kind && 'specimenId' in form && form.specimenId === specimenId
      ? form
      : undefined;
  const changed =
    !!conflict &&
    !!form &&
    'specimenId' in form &&
    !!form.specimenId &&
    JSON.stringify(specimenOf(form.specimenId, conflict) ?? null) !== form.before;
  const copyCard = (specimen: Specimen) => {
    const loan = activeLoan(specimen);
    const past = pastLoans(specimen);
    const disposed = specimen.ownership.state === 'disposed' ? specimen.ownership : undefined;
    const number = item.specimens.indexOf(specimen) + 1;
    const editing = formFor(specimen.id, 'copy');
    const partForm = formFor(specimen.id, 'part');
    const lendForm = formFor(specimen.id, 'lend');
    const returnForm = formFor(specimen.id, 'return');
    const loanForm = formFor(specimen.id, 'loan') as Extract<Form, { kind: 'loan' }> | undefined;
    const fixLoan = (value: Loan) =>
      open({
        kind: 'loan',
        specimenId: specimen.id,
        loanId: value.id,
        draft: {
          contact: value.contact,
          lentAt: value.lent_at,
          dueAt: value.due_at || '',
          returnedAt: value.returned_at || '',
        },
      });
    const fixForm = (value: Loan) =>
      loanForm?.loanId === value.id ? (
        <LoanFixForm
          draft={loanForm.draft}
          setDraft={setDraft}
          returned={!!value.returned_at}
          mustStayReturned={!!disposed || (!!loan && loan.id !== value.id)}
          {...formProps}
        />
      ) : undefined;
    const goneForm = formFor(specimen.id, 'gone');
    const undoForm = formFor(specimen.id, 'undo') as Extract<Form, { kind: 'undo' }> | undefined;
    const deleteForm = formFor(specimen.id, 'delete');
    const deleting = copyDeletion(item, specimen);
    const deleteBlock = (
      <div className="record-block danger-zone">
        {deleteForm ? (
          <DeleteForm specimen={specimen} goes={deleting.goes} gone={!!disposed} {...formProps} />
        ) : (
          <div className="record-heading">
            <p className="muted">
              {deleting.blocked ??
                (disposed
                  ? 'Recorded by mistake? Delete its record for good.'
                  : 'Added by mistake? Delete its record for good.')}
            </p>
            <button
              type="button"
              disabled={busy || !!deleting.blocked}
              onClick={() => open({ kind: 'delete', specimenId: specimen.id, draft: null })}
            >
              Delete this copy
            </button>
          </div>
        )}
      </div>
    );
    const summary = copySummary(specimen);
    if (editing)
      return (
        <CopyForm
          key={specimen.id}
          draft={editing.draft as CopyDraft}
          setDraft={setDraft}
          specimen={specimen}
          {...formProps}
        />
      );
    return (
      <article
        className={`copy-record${disposed ? ' copy-gone' : ''}`}
        key={specimen.id}
        aria-labelledby={`copy-${specimen.id}`}
      >
        <header>
          <div>
            <span className="copy-number">Copy {number}</span>
            <h4 id={`copy-${specimen.id}`}>{specimen.label}</h4>
            {summary && <p>{summary}</p>}
          </div>
          {!disposed && (
            <div className="row-actions">
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  open({ kind: 'copy', specimenId: specimen.id, draft: copyDraft(specimen) })
                }
              >
                Edit copy
              </button>
            </div>
          )}
        </header>
        {disposed && (
          <p className="copy-gone-note">
            <strong>{disposed.reason}</strong> · {formatDay(disposed.date)}
            {specimen.possession !== 'present' ? '' : ' · still in the collection'}{' '}
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                open({ kind: 'gone', specimenId: specimen.id, draft: goneDraft(specimen, today()) })
              }
            >
              Correct
            </button>{' '}
            <button
              type="button"
              disabled={busy}
              aria-label={`Undo: “${specimen.label}” is not gone`}
              onClick={() => open({ kind: 'undo', specimenId: specimen.id, draft: emptyUndoDraft })}
            >
              Undo
            </button>
          </p>
        )}
        {undoForm && disposed && (
          <UndoForm draft={undoForm.draft} setDraft={setDraft} specimen={specimen} {...formProps} />
        )}
        {loan && (
          <div className="copy-loan-now" role="note">
            <p>
              Lent to <strong>{loan.contact}</strong> since {formatDay(loan.lent_at)}
              {loan.due_at && (
                <>
                  {' · '}
                  {loan.due_at < today() ? (
                    <strong>was due {formatDay(loan.due_at)}</strong>
                  ) : (
                    <>due back {formatDay(loan.due_at)}</>
                  )}
                </>
              )}
            </p>
            {!returnForm && !fixForm(loan) && (
              <div className="row-actions">
                <button
                  type="button"
                  disabled={busy}
                  aria-label={`Correct the loan to ${loan.contact}`}
                  onClick={() => fixLoan(loan)}
                >
                  Correct
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    open({
                      kind: 'return',
                      specimenId: specimen.id,
                      loanId: loan.id,
                      draft: { returnedAt: today(), possession: 'present' },
                    })
                  }
                >
                  Mark as returned
                </button>
              </div>
            )}
          </div>
        )}
        {loan && fixForm(loan)}
        {returnForm && loan && (
          <ReturnForm
            draft={returnForm.draft as ReturnDraft}
            setDraft={setDraft}
            lentAt={loan.lent_at}
            {...formProps}
          />
        )}
        {specimen.acquisition && (
          <p className="copy-bought">
            Bought
            {[
              specimen.acquisition.date && ` ${formatDay(specimen.acquisition.date)}`,
              specimen.acquisition.source && ` from ${specimen.acquisition.source}`,
              specimen.acquisition.cost && ` for ${formatPrice(specimen.acquisition.cost)}`,
            ]
              .filter(Boolean)
              .join('') || ' (no details recorded)'}
          </p>
        )}
        {specimen.private_notes && (
          <p className="private-note">
            <span>Private note</span>
            {specimen.private_notes}
          </p>
        )}
        <div className="record-block">
          <div className="record-heading">
            <h5>Parts</h5>
            {!disposed && !partForm && (
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  open({
                    kind: 'part',
                    specimenId: specimen.id,
                    draft: partDraft(undefined, type.partKinds, nextPosition(specimen)),
                  })
                }
              >
                Add part
              </button>
            )}
          </div>
          {!specimen.components.length && !partForm && (
            <p className="muted">
              {disposed
                ? 'No parts were recorded.'
                : `No parts recorded yet, such as ${type.partKinds
                    .slice(0, 3)
                    .map((kind) => kind.label.toLowerCase())
                    .join(', ')}.`}
            </p>
          )}
          <ol className="component-list">
            {[...specimen.components]
              .sort((a, b) => a.position - b.position)
              .map((component) => {
                if (partForm?.kind === 'part' && partForm.componentId === component.id)
                  return (
                    <li key={component.id} className="component-editing">
                      <PartForm
                        draft={partForm.draft}
                        setDraft={setDraft}
                        editing
                        locked={!!component.carrier && partUse(item, component).files}
                        kinds={partKindChoices(
                          type.partKinds,
                          allPartKinds,
                          component.kind,
                          !!component.carrier && partUse(item, component).files,
                        )}
                        {...formProps}
                      />
                    </li>
                  );
                const use = partUse(item, component);
                const kind =
                  allPartKinds.find((value) => value.id === component.kind)?.label ??
                  component.kind;
                const extra = [
                  kind.toLowerCase() !== component.label.toLowerCase() && kind,
                  component.carrier &&
                    component.carrier.label !== component.label &&
                    `labelled “${component.carrier.label}”`,
                  use.files && 'has imported files',
                  use.attachments && 'has attachments',
                ].filter(Boolean);
                return (
                  <li key={component.id}>
                    <span className="part-position">{component.position}</span>
                    <div>
                      <strong>{component.label}</strong>
                      {extra.length > 0 && <small>{extra.join(' · ')}</small>}
                    </div>
                    {!disposed && (
                      <div className="row-actions">
                        <button
                          type="button"
                          disabled={busy}
                          aria-label={`Edit ${component.label}`}
                          onClick={() =>
                            open({
                              kind: 'part',
                              specimenId: specimen.id,
                              componentId: component.id,
                              draft: partDraft(component, type.partKinds, 0),
                            })
                          }
                        >
                          Edit
                        </button>
                        {!use.files && !use.attachments && (
                          <button
                            type="button"
                            disabled={busy}
                            aria-label={`Remove ${component.label}`}
                            onClick={() => void removePart(specimen, component)}
                          >
                            Remove
                          </button>
                        )}
                      </div>
                    )}
                  </li>
                );
              })}
          </ol>
          {partForm?.kind === 'part' && !partForm.componentId && (
            <PartForm
              draft={partForm.draft}
              setDraft={setDraft}
              editing={false}
              locked={false}
              kinds={partKindChoices(type.partKinds, allPartKinds)}
              {...formProps}
            />
          )}
        </div>
        {(past.length > 0 || (!disposed && !loan) || !!lendForm) && (
          <div className="record-block">
            <div className="record-heading">
              <h5>Loans</h5>
              {!disposed && !loan && !lendForm && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    open({
                      kind: 'lend',
                      specimenId: specimen.id,
                      draft: { contact: '', lentAt: today(), dueAt: '' },
                    })
                  }
                >
                  Lend this copy
                </button>
              )}
            </div>
            {lendForm && (
              <LendForm draft={lendForm.draft as LoanDraft} setDraft={setDraft} {...formProps} />
            )}
            {!past.length && !loan && !lendForm && <p className="muted">Never lent.</p>}
            {past.length > 0 && (
              <ol className="loan-history" aria-label={`Past loans of ${specimen.label}`}>
                {past.map((value) => (
                  <PastLoan
                    key={value.id}
                    loan={value}
                    busy={busy}
                    form={fixForm(value)}
                    onCorrect={() => fixLoan(value)}
                  />
                ))}
              </ol>
            )}
          </div>
        )}
        {!disposed && (
          <div className="record-block danger-zone">
            {goneForm ? (
              <GoneForm
                draft={goneForm.draft as GoneDraft}
                setDraft={setDraft}
                correcting={false}
                {...formProps}
              />
            ) : (
              <div className="record-heading">
                <p className="muted">
                  {loan
                    ? 'Mark the loan as returned before recording that this copy is gone.'
                    : 'Sold it, gave it away or lost it?'}
                </p>
                <button
                  type="button"
                  disabled={busy || !!loan}
                  onClick={() =>
                    open({
                      kind: 'gone',
                      specimenId: specimen.id,
                      draft: goneDraft(specimen, today()),
                    })
                  }
                >
                  Record that it’s gone
                </button>
              </div>
            )}
          </div>
        )}
        {disposed && goneForm && (
          <div className="record-block danger-zone">
            <GoneForm
              draft={goneForm.draft as GoneDraft}
              setDraft={setDraft}
              correcting
              {...formProps}
            />
          </div>
        )}
        {deleteBlock}
      </article>
    );
  };

  return (
    <section
      data-unsaved={dirty || undefined}
      className="inventory-editor"
      aria-labelledby="physical-copies-title"
    >
      <div className="section-heading">
        <div>
          <h3 id="physical-copies-title">Physical copies</h3>
          <p className="muted">
            Discs, cartridges, cases and booklets you own of this {type.nouns.entry.one}, who has
            them, and what you paid.
          </p>
        </div>
        {!(form?.kind === 'copy' && !form.specimenId) && (
          <button
            type="button"
            disabled={busy}
            onClick={() => open({ kind: 'copy', draft: copyDraft(undefined) })}
          >
            Add a copy
          </button>
        )}
      </div>
      {conflict && (
        <div className="notice conflict" role="alert">
          <strong>This {type.nouns.entry.one} changed somewhere else</strong>
          <p>
            It was saved in another tab or by someone else while you were typing, so nothing was
            saved here. What you typed is still in the form.
            {changed ? ' The other change touched this same copy; saving yours replaces it.' : ''}
          </p>
          <div className="button-row">
            <button type="button" onClick={discardDraft}>
              Discard what I typed
            </button>
            <button type="button" className="primary" onClick={keepDraft}>
              Keep what I typed
            </button>
          </div>
        </div>
      )}
      {form?.kind === 'copy' && !form.specimenId && (
        <CopyForm draft={form.draft} setDraft={setDraft} {...formProps} />
      )}
      {!item.specimens.length && !(form?.kind === 'copy') && (
        <p className="muted">No physical copies recorded.</p>
      )}
      <div className="copy-ledger">{live.map(copyCard)}</div>
      {gone.length > 0 && (
        <section className="copies-past" aria-labelledby="past-copies-title">
          <h4 id="past-copies-title">Past copies</h4>
          <p className="muted">Copies you sold, gave away or lost, kept with their history.</p>
          <div className="copy-ledger">{gone.map(copyCard)}</div>
        </section>
      )}
    </section>
  );
}
