import DigitalAlbumMatching from './digital-album-matching';
import { resumableLookup } from './metadata-candidates';
import IdentityCover from './identity-cover';
import { MatchFit, useFileFacts } from './identity-compare';
import {
  matchFacts,
  nameSource,
  sourceName,
  identityTools,
  onlineSearchProvider,
  onlineCoverProvider,
} from './identity-model';
import MusicBrainzDiscSubmission from './musicbrainz-disc-submission';
import { presentationLabel } from '../shared/presentation-labels';

// The Identity tab's body: what an entry is called and how we know. The
// chosen match beside your files, other matches, search, the name, and the
// cover. Owned by chunk E2.

import React, {
  useEffect,
  useRef,
  useState,
  api,
  useOperationScope,
  isApiRequestError,
  requestErrorMessage,
  retainUnchanged,
} from '@collector/runtime';
import type { components } from '../generated/api';

type Review = components['schemas']['MetadataReviewView'];
type Candidate = components['schemas']['MetadataCandidateView'];
type CandidateIdentity = components['schemas']['MetadataCandidateIdentity'];
type ArtworkOption = components['schemas']['MetadataArtworkOption'];
// What the entry still needs is the problem strip's, above the tabs; this
// body lists only the reasons accepted as is, each with its Undo.

export function identityKey(identity: CandidateIdentity) {
  return JSON.stringify(identity);
}
export function sourceLabel(candidate: Candidate) {
  return candidate.strength === 'disc_layout'
    ? 'Matches the disc layout'
    : candidate.strength === 'identifier'
      ? 'Matches a recorded ID'
      : candidate.strength === 'name'
        ? 'Text match'
        : candidate.strength === 'complete_hashes'
          ? 'All checksums match'
          : presentationLabel(candidate.strength);
}
export function ProviderArtwork({
  itemId,
  option,
  disabled,
  onSelect,
}: {
  itemId: string;
  option: ArtworkOption;
  disabled: boolean;
  onSelect: () => void;
}) {
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const label = option.front
    ? 'Front cover'
    : option.back
      ? 'Back cover'
      : option.types.join(', ') || 'Artwork';
  return (
    <div className="provider-artwork">
      <button disabled={disabled} onClick={onSelect}>
        {failed ? (
          <span className="artwork-preview-missing">Preview unavailable</span>
        ) : (
          <img
            key={attempt}
            src={`/api/v1/items/${itemId}/metadata/artwork/${option.snapshot_id}/${encodeURIComponent(option.image_id)}/thumbnail?attempt=${attempt}`}
            alt={`${label} preview`}
            loading="lazy"
            onError={() => setFailed(true)}
          />
        )}
        <strong>{label}</strong>
        <span>
          {option.types.join(', ') || 'Unlabelled image'}
          {option.approved ? ' · approved' : ''}
        </span>
        <small>Save this cover</small>
      </button>
      {failed && (
        <button
          className="retry-preview"
          onClick={() => {
            setFailed(false);
            setAttempt((value) => value + 1);
          }}
        >
          Retry {label.toLowerCase()} preview
        </button>
      )}
    </div>
  );
}

export function DigitalSource({
  review,
  busy,
  onSave,
}: {
  review: Review;
  busy: boolean;
  onSave: (source: string | null) => Promise<Review | undefined>;
}) {
  const saved = review.display.domain_fields?.digital_source?.value || '';
  const [draft, setDraft] = useState(saved);
  const touched = useRef(false);
  useEffect(() => {
    if (!touched.current) setDraft(saved);
  }, [saved]);
  async function save(source: string | null) {
    const next = await onSave(source);
    if (next) {
      touched.current = false;
      setDraft(next.display.domain_fields?.digital_source?.value || '');
    }
  }
  return (
    <section
      className="metadata-overrides"
      aria-label="Digital source"
      data-unsaved={touched.current && draft !== saved}
    >
      <h4>Digital source</h4>
      {saved && (
        <p>
          Saved source: <strong>{saved}</strong>
        </p>
      )}
      <label>
        Source
        <input
          placeholder="Steam, Bandcamp, GOG…"
          maxLength={256}
          disabled={busy || !review.permissions.can_update || !review.digital_source_eligible}
          value={draft}
          onChange={(event) => {
            touched.current = true;
            setDraft(event.target.value);
          }}
        />
      </label>
      <div className="button-row">
        <button
          disabled={
            busy ||
            !review.permissions.can_update ||
            !review.digital_source_eligible ||
            !draft.trim()
          }
          onClick={() => void save(draft.trim())}
        >
          Save source
        </button>
        {saved && (
          <button disabled={busy || !review.permissions.can_update} onClick={() => void save(null)}>
            Clear source
          </button>
        )}
      </div>
    </section>
  );
}
