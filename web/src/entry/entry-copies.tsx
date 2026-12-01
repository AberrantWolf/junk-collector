import React from '../shared/runtime';
import type { EntryTabProps } from './entry-tab';

// The entry page's Copies tab. Owned by chunk E3.
export default function EntryCopies({ editor }: EntryTabProps) {
  return editor('copies');
}
