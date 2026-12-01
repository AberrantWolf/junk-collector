import ImportFileTree from './import-file-tree';
import { compareImportFiles } from './import-file-order';
import { opusBitrates, type ImportPreparationChoice } from '../shared/audio-profiles';
import React, {
  useEffect,
  useRef,
  useState,
  typeIdsWhere,
  typeName,
  collectionType,
} from '@collector/runtime';
import ActionMenu from '../shared/action-menu';
import DestinationChooser from './destination-chooser';
import { bytes } from '../shared/work-progress';
import {
  digitalPackage,
  ShowMore,
  checkFolder,
  folderFacts,
  folderDestination,
  flacOutcome,
  folderKey,
  type S,
  type Item,
  type Plan,
} from './add-model';
import type { ImportsState } from './library-imports';
import {
  GroupingSuggestions,
  GroupRow,
  TickBox,
  TickBar,
  CopyLabelField,
  SkippedFolders,
  PurchaseForAll,
  skipAndFocus,
} from './add-grouping';
import { confirmUnreadablePrices } from '../entry/purchase-fields';
import { checkUnits, unitKey, type Unit } from './add-grouping-model';
import { CollectionChooser, useCollectionSearch } from '../shared/collection-chooser';

// Add page check step. Owned by chunk A1.
// Order on screen, the same for any number of folders: the summary; folders
// that need a decision (open); folders with a note; ready folders, one line
// each with their details behind the row's menu; then the options and Start
// import, pinned to the bottom of the window.
// Grouping (A2) fills the suggestion slot, the ticks, group rows, skipped
// folders and purchase details for all; sources (A3) sit above this step;
// after the import (A4) replaces it.

const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;
// "A, B and 3 more": a few names, then a count.
// Types whose folders Add imports as playable albums: the ones that ask how
// a folder is laid out.
const albumTypes = typeIdsWhere((type) => type.add.asksFolderLayout);
// What those types make, in their own words ("albums", "albums or audiobooks").
const albumNouns = [...new Set(albumTypes.map((id) => collectionType(id).nouns.entry.many))].join(
  ' or ',
);

// Offers every collection of one album type the person can add to, through
// the shared collection search (with More past the first page), not the
// shell's first page of collections. The label names the type, worded with
// no article so any type's name reads right. With none to offer, it says so
// and how to get one instead of an empty search.
function SwitchCollection({
  module,
  disabled,
  onChoose,
  onSessionExpired,
}: {
  module: string;
  disabled: boolean;
  onChoose: (id: string) => void;
  onSessionExpired: () => void;
}) {
  const choices = useCollectionSearch('', { minRole: 1, module }, undefined, onSessionExpired);
  const name = typeName(module)?.toLowerCase();
  const kind = name ? `${name} collection` : 'collection of this type';
  if (!choices.search && !choices.loading && !choices.error && !choices.items.length)
    return (
      <p>
        There’s no {kind} you can add to. An administrator can create one in Settings → Server →
        Collections, or give you access to one.
      </p>
    );
  return (
    <CollectionChooser
      label={`${kind[0].toUpperCase()}${kind.slice(1)} to switch to`}
      value=""
      onChange={onChoose}
      choices={choices}
      disabled={disabled}
      selectable={(item) => item.content_permissions.can_edit}
    />
  );
}

// What switching does with this check, said before the person switches.
function switchNote(kind: ImportsState['carry']['kind']) {
  const stays = 'This check, with your grouping choices, stays saved here.';
  if (kind === 'files') return `The same files are checked again there. ${stays}`;
  if (kind === 'inbox')
    return `The same server folders, except any skipped here, are checked again there. ${stays}`;
  if (kind === 'reselect')
    return 'First choose the same files again above: after a reload the browser needs them again before they can be checked in another collection.';
  return 'Every folder is skipped, so there is nothing to take to another collection. Bring one back first.';
}

const names = (list: string[]) =>
  list.length > 3
    ? `${list.slice(0, 2).join(', ')} and ${list.length - 2} more`
    : list.length > 1
      ? `${list.slice(0, -1).join(', ')} and ${list[list.length - 1]}`
      : (list[0] ?? '');

// Wide windows show the options in the pinned bar; narrow ones fold them so
// the bar stays one line tall.
function useWide() {
  const query = '(min-width: 701px)';
  const [wide, setWide] = useState(
    () => typeof matchMedia !== 'function' || matchMedia(query).matches,
  );
  useEffect(() => {
    if (typeof matchMedia !== 'function') return;
    const list = matchMedia(query);
    const update = () => setWide(list.matches);
    update();
    list.addEventListener('change', update);
    return () => list.removeEventListener('change', update);
  }, []);
  return wide;
}

export function CheckStep({ state }: { state: ImportsState }) {
  const {
    packages,
    checked,
    raised,
    setRaised,
    readyLimit,
    setReadyLimit,
    unassigned,
    unassignedPage,
    setUnassignedPage,
    reviewingAudioOutsideMusic,
    currentCollection,
    reviewLocked,
    switchCollection,
    carry,
    onSessionExpired,
  } = state;
  const deciding = checked.decide.map((pos) => folderKey(packages[pos]));
  useEffect(() => {
    if (deciding.some((key) => !raised.has(key)))
      setRaised((current) => new Set([...current, ...deciding]));
  }, [deciding.join('\n'), raised]);
  if (!packages.length) return null;
  // A group is one row, placed with its most pressing folder.
  const units = checkUnits(packages, checked, raised);
  const decisionRows = units.decide,
    noted = units.noted,
    ready = units.ready;
  const unitRow = (unit: Unit) => (
    <UnitRow key={`${state.reviewVersion}:${unitKey(unit, packages)}`} state={state} unit={unit} />
  );
  const included = packages.length - checked.skipped.length;
  return (
    <section className="check-step" aria-labelledby="check-step-heading">
      <h2 id="check-step-heading">Check</h2>
      <p className="check-summary">
        {plural(packages.length, 'folder', 'folders')} found
        {checked.skipped.length ? `, ${checked.skipped.length} skipped` : ''} ·{' '}
        {plural(checked.files, 'file', 'files')} · {bytes(checked.bytes)}
        {checked.skipped.length && included ? ' to import' : ''}
      </p>
      {reviewingAudioOutsideMusic && (
        <div className="notice" role="region" aria-label="Audio import destination">
          <p>
            <strong>{currentCollection?.name ?? 'This collection'}</strong> doesn’t make playable{' '}
            {albumNouns} from audio files. To import these files that way, switch collection.{' '}
            {switchNote(carry.kind)}
          </p>
          {albumTypes.map((module) => (
            <SwitchCollection
              key={module}
              module={module}
              disabled={reviewLocked || (carry.kind !== 'files' && carry.kind !== 'inbox')}
              onChoose={switchCollection}
              onSessionExpired={onSessionExpired}
            />
          ))}
        </div>
      )}
      <GroupingSuggestions state={state} />
      {decisionRows.length > 0 && (
        <section className="check-group" aria-label="Folders that need you">
          <h3>
            {checked.decide.length
              ? `${checked.decide.length} ${checked.decide.length === 1 ? 'needs' : 'need'} a decision`
              : 'Decisions made'}
          </h3>
          <div className="striped-imports">{decisionRows.map(unitRow)}</div>
        </section>
      )}
      {noted.length > 0 && (
        <section className="check-group" aria-label="Folders to look at">
          <h3>{plural(noted.length, 'folder', 'folders')} to look at</h3>
          <div className="striped-imports">{noted.map(unitRow)}</div>
        </section>
      )}
      {ready.length > 0 && (
        <section className="check-group" aria-label="Ready folders">
          <h3>{ready.length} ready</h3>
          <div className="striped-imports">{ready.slice(0, readyLimit).map(unitRow)}</div>
          {ready.length > readyLimit && (
            <ShowMore
              onMore={() => setReadyLimit((v) => v + 100)}
              label={`Show ${Math.min(100, ready.length - readyLimit)} more ready folders`}
            />
          )}
        </section>
      )}
      <SkippedFolders state={state} />
      <PurchaseForAll state={state} />
      {!!unassigned.length && (
        <details className="check-group">
          <summary>
            {plural(unassigned.length, 'file is', 'files are')} not in any folder and stay out of
            this import
          </summary>
          {unassigned.slice(unassignedPage * 100, unassignedPage * 100 + 100).map((n) => (
            <p key={n}>{n}</p>
          ))}
          <button disabled={!unassignedPage} onClick={() => setUnassignedPage((v) => v - 1)}>
            Previous files
          </button>{' '}
          Page {unassignedPage + 1} of {Math.ceil(unassigned.length / 100)}{' '}
          <button
            disabled={(unassignedPage + 1) * 100 >= unassigned.length}
            onClick={() => setUnassignedPage((v) => v + 1)}
          >
            Next files
          </button>
        </details>
      )}
      <StartBar state={state} />
    </section>
  );
}

function UnitRow({ state, unit }: { state: ImportsState; unit: Unit }) {
  if (unit.kind === 'folder')
    return <FolderRow state={state} pos={unit.pos} plan={state.plans[unit.pos]} />;
  return (
    <GroupRow state={state} unit={unit}>
      {unit.positions.map((pos) => (
        <FolderRow
          key={folderKey(state.packages[pos])}
          state={state}
          pos={pos}
          plan={state.plans[pos]}
          inGroup
        />
      ))}
    </GroupRow>
  );
}

// One folder. Inside a group (`inGroup`) it has no tick of its own and is
// not added to an existing entry; it can be taken out of the group instead.
function FolderRow({
  state,
  pos,
  plan,
  inGroup = false,
}: {
  state: ImportsState;
  pos: number;
  plan: Plan | undefined;
  inGroup?: boolean;
}) {
  const {
    packages,
    expanded,
    setExpanded,
    attach,
    destination,
    reviewLocked,
    musicCollection,
    takeOut,
  } = state;
  const p = packages[pos];
  const key = folderKey(p);
  const check = checkFolder(p, plan);
  const title = plan?.default_title || p.package.source.package_name;
  // A folder that needs a decision is open, and stays open once settled so
  // the person can see what they changed.
  const open = !!check.decision || expanded.has(key);
  useEffect(() => {
    if (check.decision)
      setExpanded((current) => (current.has(key) ? current : new Set(current).add(key)));
  }, [!!check.decision, key]);
  const toggle = () =>
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  // Inside a group the group row already says where the folder goes.
  const where = inGroup ? '' : folderDestination(p);
  const attachedId = p.destination.destination === 'existing' ? p.destination.item_id : undefined;
  const attached = attachedId !== undefined;
  // Opened from an entry's Files tab, that entry is offered on every row.
  const offerDestination =
    attach && destination?.id === attach && attachedId !== attach ? destination : null;
  const row = useRef<HTMLDivElement>(null);
  // Opens the details and moves to the search for an existing entry.
  const chooseExisting = () => {
    setExpanded((current) => new Set(current).add(key));
    requestAnimationFrame(() => {
      const toggle = row.current?.querySelector<HTMLButtonElement>(
        '.destination-chooser button[aria-expanded]',
      );
      if (toggle?.getAttribute('aria-expanded') === 'false') toggle.click();
      requestAnimationFrame(() => {
        const search = row.current?.querySelector<HTMLElement>(
          '.destination-chooser input[type="search"]',
        );
        search?.scrollIntoView({ block: 'center' });
        search?.focus();
      });
    });
  };
  const tracks = p.package.album_tracks;
  const needsPlayback =
    !!plan?.music_layout && (tracks ? !tracks.length : plan.music_layout.needs_attention);
  return (
    <div ref={row} className={`check-folder${open ? ' open' : ''}`} tabIndex={-1}>
      <div className="check-folder-line">
        {!inGroup && <TickBox state={state} unit={{ kind: 'folder', pos }} title={title} />}
        <span className="row-text">
          <strong>{title}</strong>
          <small>{[folderFacts(p, plan), where].filter(Boolean).join(' · ')}</small>
          {check.decision ? (
            <small className="check-folder-reason">{check.decision}</small>
          ) : (
            state.raised.has(key) && <small className="check-folder-settled">✓ Decided</small>
          )}
          {check.note && <small className="check-folder-note">{check.note}</small>}
        </span>
        <span className="check-folder-actions">
          {check.note && !inGroup && (
            <button type="button" disabled={reviewLocked} onClick={() => skipAndFocus(state, pos)}>
              Skip
            </button>
          )}
          <ActionMenu label={`More for ${title}`}>
            {!check.decision && (
              <button type="button" onClick={toggle}>
                {open ? 'Hide details' : 'Show details'}
              </button>
            )}
            {!inGroup && offerDestination && (
              <button
                type="button"
                disabled={reviewLocked}
                onClick={() => attachTo(state, pos, offerDestination)}
              >
                Add to {offerDestination.title}
              </button>
            )}
            {!inGroup && (
              <button type="button" disabled={reviewLocked} onClick={chooseExisting}>
                Add to {attached ? 'a different' : 'an existing'}{' '}
                {musicCollection ? 'album' : 'entry'}…
              </button>
            )}
            {attached && (
              <button
                type="button"
                disabled={reviewLocked}
                onClick={() => attachTo(state, pos, null)}
              >
                Make it a new entry instead
              </button>
            )}
            {inGroup && (
              <button type="button" disabled={reviewLocked} onClick={() => takeOut(pos)}>
                Take out of group
              </button>
            )}
            <button type="button" disabled={reviewLocked} onClick={() => skipAndFocus(state, pos)}>
              Skip this folder
            </button>
          </ActionMenu>
        </span>
      </div>
      {open && (
        <FolderDetails
          state={state}
          pos={pos}
          plan={plan}
          needsPlayback={needsPlayback}
          inGroup={inGroup}
        />
      )}
    </div>
  );
}

function attachTo(state: ImportsState, pos: number, item: Item | null) {
  state.setPackages((current) =>
    current.map((entry, i) => {
      if (i !== pos) return entry;
      if (!item)
        return { ...entry, destination: { destination: 'separate' }, destinationItem: undefined };
      return {
        ...entry,
        destination: {
          destination: 'existing',
          item_id: item.id,
          expected_revision: item.revision,
          copy_key: digitalPackage(entry) ? 'Digital purchase' : '',
        },
        destinationItem: item,
      };
    }),
  );
}

// A folder's files, playback, copy label and the existing entry to add to.
// Grouping and purchase details are set for many folders at once instead.
function FolderDetails({
  state,
  pos,
  plan,
  needsPlayback,
  inGroup,
}: {
  state: ImportsState;
  pos: number;
  plan: Plan | undefined;
  needsPlayback: boolean;
  inGroup: boolean;
}) {
  const { packages, setPackages, reviewLocked, chooseAnchor, collection, busy } = state;
  const p = packages[pos];
  const fileSharingOrder = () =>
    p.package.files
      .map((file, fileIndex) => ({ file, fileIndex }))
      .sort((a, b) => compareImportFiles(a.file.name, b.file.name));
  // The folder's own entry; the page-wide one (from an entry's Files tab) is
  // never changed from a row.
  const attachedHere =
    p.destination.destination === 'existing' && p.destinationItem?.id === p.destination.item_id
      ? p.destinationItem
      : null;
  return (
    <div className="check-folder-details">
      {plan?.music_layout ? (
        <ImportFileTree
          files={p.package.files}
          manualGroups={p.manualFileGroups}
          layout={plan.music_layout}
          tracks={p.package.album_tracks ?? plan.music_layout.tracks}
          reviewed={p.package.album_tracks != null}
          disabled={reviewLocked}
          defaultOpen={needsPlayback}
          onFileOrder={(group, indices) =>
            setPackages((current) =>
              current.map((entry, i) => {
                if (i !== pos) return entry;
                const files = [...entry.package.files];
                const slots = [...indices].sort((a, b) => a - b);
                slots.forEach((slot, index) => {
                  files[slot] = entry.package.files[indices[index]];
                });
                const manualFileGroups = [...new Set([...(entry.manualFileGroups ?? []), group])];
                return { ...entry, manualFileGroups, package: { ...entry.package, files } };
              }),
            )
          }
          onTracks={(album_tracks) =>
            setPackages((current) =>
              current.map((entry, i) =>
                i === pos ? { ...entry, package: { ...entry.package, album_tracks } } : entry,
              ),
            )
          }
          onVisibility={(fileIndex, privateFile) =>
            setPackages((current) =>
              current.map((entry, i) =>
                i === pos
                  ? {
                      ...entry,
                      package: {
                        ...entry.package,
                        files: entry.package.files.map((file, j) =>
                          j === fileIndex
                            ? { ...file, visibility: privateFile ? 'curators' : 'shared' }
                            : file,
                        ),
                      },
                    }
                  : entry,
              ),
            )
          }
        />
      ) : (
        <>
          {!!plan?.anchors.length && (
            <label>
              Main file
              <select
                aria-label={`Main file for ${p.package.source.package_name}`}
                disabled={reviewLocked}
                value={p.package.anchor_file_index ?? ''}
                onChange={(e) =>
                  void chooseAnchor(pos, e.target.value === '' ? null : Number(e.target.value))
                }
              >
                <option value="">Choose a main file</option>
                {plan.anchors.map((a) => (
                  <option key={a.file_index} value={a.file_index}>
                    {a.label} · {p.package.files[a.file_index]?.name}
                  </option>
                ))}
              </select>
            </label>
          )}
          <details>
            <summary>Files · {p.package.files.length}</summary>
            <table className="import-original-table" aria-label="Original files">
              <colgroup>
                <col />
                <col className="import-size-column" />
                <col className="import-privacy-column" />
              </colgroup>
              <thead>
                <tr>
                  <th scope="col">File</th>
                  <th scope="col">Size</th>
                  <th scope="col">Curators only</th>
                </tr>
              </thead>
              <tbody className="striped-rows">
                {fileSharingOrder().map(({ file, fileIndex }) => (
                  <tr key={file.name}>
                    <th scope="row">{file.name}</th>
                    <td className="import-file-size">{bytes(file.bytes)}</td>
                    <td>
                      <input
                        type="checkbox"
                        aria-label={`Curators only: ${file.name}`}
                        disabled={reviewLocked}
                        checked={file.visibility === 'curators'}
                        onChange={(event) => {
                          const visibility = event.currentTarget.checked ? 'curators' : 'shared';
                          setPackages((current) =>
                            current.map((entry, i) =>
                              i === pos
                                ? {
                                    ...entry,
                                    package: {
                                      ...entry.package,
                                      files: entry.package.files.map((value, j) =>
                                        j === fileIndex ? { ...value, visibility } : value,
                                      ),
                                    },
                                  }
                                : entry,
                            ),
                          );
                        }}
                      />
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </details>
        </>
      )}
      <CopyLabelField state={state} entry={p} position={pos} />
      {!inGroup && (
        <DestinationChooser
          collectionId={collection}
          selected={attachedHere}
          emptyMode="create"
          disabled={busy || reviewLocked}
          onSelect={(item) => attachTo(state, pos, item)}
        />
      )}
    </div>
  );
}

// "Also save as": the extra format made after the import. The collection's
// own default is named, so nobody has to look it up.
function ExtraFormat({
  value,
  onChange,
  settings,
  plans,
  disabled,
}: {
  value: ImportPreparationChoice;
  onChange: (v: ImportPreparationChoice) => void;
  settings: S['OpusImportDefault'] | null | undefined;
  plans: Plan[];
  disabled: boolean;
}) {
  const count =
    settings?.scope === 'cd_and_digital'
      ? plans.length
      : settings?.scope === 'cd'
        ? plans.filter((plan) => plan.anchors.some((anchor) => anchor.selected)).length
        : 0;
  const fallback = count
    ? `Opus ${settings!.bitrate_kbps} kbps${count < plans.length ? ` for ${count} of ${plans.length} folders` : ''}`
    : 'nothing extra';
  return (
    <label>
      Also save as
      <select
        aria-label="Also save as"
        disabled={disabled}
        value={value}
        onChange={(e) => onChange(e.target.value as ImportPreparationChoice)}
      >
        <option value="default">
          Collection default · {settings === undefined ? 'Loading…' : fallback}
        </option>
        <option value="none">Nothing extra</option>
        <option
          value="flac"
          disabled={!plans.some((plan) => plan.preparation_available) && value !== 'flac'}
        >
          FLAC
        </option>
        {opusBitrates.map((rate) => (
          <option value={rate} key={rate}>
            Opus {rate} kbps
          </option>
        ))}
      </select>
    </label>
  );
}

function StartBar({ state }: { state: ImportsState }) {
  const {
    checked,
    packages,
    audioChoice,
    setAudioChoice,
    automatic,
    setAutomatic,
    preserveOnly,
    setPreserveOnly,
    musicCollection,
    opusDefault,
    reviewLocked,
    busy,
    hydrated,
    draftKey,
    needsReviewedFiles,
    pending,
    savedDraft,
    draft,
    start,
  } = state;
  const wide = useWide();
  // Skipped folders get no extra format and hold nothing up.
  const plans = state.plans.filter((_, pos) => !packages[pos]?.skipped);
  const allSkipped = !packages.some((entry) => !entry.skipped);
  // Only what the person asked for: said once FLAC is chosen. It never holds
  // Start: folders without a copy are imported without one.
  const flac =
    musicCollection && !preserveOnly && !pending
      ? flacOutcome(audioChoice, plans, state.flacUnavailable)
      : undefined;
  const waiting = checked.decide.filter(
    (pos) => checkFolder(packages[pos], state.plans[pos]).blocksStart,
  ).length;
  const blocked =
    busy ||
    allSkipped ||
    checked.blocked ||
    hydrated !== draftKey ||
    needsReviewedFiles ||
    (!pending &&
      musicCollection &&
      !preserveOnly &&
      audioChoice === 'default' &&
      opusDefault === undefined);
  const why = allSkipped
    ? 'Every folder is skipped. Bring one back to import it.'
    : waiting
      ? `${plural(waiting, 'folder needs', 'folders need')} a decision above.`
      : flac?.noEncoder
        ? 'This server can’t make FLAC copies (no FLAC encoder is set up), so every folder is imported with its original files only.'
        : flac
          ? `${flac.copies ? `FLAC copies for ${flac.copies} of ${flac.total} folders.` : 'No folder here gets a FLAC copy.'} No copy for ${names(flac.without)}${flac.unexplained ? ': they need none, or have nothing to play' : ''}.${flac.reasons.length ? ' ' + flac.reasons.join(' ') : ''}`
          : needsReviewedFiles
            ? 'Reselect the same files above to continue.'
            : savedDraft === draft
              ? 'Choices saved'
              : 'Saving choices…';
  const options = (
    <>
      <label>
        <input
          type="checkbox"
          checked={automatic && !preserveOnly}
          disabled={preserveOnly || reviewLocked}
          onChange={(e) => setAutomatic(e.target.checked)}
        />{' '}
        Look up names and covers
      </label>
      {musicCollection && !preserveOnly && (
        <ExtraFormat
          value={audioChoice}
          onChange={setAudioChoice}
          settings={opusDefault}
          plans={plans}
          disabled={reviewLocked}
        />
      )}
      <label>
        <input
          type="checkbox"
          checked={preserveOnly}
          disabled={reviewLocked}
          onChange={(e) => setPreserveOnly(e.target.checked)}
        />{' '}
        Save originals only (no lookups or extra formats)
      </label>
    </>
  );
  const chosen = preserveOnly
    ? 'originals only'
    : [
        automatic ? 'look up names and covers' : 'no lookups',
        musicCollection
          ? audioChoice === 'default'
            ? 'collection default'
            : audioChoice === 'none'
              ? 'nothing extra'
              : audioChoice === 'flac'
                ? 'also FLAC'
                : `also Opus ${audioChoice} kbps`
          : '',
      ]
        .filter(Boolean)
        .join(' · ');
  return (
    <div className="check-start-bar" role="region" aria-label="Start import">
      <TickBar state={state} />
      {wide ? (
        <div className="check-options">{options}</div>
      ) : (
        <details className="check-options">
          <summary>Options · {chosen}</summary>
          {options}
        </details>
      )}
      <div className="check-start">
        <span role="status" className={waiting ? 'check-start-why' : 'muted'}>
          {why}
        </span>
        <button
          className="primary"
          disabled={blocked}
          onClick={() => {
            if (confirmUnreadablePrices()) void start();
          }}
        >
          Start import
        </button>
      </div>
    </div>
  );
}
