import React, { useEffect, useState, collectionTypeOf } from '@collector/runtime';
import InboxPackageChooser from './inbox-package-chooser';
import ManualEntry from './manual-entry';
import { LazyManagement } from '@collector/runtime';
import type { FolderLayout } from './add-model';
import type { ImportsState } from './library-imports';
import {
  readDrop,
  type DropEntry,
  type ReceiptFiles,
  type SourceChoice,
} from './add-sources-model';
import { CollectionChooser, useCollectionSearch } from '../shared/collection-chooser';

// Add page, step one: where things come from. This computer (one drop area
// with two pickers), a server folder, email receipts, or no files at all.
// The check step (A1, A2) follows for the first two. Owned by chunk A3.
export function SourceChooser({
  state,
  children,
}: {
  state: ImportsState;
  children: React.ReactNode;
}) {
  const {
    collection,
    attach,
    onQuery,
    destination,
    setDestination,
    pending,
    sourceBusy,
    reviewLocked,
    start,
    currentCollection,
    collectionStatus,
    onRetrySelected,
    onSessionExpired,
    choice,
    chooseSource,
    manual,
    receipt,
    dropReceipt,
    musicCollection,
    packages,
  } = state;
  const noun = collectionTypeOf(currentCollection).nouns.entry;
  // Adding files to one entry: receipts and "no files" don't apply.
  const offered: { id: SourceChoice; label: string }[] = [
    { id: 'computer', label: 'This computer' },
    { id: 'server', label: 'Server folder' },
    ...(attach
      ? []
      : [
          { id: 'receipts' as const, label: 'Email receipts' },
          { id: 'record' as const, label: 'No files, just record it' },
        ]),
  ];
  const files = choice === 'computer' || choice === 'server';
  return (
    <>
      <h2>Choose</h2>
      {attach && (
        <p className="notice">
          {destination?.id === attach ? (
            <>
              Adding files to <strong>{destination.title}</strong>. One folder is added to it; with
              several, choose in the check which one.
            </>
          ) : (
            `Loading the ${noun.one} to add files to…`
          )}{' '}
          <button
            onClick={() => {
              setDestination(null);
              onQuery({ attach: '' });
            }}
          >
            Add as new {noun.many} instead
          </button>
        </p>
      )}
      {pending && (
        <p className="notice">
          An import you started hasn’t finished saving.{' '}
          <button disabled={sourceBusy} onClick={() => void start()}>
            Finish starting it
          </button>
        </p>
      )}
      {!collection ? (
        <ChooseCollection
          onChoose={(id) => onQuery({ collection: id })}
          onSessionExpired={onSessionExpired}
        />
      ) : (
        <>
          {collectionStatus.kind === 'loading' && <p role="status">Loading the collection…</p>}
          {collectionStatus.kind === 'failed' && (
            <p role="alert" className="notice error">
              The collection couldn’t be loaded, so files can’t be chosen yet.{' '}
              {collectionStatus.error}{' '}
              <button type="button" onClick={onRetrySelected}>
                Retry
              </button>
            </p>
          )}
          <fieldset className="add-source-choice" disabled={reviewLocked}>
            <legend>Add from</legend>
            {offered.map((option) => (
              <label key={option.id}>
                <input
                  type="radio"
                  name="add-source"
                  value={option.id}
                  checked={choice === option.id}
                  onChange={() => chooseSource(option.id)}
                />{' '}
                {option.label}
              </label>
            ))}
          </fieldset>
          {receipt && files && (
            <p className="notice add-receipt-note" role="status">
              Choose the files for <strong>{receipt.title}</strong> ({receipt.store}).
              {receipt.purchase && musicCollection
                ? ' The receipt’s store, date and order reference fill in the purchase details of downloaded music folders.'
                : ''}
              {packages.length
                ? ' The check below was made before; choosing files starts a new one for this receipt.'
                : ''}{' '}
              {receipt.order.status === 'unknown' ||
              receipt.order.title.startsWith('Unparsed receipt')
                ? 'This receipt can’t be recorded until its title and status are checked with Record purchase, so it stays in Email receipts after the import. '
                : `Once they are imported, the receipt is recorded on the new ${noun.one} while Add is open in this browser. `}
              <button type="button" onClick={dropReceipt}>
                Not for this receipt
              </button>
            </p>
          )}
          {choice === 'computer' && <ComputerSource state={state} />}
          {choice === 'server' && <ServerFolderSource state={state} />}
          {choice === 'receipts' && collectionStatus.kind === 'ready' && (
            <ReceiptsSource state={state} />
          )}
          {/* Kept mounted once opened, so typed details survive a look at another source. */}
          {manual && currentCollection && (
            <div hidden={choice !== 'record'}>
              <ManualEntry collection={currentCollection} onSessionExpired={onSessionExpired} />
            </div>
          )}
          {files && children}
        </>
      )}
    </>
  );
}

// One labelled drop area for folders and files, with a picker for each. When
// a saved check is waiting for its files again (after a reload), the same area
// takes them back; "Start a new check instead" throws that check away so other
// files can be chosen. A check whose import already started (`pending`) is
// never thrown away here.
function ComputerSource({ state }: { state: ImportsState }) {
  const {
    musicCollection,
    folderLayout,
    setFolderLayout,
    files,
    chooseFiles,
    reviewLocked,
    sourceBusy,
    needsReviewedFiles,
    reviewedFolder,
    reselectReviewedFiles,
    discardCheck,
    pending,
    setError,
    fail,
    currentCollection,
    collectionStatus,
  } = state;
  const [over, setOver] = useState(false);
  const noun = collectionTypeOf(currentCollection).nouns.entry;
  const again = needsReviewedFiles;
  // Until the collection's type is known a folder can't be read right, so
  // the pickers wait (the page says why).
  const waiting = collectionStatus.kind !== 'ready';
  const locked = waiting || (again ? sourceBusy : reviewLocked);
  function take(selected: File[], folder: boolean) {
    if (!selected.length) return;
    if (again) reselectReviewedFiles(selected);
    else void chooseFiles(selected, folder);
  }
  // A drop that misses the area would make the browser open the file in
  // place of the app, so the whole window refuses drops while this shows.
  useEffect(() => {
    const refuse = (event: DragEvent) => {
      if (!event.defaultPrevented) {
        event.preventDefault();
        if (event.dataTransfer) event.dataTransfer.dropEffect = 'none';
      }
    };
    window.addEventListener('dragover', refuse);
    window.addEventListener('drop', refuse);
    return () => {
      window.removeEventListener('dragover', refuse);
      window.removeEventListener('drop', refuse);
    };
  }, []);
  function drop(event: React.DragEvent) {
    // Always take the drop, or the browser opens the file in place of the app.
    event.preventDefault();
    setOver(false);
    if (locked) {
      setError(
        waiting
          ? 'The collection is still loading. Drop the files again once it has loaded.'
          : pending && !again && !sourceBusy
            ? 'An import you started hasn’t finished saving. Press Finish starting it, then drop the files again.'
            : 'Wait until the current step finishes, then drop the files again.',
      );
      return;
    }
    // The entries must be read while the drop event lasts.
    const entries = Array.from(event.dataTransfer.items)
      .filter((item) => item.kind === 'file')
      .map((item) => item.webkitGetAsEntry() as unknown as DropEntry | null);
    const loose = Array.from(event.dataTransfer.files);
    void readDrop(entries, undefined, loose)
      .then((result) => {
        if ('error' in result) setError(result.error);
        else {
          setError('');
          take(result.files, result.folder);
        }
      })
      .catch(fail);
  }
  function hover(event: React.DragEvent) {
    event.preventDefault();
    event.dataTransfer.dropEffect = locked ? 'none' : 'copy';
    setOver(!locked);
  }
  return (
    <section className="add-computer" aria-label="Files from this computer">
      <div
        className={`add-drop${over ? ' over' : ''}${locked ? ' locked' : ''}`}
        onDragEnter={hover}
        onDragOver={hover}
        onDragLeave={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setOver(false);
        }}
        onDrop={drop}
      >
        <p className="add-drop-title">
          {again
            ? `Drop the same ${reviewedFolder ? 'folder' : 'files'} again to continue this check`
            : 'Drop folders or files here'}
        </p>
        <p className="muted">
          {again
            ? `Your choices are saved, but the browser needs the files again before it can send them.${pending ? '' : ' If you no longer have them, start a new check instead.'}`
            : `A folder can hold one ${noun.one} or many. Loose files make one ${noun.one}.`}
        </p>
        <div className="add-drop-buttons">
          {again ? (
            <>
              <Picker
                label={
                  reviewedFolder ? 'Choose the same folder again' : 'Choose the same files again'
                }
                folder={reviewedFolder}
                disabled={locked}
                onPick={(files) => take(files, reviewedFolder)}
              />
              {!pending && (
                <button type="button" disabled={sourceBusy} onClick={() => void discardCheck()}>
                  Start a new check instead
                </button>
              )}
            </>
          ) : (
            <>
              <Picker
                label="Choose folders"
                folder
                disabled={locked}
                onPick={(files) => take(files, true)}
              />
              <Picker
                label="Choose files"
                disabled={locked}
                onPick={(files) => take(files, false)}
              />
            </>
          )}
        </div>
      </div>
      {musicCollection && !again && (
        <label className="add-folder-layout">
          Folder layout
          <select
            aria-label="Folder layout"
            value={folderLayout}
            disabled={reviewLocked}
            onChange={(event) => {
              const layout = event.target.value as FolderLayout;
              if (files[0]?.webkitRelativePath) void chooseFiles(files, true, layout);
              else setFolderLayout(layout);
            }}
          >
            <option value="auto">Best guess</option>
            <option value="items">Each folder inside is one {noun.one} or disc</option>
            <option value="album">The chosen folder is one {noun.one}</option>
          </select>
        </label>
      )}
    </section>
  );
}

// A file picker drawn as a button. The input keeps the label as its name.
function Picker({
  label,
  folder = false,
  disabled,
  onPick,
}: {
  label: string;
  folder?: boolean;
  disabled: boolean;
  onPick: (files: File[]) => void;
}) {
  return (
    <label className={`add-pick${disabled ? ' disabled' : ''}`}>
      <span>{label}</span>
      <input
        type="file"
        multiple
        {...(folder ? { webkitdirectory: '' } : {})}
        disabled={disabled}
        onChange={(event) => {
          const picked = Array.from(event.target.files || []);
          event.target.value = '';
          onPick(picked);
        }}
      />
    </label>
  );
}

function ServerFolderSource({ state }: { state: ImportsState }) {
  const {
    collection,
    inboxes,
    label,
    setLabel,
    selectedInbox,
    setSelectedInbox,
    sourceBusy,
    reviewLocked,
    previewInbox,
  } = state;
  if (!inboxes) return <p role="status">Loading server folders…</p>;
  if (!inboxes.length)
    return (
      <p className="notice" role="note">
        No server folders are set up. A server administrator adds them under <code>[inboxes]</code>{' '}
        in the server’s configuration file.
      </p>
    );
  return (
    <section className="add-server" aria-label="Server folder">
      <label>
        Server folder
        <select
          aria-label="Server folder"
          value={label}
          disabled={sourceBusy}
          onChange={(e) => setLabel(e.target.value)}
        >
          {inboxes.map((i) => (
            <option key={i.label}>{i.label}</option>
          ))}
        </select>
      </label>
      <InboxPackageChooser
        collectionId={collection}
        label={label}
        multiple
        selected={selectedInbox}
        onSelect={setSelectedInbox}
        disabled={sourceBusy}
      />
      <button
        className="primary"
        disabled={reviewLocked || !selectedInbox.length}
        onClick={() => void previewInbox()}
      >
        Check folders
      </button>
    </section>
  );
}

// Receipts found in mail. Recording one can make or pick the entry and then
// lead to adding its files; "Add its files" goes to the files first.
function ReceiptsSource({ state }: { state: ImportsState }) {
  const {
    userId,
    collection,
    currentCollection,
    onSessionExpired,
    onChanged,
    setReceipt,
    dropReceipt,
    chooseSource,
    onQuery,
  } = state;
  const type = collectionTypeOf(currentCollection);
  return (
    <section className="add-receipts" aria-label="Email receipts">
      <p className="muted">
        Receipts found in your email wait here. The mail connection is in Settings → This collection
        → Email receipts.
      </p>
      <LazyManagement
        key={collection}
        name="purchase-inbox"
        props={{
          userId,
          collection,
          canCurate: true,
          canCreate: type.purchasesCreateEntries,
          noun: type.nouns.entry.one,
          onSessionExpired,
          onChanged,
          onAddFiles: (receipt: ReceiptFiles) => {
            setReceipt(receipt);
            chooseSource('computer');
          },
          onAddFilesTo: (item: string) => {
            dropReceipt();
            onQuery({ attach: item, tab: 'computer' });
          },
        }}
      />
    </section>
  );
}

// With no collection in the address, Add asks for one. It searches every
// collection the person can add to, with More past the first page, using
// the same search as the other collection choosers.
function ChooseCollection({
  onChoose,
  onSessionExpired,
}: {
  onChoose: (id: string) => void;
  onSessionExpired: () => void;
}) {
  const choices = useCollectionSearch('', { minRole: 1 }, undefined, onSessionExpired);
  return (
    <CollectionChooser
      label="Collection"
      value=""
      onChange={onChoose}
      choices={choices}
      selectable={(item) => item.content_permissions.can_edit}
    />
  );
}
