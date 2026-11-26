import React,{registerTypeComponents,type CollectionSettingsProps} from './runtime';
import LazyManagement from './lazy-management';

// Sections each collection type adds to Settings → This collection. Owned by
// the Settings chunk. Each declares the role its server routes require, so a
// person is never offered a form the server would refuse. The forms load from
// curator or administrator bundles. Only app.js loads this file.

// Saving CD defaults requires managing the collection (owner).
function ImportDefaults({collection,onSessionExpired}:CollectionSettingsProps){
 return <LazyManagement name="curation" part="CdSettings" props={{collection:collection.id,onSessionExpired}}/>;
}
registerTypeComponents('org.junk.music',{
 settings:[{id:'import-defaults',label:'Import defaults',requires:'manage',Component:ImportDefaults}],
});

// Catalog uploads are server administration.
function GameCatalogs({collection,onSessionExpired}:CollectionSettingsProps){
 return <LazyManagement name="administration" part="default" props={{page:'catalogs',collection:collection.id,collections:[collection],collectionTypes:[],onSessionExpired}}/>;
}
registerTypeComponents('org.junk.games',{
 settings:[{id:'catalogs',label:'Game catalogs',requires:'administer',Component:GameCatalogs}],
});
