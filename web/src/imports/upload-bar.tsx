import React, {
  useEffect,
  useState,
  runningUploads,
  subscribeUploads,
  dismissUpload,
} from '../shared/runtime';
import { bytes } from '../shared/work-progress';

// A small bar on every page while uploads started on Add are sending, since
// they keep running when the person moves to another page. It names what is
// sending and how far it has got. An upload that stopped says why and stays
// until dismissed; "Resume" opens that import on Add, where choosing the same
// files again carries on from what was already sent. Owned by chunk A4.
// Files sent to an entry's Attachments tab are listed too; their buttons open
// that tab (`onShowEntry`).
export default function UploadBar({
  onShow,
  onShowEntry,
}: {
  onShow: (importId: string) => void;
  onShowEntry?: (entryId: string) => void;
}) {
  const show = (upload: { importId: string; entryId?: string }) =>
    upload.entryId ? onShowEntry?.(upload.entryId) : onShow(upload.importId);
  const [uploads, setUploads] = useState(runningUploads);
  useEffect(() => subscribeUploads(() => setUploads(runningUploads())), []);
  if (!uploads.length) return null;
  const sending = uploads.filter((upload) => !upload.failed);
  const stopped = uploads.filter((upload) => upload.failed);
  const sent = sending.reduce((sum, upload) => sum + upload.sent, 0);
  const total = sending.reduce((sum, upload) => sum + upload.total, 0);
  const label =
    sending.length === 1
      ? `Uploading ${sending[0].label}`
      : `Uploading ${sending.length} ${sending.some((upload) => upload.entryId) ? 'sets of files' : 'imports'}`;
  const percent = total > 0 ? Math.floor((sent / total) * 100) : undefined;
  return (
    <>
      {sending.length > 0 && (
        <div className="upload-bar" role="status" aria-label="Uploads in progress">
          <span className="upload-bar-text">
            <strong>{label}</strong>
            {percent !== undefined ? (
              <small>
                {bytes(sent)} of {bytes(total)} · {percent}%
              </small>
            ) : (
              <small>Starting…</small>
            )}
          </span>
          {total > 0 && <progress max={total} value={sent} aria-label="Upload progress" />}
          <button type="button" onClick={() => show(sending[0])}>
            Show
          </button>
        </div>
      )}
      {stopped.map((upload) => (
        <div key={upload.key} className="upload-bar error" role="alert">
          <span className="upload-bar-text">
            <strong>Upload of {upload.label} stopped</strong>
            <small>{upload.failed}</small>
          </span>
          <button type="button" onClick={() => show(upload)}>
            {upload.entryId ? 'Show' : 'Resume'}
          </button>
          <button type="button" onClick={() => dismissUpload(upload.key)}>
            Dismiss
          </button>
        </div>
      ))}
    </>
  );
}
