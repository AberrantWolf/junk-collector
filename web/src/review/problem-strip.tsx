import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import {
  actsHere,
  fixConfirmation,
  problemFix,
  stripContent,
  type ActingFix,
  type ProblemFix,
  type FixContext,
} from '../entry/entry-problems';
import { performFix } from './problem-actions';

// The problem strip: what an entry still needs from a person, the same
// reasons Review lists for it, each with the server's ways out. The entry
// page shows it above its tabs, and Review's fix panel shows it at the top.
// A way out is a button only when it works from here (see entry-problems.ts):
// the strip accepts, retries or discards itself, and hands every other fix to
// `onGo`, which opens its place. `leaving` names where a button leads away to
// (such as "opens the entry page"), said after its label. With nothing to say
// the strip shows `empty`, or nothing, and CSS hides it. `onReasons` hears
// the reasons each time they are read.

type Item = components['schemas']['PresentedItem'];
type Review = components['schemas']['MetadataReviewView'];
export type Props = {
  item: Item;
  curation: boolean;
  context: FixContext;
  onGo: (fix: ProblemFix) => void;
  onChanged: (item: Item) => void;
  onSessionExpired: () => void;
  leaving?: (fix: ProblemFix) => string | undefined;
  empty?: React.ReactNode;
  onReasons?: (reasons: Review['review_reasons']) => void;
};

// A request stopped because the strip stopped following it.
const signalled = (e: unknown) => e instanceof DOMException && e.name === 'AbortError';

export default function ProblemStrip({
  item,
  curation,
  context,
  onGo,
  onChanged,
  onSessionExpired,
  leaving,
  empty,
  onReasons,
}: Props) {
  const [review, setReview] = useState<Review>();
  const [failed, setFailed] = useState(false);
  const [retry, setRetry] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  // A failed read says so, with Retry, rather than look like nothing is wrong.
  useEffect(() => {
    if (!curation) {
      setReview(undefined);
      setFailed(false);
      return;
    }
    const controller = new AbortController();
    setFailed(false);
    api<Review>(`/items/${item.id}/metadata`, { signal: controller.signal })
      .then((value) => {
        if (!controller.signal.aborted) setReview(value);
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else setFailed(true);
      });
    return () => controller.abort();
  }, [item.id, item.revision, item.album_playback?.status, item.updated_at, curation, retry]);
  useEffect(() => {
    if (!curation) return;
    const refresh = () => setRetry((v) => v + 1);
    window.addEventListener('collector-jobs-updated', refresh);
    return () => window.removeEventListener('collector-jobs-updated', refresh);
  }, [curation]);
  // A check the strip started runs in the background; the strip follows it
  // until it ends, and stops following when the entry changes or the page
  // closes.
  const [checking, setChecking] = useState(false);
  const follow = useRef<AbortController | null>(null);
  useEffect(() => {
    setError('');
    return () => {
      follow.current?.abort();
      follow.current = null;
      setChecking(false);
      setBusy(false);
    };
  }, [item.id]);
  // The server says when the album's problem has no reason of its own (the
  // note, shown once without a way out), and while an import still works
  // the strip reads again until the server says the reasons are known.
  const { reasons, note, rereadAfter } = stripContent(curation ? review : undefined);
  const heard = useRef(onReasons);
  heard.current = onReasons;
  useEffect(() => {
    if (review) heard.current?.(review.review_reasons);
  }, [review]);
  useEffect(() => {
    if (rereadAfter === undefined) return;
    const timer = setTimeout(() => setRetry((v) => v + 1), rereadAfter);
    return () => clearTimeout(timer);
  }, [review, rereadAfter]);
  // Fixes done here change the entry on the server; the strip then reads
  // the entry and its reasons again. A failure says so and the strip reads
  // again, so it shows what is true now.
  async function perform(reason: Review['review_reasons'][number], fix: ActingFix) {
    if (!review) return;
    const question = fixConfirmation(fix, true);
    if (question && !window.confirm(question)) return;
    follow.current?.abort();
    const controller = new AbortController();
    follow.current = controller;
    setBusy(true);
    setError('');
    try {
      const problem = await performFix(fix, reason, {
        item: item.id,
        review,
        signal: controller.signal,
        onChecking: setChecking,
      });
      onChanged(await api<Item>(`/items/${item.id}`, { signal: controller.signal }));
      setRetry((v) => v + 1);
      if (problem) setError(problem);
    } catch (e) {
      if (signalled(e)) return;
      if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
      else {
        setError(requestErrorMessage(e));
        setRetry((v) => v + 1);
      }
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }
  const notice = item.content_permissions.message;
  const settled = !!review && !reasons.length && !note && !failed;
  return (
    <section className="entry-problems" aria-label="Needs you" aria-busy={busy}>
      {notice && (
        <p className="notice" role="note">
          {notice}
        </p>
      )}
      {item.deleted && !item.merged_into && (
        <p className="notice">This entry is removed. Restore it to download or play its files.</p>
      )}
      {note && <p className="entry-problem-note">{note}</p>}
      {failed && (
        <p role="alert" className="notice error">
          What this entry still needs could not be loaded.{' '}
          <button type="button" onClick={() => setRetry((v) => v + 1)}>
            Retry
          </button>
        </p>
      )}
      {reasons.length > 0 && (
        <>
          <p>
            <strong>
              {reasons.length === 1 ? '1 thing needs you' : `${reasons.length} things need you`}
            </strong>
          </p>
          <ul className="entry-problem-list">
            {reasons.map((reason) => (
              <li key={reason.code}>
                <span>
                  {reason.sentence}
                  {reason.detail && <small className="muted"> {reason.detail}</small>}
                </span>
                {reason.ways_out.map((way) => {
                  const fix = problemFix(reason, way.action, context);
                  if (!fix) return null;
                  const away = leaving?.(fix);
                  return (
                    <button
                      key={way.action}
                      type="button"
                      disabled={busy}
                      onClick={() => (actsHere(fix) ? void perform(reason, fix) : onGo(fix))}
                    >
                      {way.label}
                      {away && <small className="problem-leaves"> · {away}</small>}
                    </button>
                  );
                })}
              </li>
            ))}
          </ul>
        </>
      )}
      {settled && empty}
      {checking && <p role="status">Checking the files…</p>}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
    </section>
  );
}

// Scrolls to a section of the page (the shown tab, or Review's panel) and
// moves focus to its heading. False while the section is not on the page
// yet, so a caller looks again each frame while parts load.
export function reachSection(id: string, fallback?: string) {
  const target =
    document.getElementById(id) || (fallback ? document.getElementById(fallback) : null);
  if (!target) return false;
  target.scrollIntoView({ block: 'start' });
  const heading = target.matches('h1,h2,h3,h4,h5,h6')
    ? target
    : target.querySelector<HTMLElement>('h1,h2,h3,h4,h5,h6') || target;
  if (!heading.hasAttribute('tabindex')) heading.setAttribute('tabindex', '-1');
  heading.focus({ preventScroll: true });
  return true;
}
