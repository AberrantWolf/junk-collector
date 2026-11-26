import React from '@collector/runtime';
import AssetEditor from './asset-editor';
import type {CuratorSections} from './curation-part';

// Curator parts for the Attachments tab, loaded from curation.js. Owned by chunk E5.
export const attachmentsSections:CuratorSections={
 artwork:({item,busy,setBusy,saved,fail})=><AssetEditor key={`${item.id}/images`} item={item} busy={busy} setBusy={setBusy} onSaved={next=>saved(next,'Artwork and photos updated.')} onError={fail}/>,
 documents:({item,busy,setBusy,saved,fail,onSessionExpired})=><AssetEditor key={`${item.id}/documents`} mode="documents" item={item} busy={busy} setBusy={setBusy} onSaved={next=>saved(next,'Documents updated.')} onError={fail} onSessionExpired={onSessionExpired}/>,
};
