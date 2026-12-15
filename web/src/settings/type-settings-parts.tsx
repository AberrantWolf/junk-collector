import React, { registerTypeComponents, type CollectionSettingsProps } from '../shared/runtime';
import { LazyManagement } from '@collector/runtime';
import DownloadAlbums from './download-albums';

// Sections each collection type adds to Settings → This collection. Owned by
// chunk S2. Each declares the role its server routes require, so a
// person is never offered a form the server would refuse. The forms load from
// curator or administrator bundles. Only app.js loads this file.

// Saving CD defaults requires managing the collection (owner).
function ImportDefaults({ collection, onSessionExpired }: CollectionSettingsProps) {
  return (
    <LazyManagement
      key={collection.id}
      name="curation"
      part="CdSettings"
      props={{ collection: collection.id, onSessionExpired }}
    />
  );
}
registerTypeComponents('org.junk.music', {
  settings: [
    {
      id: 'import-defaults',
      label: 'Import defaults',
      requires: 'manage',
      Component: ImportDefaults,
    },
    {
      id: 'download-albums',
      label: 'Download albums',
      Component: DownloadAlbums,
    },
  ],
});

// Catalog uploads are server administration (game-catalogs.tsx).
function GameCatalogs({ collection, onSessionExpired }: CollectionSettingsProps) {
  return (
    <LazyManagement
      key={collection.id}
      name="administration"
      part="GameCatalogs"
      props={{ collection: collection.id, onSessionExpired }}
    />
  );
}
registerTypeComponents('org.junk.games', {
  settings: [
    {
      id: 'catalogs',
      label: 'Game catalogs',
      requires: 'administer',
      fixes: ['game_catalogs'],
      Component: GameCatalogs,
    },
  ],
});
