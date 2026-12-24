import React, { useEffect, useState } from '@collector/runtime';
import ActionMenu from '../shared/action-menu';
import PurchaseFields from '../entry/purchase-fields';
import { checkFolder, digitalPackage, folderKey, type Package } from './add-model';
import {
  groupName,
  groupCopies,
  openSuggestions,
  purchaseTargets,
  sharedPurchase,
  tickedPositions,
  type Unit,
  unitPositions,
} from './add-grouping-model';
import type { ImportsState } from './library-imports';

// Add page grouping: suggested albums, ticking rows to group them, a group's
// own row, skipped folders, and purchase details for every folder at once.
// The rules that keep files safe live in add-grouping-model.ts. Owned by
// chunk A2.

const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;
const folderTitle = (state: ImportsState, pos: number) =>
  state.plans[pos]?.default_title || state.packages[pos]?.package.source.package_name || '';
// "A and B", or "A, B and C".
const both = (list: string[]) =>
  list.length > 1
    ? `${list.slice(0, -1).join(', ')} and ${list[list.length - 1]}`
    : (list[0] ?? '');

// Ticking needs a music collection (folders become discs of one album) and
// at least two folders still in the check.
export function canGroup(state: ImportsState) {
  return state.musicCollection && state.packages.filter((entry) => !entry.skipped).length > 1;
}

export function GroupingSuggestions({ state }: { state: ImportsState }) {
  const {
    suggestions,
    packages,
    dismissed,
    suggestionBox,
    reviewLocked,
    applySuggestion,
    dismissSuggestion,
  } = state;
  const open = openSuggestions(suggestions, packages, dismissed);
  if (!open.length) return null;
  return (
    <section
      ref={suggestionBox}
      tabIndex={-1}
      className="album-suggestions"
      aria-label="Suggested albums"
    >
      {open.map((group) => (
        <div className="suggestion-row" key={group.key}>
          <span className="row-text">
            <strong>{both(group.members.map((member) => folderTitle(state, member.index)))}</strong>
            <small>Look like discs of one album{group.title ? `: ${group.title}` : ''}</small>
          </span>
          <button type="button" disabled={reviewLocked} onClick={() => applySuggestion(group)}>
            Group
          </button>
          <button
            type="button"
            disabled={reviewLocked}
            onClick={() => dismissSuggestion(group.key)}
          >
            Keep separate
          </button>
        </div>
      ))}
    </section>
  );
}

// The tick at the start of a row; a group's tick covers all its folders.
export function TickBox({
  state,
  unit,
  title,
}: {
  state: ImportsState;
  unit: Unit;
  title: string;
}) {
  const { packages, ticked, setTicked, reviewLocked } = state;
  if (!canGroup(state)) return null;
  const keys = unitPositions(unit).map((pos) => folderKey(packages[pos]));
  const checked = keys.every((key) => ticked.has(key));
  return (
    <input
      type="checkbox"
      className="check-tick"
      aria-label={`Tick ${title}`}
      disabled={reviewLocked}
      checked={checked}
      onChange={(event) => {
        const on = event.currentTarget.checked;
        setTicked((current) => {
          const next = new Set(current);
          for (const key of keys) {
            if (on) next.add(key);
            else next.delete(key);
          }
          return next;
        });
      }}
    />
  );
}

// Shown in the pinned bar while rows are ticked, so the button is always in
// reach however far down the ticked rows are.
export function TickBar({ state }: { state: ImportsState }) {
  const { packages, ticked, setTicked, groupTicked, reviewLocked } = state;
  const positions = tickedPositions(packages, ticked);
  if (!positions.length || !canGroup(state)) return null;
  return (
    <div className="check-tick-bar" role="group" aria-label="Ticked folders">
      <span>
        {plural(positions.length, 'folder', 'folders')} ticked
        {positions.length < 2 ? '. Tick another to group them.' : ''}
      </span>
      <button
        type="button"
        disabled={reviewLocked || positions.length < 2}
        onClick={() => groupTicked(positions)}
      >
        Group as one album
      </button>
      <button type="button" onClick={() => setTicked(new Set())}>
        Clear
      </button>
    </div>
  );
}

// A group shows as one row so you can see it took. Its folders sit inside,
// in the order they import; the discs are numbered from their tags, then
// their folder names, then this order.
export function GroupRow({
  state,
  unit,
  children,
}: {
  state: ImportsState;
  unit: Extract<Unit, { kind: 'group' }>;
  children: React.ReactNode;
}) {
  const { packages, plans, expanded, setExpanded, reviewLocked, ungroupFolders, groupTitle } =
    state;
  const { key, positions } = unit;
  const rowKey = `group:${key}`;
  const title = groupName(packages, plans, positions);
  const deciding = positions.some((pos) => checkFolder(packages[pos], plans[pos]).decision);
  const open = deciding || expanded.has(rowKey);
  const toggle = () =>
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(rowKey)) next.delete(rowKey);
      else next.add(rowKey);
      return next;
    });
  const tracks = positions.reduce(
    (sum, pos) =>
      sum + ((packages[pos].package.album_tracks ?? plans[pos]?.music_layout?.tracks)?.length ?? 0),
    0,
  );
  const copies = groupCopies(packages, positions).filter(Boolean);
  const destination = packages[positions[0]].destination;
  const facts = [
    `One album from ${both(positions.map((pos) => folderTitle(state, pos)))}`,
    tracks ? plural(tracks, 'track', 'tracks') : '',
    copies.length > 1 ? `${copies.length} copies: ${both(copies)}` : '',
  ]
    .filter(Boolean)
    .join(' · ');
  return (
    <div className={`check-folder check-album-group${open ? ' open' : ''}`} tabIndex={-1}>
      <div className="check-folder-line">
        <TickBox state={state} unit={unit} title={title} />
        <span className="row-text">
          <strong>{title}</strong>
          <small>{facts}</small>
          {deciding && (
            <small className="check-folder-reason">A folder in this group needs you.</small>
          )}
        </span>
        <span className="check-folder-actions">
          <button type="button" disabled={reviewLocked} onClick={() => ungroupFolders(key)}>
            Ungroup
          </button>
          {!deciding && (
            <ActionMenu label={`More for ${title}`}>
              <button type="button" onClick={toggle}>
                {open ? 'Hide folders' : 'Show folders'}
              </button>
            </ActionMenu>
          )}
        </span>
      </div>
      {open && (
        <div className="check-folder-details">
          <label>
            Album title (optional)
            <input
              disabled={reviewLocked}
              value={destination.destination === 'album_group' ? (destination.title ?? '') : ''}
              placeholder="Leave empty to use the lookup, or the first folder’s name"
              onChange={(e) => groupTitle(key, e.target.value)}
            />
          </label>
          <p className="muted">
            Discs are numbered from their tags, then their folder names, then this order. Folders
            with the same copy label are one copy; give a folder its own label in its details if it
            is a different copy.
          </p>
          <div className="check-group-members">{children}</div>
        </div>
      )}
    </div>
  );
}

// The copy label of a folder that is grouped or added to an existing entry
// and is not a download (a download is "Digital purchase").
export function CopyLabelField({
  state,
  entry,
  position,
}: {
  state: ImportsState;
  entry: Package;
  position: number;
}) {
  const { setPackages, reviewLocked } = state;
  if (
    entry.destination.destination === 'separate' ||
    (state.musicCollection && digitalPackage(entry))
  )
    return null;
  return (
    <label>
      Copy label
      <input
        disabled={reviewLocked}
        placeholder="For example: purchased copy A"
        value={entry.destination.copy_key}
        onChange={(e) => {
          const copy_key = e.target.value;
          setPackages((v) =>
            v.map((a, i) =>
              i === position && a.destination.destination !== 'separate'
                ? { ...a, destination: { ...a.destination, copy_key } }
                : a,
            ),
          );
        }}
      />
    </label>
  );
}

// Folders left out of this import. Their files stay where they are.
export function SkippedFolders({ state }: { state: ImportsState }) {
  const { checked, reviewLocked, restoreFolder } = state;
  if (!checked.skipped.length) return null;
  return (
    <section className="check-group check-skipped" aria-label="Skipped folders" tabIndex={-1}>
      <h3>{plural(checked.skipped.length, 'folder', 'folders')} skipped</h3>
      <p className="muted">
        Left out of this import. Nothing is deleted; the files stay where they are.
      </p>
      <div className="striped-imports">
        {checked.skipped.map((pos) => (
          <div className="check-folder" key={folderKey(state.packages[pos])}>
            <div className="check-folder-line">
              <span className="row-text">
                <strong>{folderTitle(state, pos)}</strong>
              </span>
              <button type="button" disabled={reviewLocked} onClick={() => restoreFolder(pos)}>
                Bring back
              </button>
            </div>
          </div>
        ))}
      </div>
    </section>
  );
}

// Skips a folder and keeps focus on the page.
export function skipAndFocus(state: ImportsState, pos: number) {
  state.skip(pos);
  requestAnimationFrame(() => document.querySelector<HTMLElement>('.check-skipped')?.focus());
}

// One set of purchase details for every download in the check. Per-album
// details are changed later on the entry's Copies tab.
export function PurchaseForAll({ state }: { state: ImportsState }) {
  const { packages, plans, busy, pending, reviewLocked, purchaseAll, reviewVersion } = state;
  const shared = sharedPurchase(packages, plans);
  const [open, setOpen] = useState(false);
  // Once shown, the form stays open while its fields are cleared.
  useEffect(() => {
    if (shared.any && !open) setOpen(true);
  }, [shared.any, open]);
  if (!shared.targets) return null;
  const showing = open || shared.any;
  const count = purchaseTargets(packages, plans).length;
  if (!showing)
    return (
      <p>
        <button type="button" disabled={reviewLocked} onClick={() => setOpen(true)}>
          Add purchase details to all
        </button>
      </p>
    );
  return (
    <section className="check-group check-purchase" aria-label="Purchase details">
      <p className="muted">
        Saved with each of the {plural(count, 'digital music folder', 'digital music folders')} in
        this import. Change one album’s details later on its Copies tab.
        {shared.differing
          ? ` ${plural(shared.differing, 'folder already has', 'folders already have')} other details; changing these replaces them.`
          : ''}
      </p>
      <PurchaseFields
        key={reviewVersion}
        value={shared.value}
        disabled={busy || !!pending}
        onChange={purchaseAll}
      />
      <button
        type="button"
        disabled={busy || !!pending}
        onClick={() => {
          purchaseAll(null);
          setOpen(false);
        }}
      >
        Remove purchase details
      </button>
    </section>
  );
}
