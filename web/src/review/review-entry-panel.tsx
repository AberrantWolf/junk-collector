import React, { useEffect, useRef, useState, collectionType } from '@collector/runtime';
import type { components } from '../generated/api';
import {
  entryFixContext,
  leadsTo,
  openingPlace,
  panelFix,
  type EntryPlace,
  type ProblemFix,
} from '../entry/entry-problems';
import ProblemStrip, { reachSection } from './problem-strip';
import { LazyManagement } from '@collector/runtime';
import IdentityParts from '../entry/identity-parts';
import { Thumbnail } from './album-grouping';
import { ReviewImportOrigin, ReviewTocSummary } from './review-toc-summary';

// Review's fix panel for one entry, beside the list (in place of it on a
// narrow screen). It holds the fixes about what the entry is: the problem
// strip's reasons with their buttons, the Identity parts (name, match,
// search, cover and album grouping, shared with the entry page through
// IdentityParts), and the import history with each import's details. These
// are the entry page's own parts from curation.js, not copies. Every other
// fix (tracks, copies, the Files tab) is a strip button that opens the entry
// page at that place and says so (panelFix); "Open the entry page" at the
// top opens it where the first reason is fixed. Owned by R2.

type S = components['schemas'];
type Item = S['PresentedItem'];
type Reason = S['ReviewReasonView'];
type CollectionType = S['ModuleDescriptor'];
export type Props = {
  item: Item;
  // The reasons the entry's row in the list shows, if the row is loaded;
  // the strip's own reasons take over once they are read.
  rowReasons: readonly Reason[];
  userId: string;
  collectionTypes: CollectionType[];
  canAdminister: boolean;
  onBack: () => void;
  onOpenEntryPage: (place: EntryPlace) => void;
  // Shows another entry in the panel (one suggested as the same album).
  onShow: (item: string) => void;
  onRemove: () => void;
  onOpenSettings: (section: string) => void;
  onOpenWork: (work: string) => void;
  onChanged: (item: Item) => void;
  onSessionExpired: () => void;
};
const leavingWords = {
  entry: 'opens the entry page',
  settings: 'opens Settings',
  activity: 'opens Activity',
};

export default function ReviewEntryPanel({
  item,
  rowReasons,
  userId,
  collectionTypes,
  canAdminister,
  onBack,
  onOpenEntryPage,
  onShow,
  onRemove,
  onOpenSettings,
  onOpenWork,
  onChanged,
  onSessionExpired,
}: Props) {
  const type = collectionType(item.domain.module);
  const context = entryFixContext(item, type, canAdminister);
  const canEdit = item.content_permissions.can_edit && !item.deleted;
  const body = useRef<HTMLDivElement>(null);
  // The entry's reasons as the strip last read them, so "Open the entry
  // page" lands at the first one even when the panel was opened from a link
  // and its row isn't loaded.
  const [stripReasons, setStripReasons] = useState<readonly Reason[]>();
  // A strip fix changes what the parts below read; they read again, unless
  // they hold unsaved typing.
  const [reads, setReads] = useState(0);
  // A strip button for a section of the panel: once its part has loaded,
  // bring it into view and focus its heading (parts load lazily).
  const [pending, setPending] = useState<{ reach: () => boolean; until: number }>();
  useEffect(() => {
    if (!pending) return;
    let frame = 0;
    const step = () => {
      if (pending.reach() || Date.now() > pending.until) {
        setPending(undefined);
        return;
      }
      frame = requestAnimationFrame(step);
    };
    step();
    return () => cancelAnimationFrame(frame);
  }, [pending]);
  function go(fix: ProblemFix) {
    const next = panelFix(fix);
    if (next.kind === 'section') {
      const { section, fallback } = next;
      setPending({ reach: () => reachSection(section, fallback), until: Date.now() + 8000 });
    } else if (next.kind === 'entry') onOpenEntryPage(next.place);
    else if (next.kind === 'remove') onRemove();
    else if (next.kind === 'settings') onOpenSettings(next.section);
    else if (next.kind === 'work') onOpenWork(next.work);
  }
  const fixed = (next: Item) => {
    onChanged(next);
    if (!body.current?.querySelector('[data-unsaved="true"]')) setReads((v) => v + 1);
  };
  const leaving = (fix: ProblemFix) => {
    const to = leadsTo(panelFix(fix));
    return to && leavingWords[to];
  };
  return (
    <>
      <div className="review-panel-nav">
        <button type="button" className="care-return" onClick={onBack}>
          Back to the list
        </button>
        <button
          type="button"
          onClick={() => onOpenEntryPage(openingPlace(stripReasons ?? rowReasons, context))}
        >
          Open the entry page
        </button>
      </div>
      <header>
        <Thumbnail item={item} />
        <div>
          <h2>{item.title}</h2>
          {item.subtitle && <p>{item.subtitle}</p>}
          <ReviewImportOrigin item={item} />
          {canEdit && (
            <div className="button-row">
              <button type="button" onClick={onRemove}>
                Remove or delete…
              </button>
            </div>
          )}
        </div>
      </header>
      <ReviewTocSummary item={item} />
      <ProblemStrip
        item={item}
        curation={canEdit}
        context={context}
        onGo={go}
        onChanged={fixed}
        onSessionExpired={onSessionExpired}
        leaving={leaving}
        empty={<p>Nothing on this entry needs you now.</p>}
        onReasons={setStripReasons}
      />
      {canEdit && (
        <div key={reads} ref={body} className="review-entry-fixes">
          <section aria-labelledby="review-identity-heading">
            <h3 id="review-identity-heading">Identity</h3>
            <IdentityParts
              type={type}
              userId={userId}
              item={item}
              onChanged={onChanged}
              onOpenEntry={onShow}
              onSessionExpired={onSessionExpired}
            />
          </section>
          {/* An import's details may save another entry (its files went there); the panel shows that one, as the entry page opens it. */}
          <section aria-labelledby="review-import-history">
            <h3 id="review-import-history">Import history</h3>
            <LazyManagement
              name="curation"
              props={{
                section: 'history',
                item,
                collectionTypes,
                onSaved: (saved: Item) => {
                  if (saved.id === item.id) onChanged(saved);
                  else onShow(saved.id);
                },
                onSessionExpired,
              }}
            />
          </section>
          <p className="muted">
            {item.supports_listening
              ? 'Tracks, copies, files and attachments are on the entry page.'
              : 'Copies, files and attachments are on the entry page.'}
          </p>
        </div>
      )}
    </>
  );
}
