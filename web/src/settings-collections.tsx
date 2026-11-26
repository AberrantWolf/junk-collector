import {administration,type Section} from './settings-sections';

// Settings → Server → Collections: create collections. Owned by chunk S1,
// which adds rename and delete. Today it mounts the administration page.
export const collectionsSection:Section={id:'collections',label:'Collections',requires:'administer',Component:administration('collections')};
