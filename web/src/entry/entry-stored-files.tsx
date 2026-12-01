import React, { useState } from '../shared/runtime';
import type { components } from '../generated/api';
import { bytes } from '../shared/work-progress';
import { importTitles } from '../shared/import-origin';
import { AddFileToQueue, QueueNotice, RecordedChecks } from './entry-file-parts';

// The Files tab for someone who can't edit the entry: a viewer, anyone on the
// browsing address (where curation.js is never served), or a curator looking
// at a removed entry. It lists what is stored, read-only: each import's
// original files and the other files saved from them (extra formats), each a
// download, and the checks recorded for the entry with their outcomes.
//
// The server decides what a reader may see: it leaves files a viewer may not
// download out of the entry it sends, so every file listed here is one the
// download address serves to this reader. A removed entry lists its files by
// name only, since they can't be downloaded until it is restored. Nothing
// here reads a file's bytes.

type Item = components['schemas']['PresentedItem'];
type Capture = components['schemas']['PresentedCapture'];
type Representation = components['schemas']['PresentedRepresentation'];

function formatName(representation: Representation) {
  const kind =
    representation.role === 'lossless_derivative' ? 'Lossless extra format' : 'Extra format';
  const profile = representation.profile;
  return `${kind} · ${representation.format.toUpperCase()}${profile && 'bitrate_kbps' in profile && profile.bitrate_kbps ? ` ${profile.bitrate_kbps} kbps` : ''}`;
}

export default function EntryStoredFiles({
  item,
  onSessionExpired,
}: {
  item: Item;
  onSessionExpired: () => void;
}) {
  const [notice, setNotice] = useState<{ error: boolean; text: string }>();
  const imports = item.captures.filter((capture) =>
    capture.representations.some((value) => value.files.length > 0),
  );
  const titles = importTitles(imports);
  function fileList(representation: Representation, original: boolean) {
    return representation.files.map((file) => (
      <li key={`${representation.id}/${file.index}`}>
        {item.deleted ? (
          <span>{file.name}</span>
        ) : (
          <a
            href={`/api/v1/items/${item.id}/representations/${representation.id}/${file.index}`}
            download={file.name}
          >
            {file.name}
          </a>
        )}
        <small>{bytes(file.bytes)}</small>
        {original && (
          <AddFileToQueue
            item={item}
            representation={representation}
            file={file}
            onResult={setNotice}
          />
        )}
      </li>
    ));
  }
  return (
    <>
      <section aria-labelledby="entry-stored-files">
        <h3 id="entry-stored-files">Saved files</h3>
        <QueueNotice message={notice} />
        {!imports.length ? (
          <p className="muted">
            {item.captures.length
              ? 'No files you can download are saved for this entry.'
              : 'No files are saved for this entry.'}
          </p>
        ) : (
          imports.map((capture) => (
            <StoredImport
              key={capture.id}
              capture={capture}
              title={titles.get(capture.id)!}
              fileList={fileList}
            />
          ))
        )}
      </section>
      <RecordedChecks item={item} onSessionExpired={onSessionExpired} />
    </>
  );
}

function StoredImport({
  capture,
  title,
  fileList,
}: {
  capture: Capture;
  title: string;
  fileList: (representation: Representation, original: boolean) => React.ReactNode;
}) {
  const originals = capture.representations.filter(
    (value) => value.role === 'preservation_master' && value.files.length > 0,
  );
  const others = capture.representations.filter(
    (value) => value.role !== 'preservation_master' && value.files.length > 0,
  );
  return (
    <article className="entry-import" aria-label={title}>
      <h4>{title}</h4>
      {originals.length > 0 && (
        <div className="entry-import-files">
          <p className="muted">Original files</p>
          <ul>{originals.map((value) => fileList(value, true))}</ul>
        </div>
      )}
      {others.map((value) => (
        <div className="entry-import-files" key={value.id}>
          <p className="muted">{formatName(value)}</p>
          <ul>{fileList(value, false)}</ul>
        </div>
      ))}
    </article>
  );
}
