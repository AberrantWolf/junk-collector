import {administration,ActivityLink,type Section} from './settings-sections';
import {collectionsSection} from './settings-collections';

// Settings → Server: server administration. Owned by chunk S4 (Collections
// is S1's, in settings-collections.tsx). The forms load from
// administration.js.
export const serverSections:Section[]=[
 collectionsSection,
 {id:'accounts',label:'Accounts',requires:'administer',Component:administration('accounts')},
 {id:'network',label:'Network and certificate',requires:'administer',Component:administration('network')},
 {id:'performance',label:'Performance',requires:'administer',Component:administration('performance')},
 {id:'backups',label:'Backups',requires:'administer',Component:administration('backups')},
 {id:'activity',label:'Activity',requires:'administer',Component:ActivityLink},
];
