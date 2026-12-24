import React from '@collector/runtime';
import type { components } from '../generated/api';
import { presentationLabel } from '../shared/presentation-labels';
import { importStep } from '../shared/import-step';
type Summary = components['schemas']['IngestSummary'];
const states = {
  running: presentationLabel('running'),
  queued: presentationLabel('queued'),
  waiting: 'Waiting',
  cancelling: presentationLabel('cancelling'),
};
export default function IngestStatus({ summary }: { summary: Summary }) {
  return (
    <div className="ingest-work" aria-label="Current import work">
      {summary.outcome !== 'active' && <small>{presentationLabel(summary.outcome)}</small>}
      {summary.work.map((work) => (
        <small key={`${work.kind}:${work.state}:${work.phase}:${work.shared}`}>
          <strong className={`ingest-work-${work.state}`}>{states[work.state]}</strong> ·{' '}
          {presentationLabel(work.kind, 'Processing')}
          {work.phase !== 'queued' && (
            <>
              {' '}
              ·{' '}
              {work.state === 'waiting' && ['staging', 'awaiting_source'].includes(work.phase)
                ? 'Waiting for upload'
                : presentationLabel(work.phase, 'Processing')}
            </>
          )}
          {work.shared && <> · Shared download</>}
          {work.jobs > 1 && <> · {work.jobs} tasks</>}
        </small>
      ))}
      {summary.outcome === 'active' && !summary.work.length && <small>{importStep(summary)}</small>}
    </div>
  );
}
