import React from '@collector/runtime';
import InventoryEditor from './inventory-editor';
import type {CuratorSections} from './curation-part';

// Curator parts for the Copies tab, loaded from curation.js. Owned by chunk E3.
export {default as PurchaseDetails} from './purchase-details';
export const copiesSections:CuratorSections={
 copies:({item,busy,setBusy,saved,fail})=><InventoryEditor item={item} busy={busy} setBusy={setBusy} onSaved={next=>saved(next,'Physical inventory updated.')} onError={fail}/>,
};
