import type { components } from '../generated/api';
import type { ReceiptFiles } from './add-sources-model';

// Plain rules for the page after Start, kept apart from React so they can be
// tested: what the finished import says, which folders got no FLAC copy, and
// recording an email receipt on the entry an import made. Owned by chunk A4.

type S = components['schemas'];
type Session = S['IntakeSession'];
type Member = S['IntakeMemberView'];
type Item = S['PresentedItem'];

// Names a few things and counts the rest: "A, B and 3 more".
export function someNames(names: readonly string[], shown = 3) {
  if (names.length <= shown + 1)
    return names.length > 1
      ? `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`
      : (names[0] ?? '');
  return `${names.slice(0, shown).join(', ')} and ${names.length - shown} more`;
}

// "Import finished: 6 added, 1 needs you". Folders that could not start are
// said too, so the counts add up to what was asked for.
export function finishedLine(
  summary: Pick<
    S['IntakeReviewSummary'],
    'added_count' | 'needs_you_count' | 'needs_you_imports_count' | 'not_started'
  >,
) {
  const needs = summary.needs_you_count + summary.needs_you_imports_count;
  const parts = [`${summary.added_count} added`];
  if (needs) parts.push(`${needs} ${needs === 1 ? 'needs' : 'need'} you`);
  if (summary.not_started) parts.push(`${summary.not_started} couldn’t start`);
  return `Import finished: ${parts.join(', ')}`;
}

// What became of a FLAC copy asked for the whole batch, from what happened to
// each folder, never from what looked possible before:
// - `names`/`reasons`: folders that could not get one, so they were imported
//   with their originals only (the server's reasons, each said once). That
//   is known before the import for some folders, and only once their files
//   are read for others, such as an album of 32-bit float WAV;
// - `failed`: folders whose copy was tried and failed;
// - `made`: how many copies exist. Copies still to come are in none of these.
// Folders that never started are left out.
export function flacOutcome(
  session: Pick<Session, 'audio_preparation' | 'analysis' | 'prepare_music'>,
  members: readonly Pick<Member, 'plan' | 'error' | 'import'>[],
) {
  const flac =
    session.audio_preparation?.codec === 'flac' ||
    (!session.audio_preparation && session.prepare_music);
  if (!flac || session.analysis === 'preserve_only')
    return { names: [] as string[], reasons: [] as string[], failed: [] as string[], made: 0 };
  const started = members.filter((member) => !member.error);
  const title = (member: Pick<Member, 'plan'>) =>
    member.plan.default_title || member.plan.source.package_name;
  const without = started.filter(
    (member) => !member.plan.preparation_available || member.import?.preparation === 'skipped',
  );
  const reason = (member: Pick<Member, 'plan' | 'import'>) =>
    member.plan.preparation_available
      ? member.import?.preparation_note
      : member.plan.preparation_reason;
  return {
    names: without.map(title),
    reasons: [
      ...new Set(
        without.flatMap((member) => {
          const value = reason(member);
          return value ? [value] : [];
        }),
      ),
    ],
    failed: started
      .filter(
        (member) => member.plan.preparation_available && member.import?.preparation === 'failed',
      )
      .map(title),
    made: started.filter(
      (member) => member.plan.preparation_available && member.import?.preparation === 'succeeded',
    ).length,
  };
}

// The words for the offer to remove server folder files: the same name as
// Settings → Storage and Activity use.
export function cleanupQuestion(count: number, folder: string) {
  return `Remove the server folder files of ${count === 1 ? 'this import' : `these ${count} imports`} from ${folder || 'the server folder'}?`;
}
export function cleanupButton(count: number) {
  return count === 1
    ? 'Remove server folder files'
    : `Remove server folder files of ${count} imports`;
}

// --- Recording a receipt on the entry an import made ---------------------
//
// "Add its files" on an email receipt carries the receipt with the check
// (the saved draft), then with the import's pending manifest, then, once the
// import is started, in its own record under `receiptKey`. Each hand-off
// writes the next copy before removing the previous one, so a crash at any
// point leaves at least one copy. Recording it is safe to repeat: the entry's
// own purchase list says whether it is already there, and the server refuses
// to record one receipt twice.

export type WaitingReceipt = { intake: string; receipt: ReceiptFiles };
export const receiptPrefix = (userId: string) => `collector:intake-receipt:${userId}:`;
export const receiptKey = (userId: string, intake: string) => receiptPrefix(userId) + intake;

// The last step of starting an import, once the server has it: the receipt
// moves to its own record, then the check and the manifest are removed. The
// check goes before the manifest, so a crash between them leaves the started
// import's manifest (which resumes it) rather than a check that looks unstarted.
export async function finishStarting(
  save: (key: string, value: unknown) => Promise<void>,
  {
    userId,
    intake,
    receipt,
    draftKey,
    pendingKey,
  }: {
    userId: string;
    intake: string;
    receipt?: ReceiptFiles;
    draftKey: string;
    pendingKey: string;
  },
) {
  if (receipt) await save(receiptKey(userId, intake), { intake, receipt } satisfies WaitingReceipt);
  await save(draftKey, undefined);
  await save(pendingKey, undefined);
}

// Where the import's entry stands, from its folders.
// `wait`: something is still being imported (or waits on a choice in Review).
// `entry`: every folder is done and all that became an entry went to this
// one. `none`: there is nothing to record it on.
export type ReceiptTarget =
  | { kind: 'wait' }
  | { kind: 'entry'; item: string }
  | { kind: 'none'; reason: string };
type Folder = Pick<Member, 'error' | 'import' | 'import_id'>;
function folderWaits(session: Pick<Session, 'state'>, member: Folder) {
  if (member.error) return false;
  const phase = member.import?.phase;
  if (phase === 'published' || phase === 'cancelled') return false;
  // Admitted and still saving, checking, waiting on a choice or publishing.
  if (member.import_id) return true;
  // Not admitted yet; a cancelled batch admits nothing more.
  return session.state !== 'cancelled' && session.state !== 'cancelling';
}
export function receiptTarget(
  session: Pick<Session, 'state'>,
  members: readonly Folder[],
): ReceiptTarget {
  if (session.state === 'draft' || members.some((member) => folderWaits(session, member)))
    return { kind: 'wait' };
  const targets = new Set(
    members.flatMap((member) =>
      member.import?.phase === 'published' && member.import.target_item_id
        ? [member.import.target_item_id]
        : [],
    ),
  );
  if (targets.size === 1) return { kind: 'entry', item: [...targets][0] };
  if (!targets.size)
    return { kind: 'none', reason: 'The import made no entry, so the receipt wasn’t recorded.' };
  return {
    kind: 'none',
    reason: `The import made ${targets.size} entries, so the receipt wasn’t recorded on any of them.`,
  };
}

export type ReceiptOutcome =
  | { kind: 'waiting' }
  | { kind: 'recorded'; item: { id: string; title: string; collection_id: string } }
  | { kind: 'not-recorded'; reason: string };
export type Request = <T>(
  path: string,
  init?: { method?: string; body?: string; headers?: Record<string, string> },
) => Promise<T>;
type Failure = { status?: number; message?: string };

const recorded = (item: Item, receipt: string) =>
  (item.purchase_orders ?? []).some((order) => order.source_keys.includes(receipt));
const entryOf = (item: Item) => ({
  id: item.id,
  title: item.title,
  collection_id: item.collection_id,
});

// Reads every folder of a batch import, stopping early once the answer is
// known (one folder still working settles it).
async function batchTarget(request: Request, intake: string): Promise<ReceiptTarget> {
  const session = await request<Session>(`/intakes/${intake}`);
  if (session.state === 'draft') return { kind: 'wait' };
  const members: Member[] = [];
  let cursor: string | null = null;
  do {
    const page: { items: Member[]; next_cursor: string | null } = await request(
      `/intakes/${intake}/members?limit=32${cursor ? '&cursor=' + encodeURIComponent(cursor) : ''}`,
    );
    if (page.items.some((member) => folderWaits(session, member))) return { kind: 'wait' };
    members.push(...page.items);
    cursor = page.next_cursor;
  } while (cursor);
  return receiptTarget(session, members);
}

// One step towards recording a waiting receipt. Call it again while it says
// `waiting`; remove the receipt's record only after any other answer. Safe to
// run again after a crash or a lost answer: an entry that already lists the
// receipt is reported as recorded and nothing is sent.
export async function settleReceipt(
  request: Request,
  waiting: WaitingReceipt,
  attempts = 3,
): Promise<ReceiptOutcome> {
  const target = await batchTarget(request, waiting.intake);
  if (target.kind === 'wait') return { kind: 'waiting' };
  if (target.kind === 'none')
    return { kind: 'not-recorded', reason: `${target.reason} It is still in Email receipts.` };
  const { receipt } = waiting;
  for (let attempt = 0; ; attempt++) {
    const item = await request<Item>(`/items/${target.item}`);
    if (recorded(item, receipt.id)) return { kind: 'recorded', item: entryOf(item) };
    try {
      await request<Item>(`/purchase-suggestions/${encodeURIComponent(receipt.id)}/accept`, {
        method: 'POST',
        body: JSON.stringify({
          item_id: item.id,
          expected_revision: item.revision,
          suggestion_revision: receipt.revision,
          title: receipt.order.title || receipt.title,
          existing_order_id: null,
          intentional_duplicate: false,
          purchase: receipt.order,
        }),
      });
      return { kind: 'recorded', item: entryOf(item) };
    } catch (error) {
      const failure = error as Failure;
      // A conflict: the entry changed under us (a lookup finished, say), or the
      // receipt was recorded or changed elsewhere. Look again before trying.
      if (failure.status === 409 && attempt + 1 < attempts) continue;
      if (failure.status === 409) {
        const latest = await request<Item>(`/items/${target.item}`);
        if (recorded(latest, receipt.id)) return { kind: 'recorded', item: entryOf(latest) };
        return {
          kind: 'not-recorded',
          reason: `The receipt couldn’t be recorded on ${latest.title}: it was changed, recorded or dismissed elsewhere. Check it in Email receipts.`,
        };
      }
      if (failure.status === 422 || failure.status === 404 || failure.status === 403)
        return {
          kind: 'not-recorded',
          reason: `The receipt couldn’t be recorded on ${item.title}: ${failure.message || 'the server refused it'}. It is still in Email receipts.`,
        };
      throw error;
    }
  }
}
