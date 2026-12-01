import React from '../shared/runtime';
import { LazyManagement } from '@collector/runtime';
import { ActivityLink, type Section, type SectionContext } from './settings-sections';
import { collectionsSection } from './settings-collections';

// Settings → Server: server administration. Owned by chunk S4 (Collections
// is S1's, in settings-collections.tsx). The forms load from
// administration.js, which the server sends only where administration is
// allowed.
function administration(part: string) {
  return ({ collections, onSessionExpired, onSection }: SectionContext) => (
    <LazyManagement
      name="administration"
      part={part}
      props={{ collections, onSessionExpired, onSection }}
    />
  );
}

export const serverSections: Section[] = [
  collectionsSection,
  {
    id: 'accounts',
    label: 'Accounts',
    requires: 'administer',
    Component: administration('Accounts'),
  },
  {
    id: 'network',
    label: 'Network and certificate',
    requires: 'administer',
    Component: administration('Network'),
  },
  {
    id: 'performance',
    label: 'Performance',
    requires: 'administer',
    Component: administration('Performance'),
  },
  { id: 'backups', label: 'Backups', requires: 'administer', Component: administration('Backups') },
  {
    id: 'server-file',
    label: 'Server file settings',
    requires: 'administer',
    Component: administration('ServerFile'),
  },
  { id: 'activity', label: 'Activity', requires: 'administer', Component: ActivityLink },
];
