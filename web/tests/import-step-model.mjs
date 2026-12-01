// Model tests for the one status a Review row shows for an import: each step
// the server reports gets its own name, the same name Activity and the import
// panel use; a step waiting its turn says so; nothing is named that the server
// did not report; and "needs you" appears only when the server says so.
import assert from 'node:assert/strict';
import test from 'node:test';
import { loadVirtualSource } from './support/load-source.mjs';

const {
  importStep,
  importPhaseStep,
  workingImportStep,
  manualImportStep,
  importStepCard,
  activityImportStep,
  stepWaysOut,
  presentationLabel,
} = await loadVirtualSource(
  `export {importStep,importPhaseStep,workingImportStep,manualImportStep,importStepCard,activityImportStep,stepWaysOut} from './shared/import-step';export {presentationLabel} from './shared/presentation-labels';`,
  { allow: ['runtime'] },
);

const summary = (extra = {}) => ({
  phase: 'staging',
  source: 'browser',
  outcome: 'active',
  work: [],
  reasons: [],
  capture_revision: null,
  upload_stopped: false,
  permissions: { can_resume_upload: false },
  ...extra,
});
const work = (kind, state = 'running', phase = 'running') => ({
  kind,
  state,
  phase,
  jobs: 1,
  shared: false,
});
const reason = {
  code: 'import_waiting',
  level: 'decision',
  label: 'Waiting',
  sentence: 'Waiting for a choice.',
  ways_out: [],
};

test('import step labels agree across Review, Activity, and step cards', () => {
  // Each step before the originals are saved has its own name.
  const steps = [
    summary({ phase: 'staging', source: 'browser' }),
    summary({
      phase: 'staging',
      source: 'inbox',
      work: [work('import_staging', 'running', 'staging_inbox')],
    }),
    summary({ phase: 'analyzing', work: [work('import_analysis')] }),
    summary({ phase: 'publishing', work: [work('import_publication')] }),
  ];
  const names = steps.map(importStep);
  assert.equal(
    new Set(names).size,
    steps.length,
    `every step has its own name: ${names.join(', ')}`,
  );
  for (const step of steps)
    assert.equal(
      importStep(step),
      importPhaseStep(step.phase, step.source),
      `${step.phase} from ${step.source} is named as other screens name it`,
    );
  // Copying from a server folder is never called an upload.
  assert.notEqual(importPhaseStep('staging', 'inbox'), importPhaseStep('staging', 'browser'));
  assert.equal(
    importPhaseStep('staging', 'inbox'),
    presentationLabel('staging_inbox'),
    'the import step is named as the copy task is',
  );
  assert.equal(importPhaseStep('hashing', undefined), presentationLabel('hashing'));

  // A step waiting its turn says so, and is not the same as the step running.
  const copying = steps[1];
  const copyQueued = summary({
    phase: 'staging',
    source: 'inbox',
    work: [work('import_staging', 'queued', 'queued')],
  });
  assert.notEqual(importStep(copyQueued), importStep(copying));
  for (const step of steps)
    assert.notEqual(
      importStep(copyQueued),
      importStep(step),
      'a queued copy is not shown as any running step',
    );
  const lookup = summary({
    phase: 'published',
    capture_revision: 3,
    work: [work('metadata_resolution')],
  });
  const lookupQueued = summary({
    phase: 'published',
    capture_revision: 3,
    work: [work('metadata_resolution', 'queued', 'queued')],
  });
  const lookupDownload = summary({
    phase: 'published',
    capture_revision: 3,
    work: [work('metadata_resolution', 'waiting', 'waiting_provider')],
  });
  assert.notEqual(importStep(lookupQueued), importStep(lookup));
  assert.ok(
    importStep(lookupDownload).includes(importStep(lookup)) &&
      importStep(lookupDownload).includes(presentationLabel('waiting_provider')),
    'a task waiting for a download names the step and what it waits for',
  );

  // A guided import between its analysis and its save is working, not waiting for the person.
  const queuedSave = summary({
    phase: 'awaiting_review',
    work: [work('import_publication', 'queued', 'queued')],
  });
  const beforeSave = summary({ phase: 'awaiting_review' });
  assert.equal(importStep(queuedSave), importStep(beforeSave));
  assert.notEqual(importStep(queuedSave), presentationLabel('needs_input'));
  assert.notEqual(importStep(queuedSave), importStep(steps[3]), 'waiting to save is not saving');

  // "Needs you" only when the server lists reasons for the import.
  assert.equal(
    importStep(summary({ phase: 'awaiting_review', reasons: [reason] })),
    presentationLabel('needs_input'),
  );
  for (const step of [
    ...steps,
    copyQueued,
    queuedSave,
    beforeSave,
    lookup,
    lookupQueued,
    lookupDownload,
  ])
    assert.notEqual(
      importStep(step),
      presentationLabel('needs_input'),
      `${JSON.stringify(step)} does not need the person`,
    );

  // After the originals are saved, each task the server runs is its own step.
  const format = summary({
    phase: 'published',
    capture_revision: 3,
    work: [work('music_derivative')],
  });
  const check = summary({
    phase: 'published',
    capture_revision: 3,
    work: [work('accuraterip_check')],
  });
  assert.equal(
    new Set([lookup, format, check].map(importStep)).size,
    3,
    'looking up names, making the extra format and checking with AccurateRip are different steps',
  );
  for (const task of [lookup, format, check])
    assert.notEqual(
      importStep(task),
      presentationLabel(task.work[0].kind),
      'a running step says what is happening, not the task title',
    );
  const unknownTask = summary({
    phase: 'published',
    capture_revision: 3,
    work: [work('some_future_task')],
  });
  assert.equal(
    importStep(unknownTask),
    importStep(summary({ phase: 'published', capture_revision: 3 })),
    'a task the browser has no name for is not given a made-up one',
  );

  // How the import ended wins over the phase it stopped in.
  const paused = summary({ upload_stopped: true, permissions: { can_resume_upload: true } });
  const arriving = summary({ permissions: { can_resume_upload: true } });
  assert.equal(importStep(arriving), importPhaseStep('staging', 'browser'));
  assert.notEqual(importStep(arriving), importStep(paused));
  const failedCopy = summary({ source: 'inbox', outcome: 'failed' });
  const failedBeforeSave = summary({
    phase: 'awaiting_review',
    outcome: 'failed',
    reasons: [reason],
  });
  const failedAfterSave = summary({ phase: 'published', outcome: 'failed', capture_revision: 2 });
  const cancelledBeforeSave = summary({ phase: 'awaiting_review', outcome: 'cancelled' });
  const done = summary({ phase: 'published', outcome: 'succeeded', capture_revision: 2 });
  for (const ended of [
    paused,
    failedCopy,
    failedBeforeSave,
    failedAfterSave,
    cancelledBeforeSave,
    done,
  ])
    for (const step of [...steps, queuedSave, lookup])
      assert.notEqual(
        importStep(ended),
        importStep(step),
        `${JSON.stringify(ended)} is not shown as a step in progress`,
      );
  assert.equal(
    importStep(failedBeforeSave),
    importStep(failedCopy),
    'a failure before the save says so, not "needs you"',
  );
  assert.notEqual(importStep(cancelledBeforeSave), presentationLabel('needs_input'));
  assert.notEqual(
    importStep(failedCopy),
    importStep(failedAfterSave),
    'a failure says whether the originals were saved',
  );

  // Activity names a working import's step from the same phase, source and first task.
  for (const step of [
    ...steps,
    copyQueued,
    queuedSave,
    beforeSave,
    lookup,
    lookupQueued,
    lookupDownload,
    format,
    check,
  ])
    assert.equal(
      workingImportStep(step.phase, step.source, step.work[0]),
      importStep(step),
      `Activity and Review agree on ${JSON.stringify(step)}`,
    );

  // Manual import and Activity line rules.
  assert.notEqual(manualImportStep('analyzing', 'browser', false), importPhaseStep('analyzing'));
  assert.equal(manualImportStep('analyzing', 'browser', true), importPhaseStep('analyzing'));
  assert.equal(manualImportStep('staging', 'inbox', false), importPhaseStep('staging', 'inbox'));
  assert.equal(
    activityImportStep({
      phase: 'staging',
      source: 'browser',
      guided: true,
      status: 'needs_input',
      active: false,
    }),
    importStep(paused),
  );
  assert.notEqual(
    activityImportStep({
      phase: 'staging',
      source: 'browser',
      guided: true,
      status: 'needs_input',
      active: false,
    }),
    importPhaseStep('staging', 'browser'),
  );
  for (const step of [copying, copyQueued, queuedSave, beforeSave, lookup])
    assert.equal(
      activityImportStep({
        phase: step.phase,
        source: step.source,
        task: step.work[0],
        guided: true,
        status: 'active',
        active: true,
      }),
      importStep(step),
    );
  assert.equal(
    activityImportStep({
      phase: 'analyzing',
      source: 'browser',
      guided: false,
      status: 'needs_input',
      active: false,
    }),
    manualImportStep('analyzing', 'browser', false),
  );

  // Every step card follows one rule.
  const cards = [
    'staging',
    'identification',
    'preservation',
    'metadata',
    'artwork',
    'preparation',
    'accuraterip',
    'workflow',
  ];
  for (const card of cards) {
    const running = importStepCard(card, 'active', 'inbox'),
      succeeded = importStepCard(card, 'succeeded', 'inbox'),
      failed = importStepCard(card, 'failed', 'inbox');
    assert.equal(
      importStepCard(card, 'pending', 'inbox'),
      failed,
      `${card}: a step that hasn't started shows its name, not words for it happening`,
    );
    assert.notEqual(importStepCard(card, 'pending', 'inbox'), running);
    assert.equal(
      new Set([running, succeeded, failed]).size,
      3,
      `${card}: running, finished and failed read differently (${running} / ${succeeded} / ${failed})`,
    );
    assert.equal(
      importStepCard(card, 'skipped', 'inbox'),
      failed,
      `${card}: skipped and failed both show the name`,
    );
  }
  assert.equal(
    importStepCard('staging', 'active', 'inbox'),
    importPhaseStep('staging', 'inbox'),
    'the copy card says what Review says',
  );
  assert.equal(
    importStepCard('preservation', 'active', 'inbox'),
    importPhaseStep('publishing'),
    'the save card says what Review says',
  );
  for (const state of ['active', 'succeeded', 'failed'])
    assert.notEqual(
      importStepCard('staging', state, 'inbox'),
      importStepCard('staging', state, 'browser'),
      'a copy card is never called an upload',
    );

  assert.equal(
    importStep(summary({ phase: 'staging', source: 'inbox' })),
    importPhaseStep('staging', 'inbox'),
  );
  assert.notEqual(
    importStep(summary({ phase: 'staging', source: 'inbox' })),
    importStep(summary({ phase: 'staging', source: 'browser' })),
  );

  const stoppedAndFailed = summary({
    outcome: 'failed',
    upload_stopped: true,
    permissions: { can_resume_upload: true },
  });
  assert.equal(importStep(stoppedAndFailed), importStep(failedCopy));
  assert.notEqual(importStep(stoppedAndFailed), importStep(paused));

  for (const guided of [true, false])
    assert.equal(
      activityImportStep({
        phase: 'staging',
        source: 'browser',
        guided,
        status: 'needs_input',
        active: false,
      }),
      importStep(paused),
      `guided=${guided}`,
    );

  // Step card ways out follow server permissions.
  assert.deepEqual(
    stepWaysOut({ retryable: true, skippable: true }),
    ['retry', 'skip'],
    'a failed optional step can be retried or skipped',
  );
  assert.deepEqual(
    stepWaysOut({ retryable: true, skippable: false }),
    ['retry'],
    'a required step is never offered a skip',
  );
  assert.deepEqual(
    stepWaysOut({ retryable: false, skippable: true }),
    ['skip'],
    'skip follows the server even when retry is not offered',
  );
  assert.deepEqual(
    stepWaysOut({ retryable: false, skippable: false }),
    [],
    'nothing is offered that the server did not offer',
  );
});
