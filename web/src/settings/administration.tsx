// The administration.js bundle: Settings → Server sections that need a
// server administrator, loaded only where administration is allowed. Owned
// by chunk S4. Collections is S1's (curation.js).
export { default as Accounts } from './server-accounts';
export { Network, Performance, Backups, ServerFile } from './server-settings';
// Settings → This collection → Game catalogs (game-catalogs.tsx) uses the
// administration routes, so it ships in this bundle too.
export { default as GameCatalogs } from './game-catalogs';
