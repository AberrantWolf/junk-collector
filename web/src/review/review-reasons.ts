import type { components } from '../generated/api';
// The server sends each reason with its level, words and ways out, worded by
// the collection type. Nothing here names a reason or a type.
export type ReviewReasonView = components['schemas']['ReviewReasonView'];

// Only a plain "Accept as is" may be applied to many entries at once; "Keep
// as files only" is a choice about one entry.
export const plainAccept = (reason: ReviewReasonView) =>
  reason.ways_out.some((way) => way.action === 'accept_as_is');
