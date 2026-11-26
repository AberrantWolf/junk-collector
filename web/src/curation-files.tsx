import React from '@collector/runtime';
import ImportWorkspace from './import-workspace';
import ProcessingWorkspace from './processing-workspace';
import MusicTracks from './music-tracks';
import CleanReimport from './clean-reimport';
import type {CuratorSections} from './curation-part';

// Curator parts for the Files tab, loaded from curation.js. Owned by chunk E4.
export {default as AccurateRipCheck} from './accuraterip-check';
export {DeleteFilesDialog} from './remove-entry';
export const filesSections:CuratorSections={
 'add-files':({item,open})=><p>Another import for this entry goes through Add, which checks the files and follows the import in Review. <button type="button" onClick={()=>open('collector-open-imports',{collection:item.collection_id,attach:item.id})}>Add files</button></p>,
 'extra-formats':({item,saved,open,onAnalysis,onSessionExpired})=><MusicTracks key={item.id} item={item} canPrepare onPrepared={next=>saved(next)} onOpenMetadata={()=>open('collector-open-metadata',{item:item.id,collection:item.collection_id})} onOpenAnalysis={(sourceId,operation)=>onAnalysis?.({sourceId,operation})} onOpenHistory={()=>open('collector-open-work')} onSessionExpired={onSessionExpired}/>,
 // "Manual import review" stays until the chunk named in docs/architecture.md
 // (File ownership) replaces it.
 expert:({item,busy,setBusy,saved,fail,analysis})=><><ProcessingWorkspace item={item} busy={busy} setBusy={setBusy} onError={fail} onChanged={next=>saved(next)} focusSourceId={analysis?.sourceId} focusOperation={analysis?.operation}/><details><summary>Manual import review</summary><ImportWorkspace key={item.id} item={item} onPublished={next=>saved(next,'Original files saved.')} onError={fail}/></details></>,
 reimport:({item,busy,setBusy,saved,fail})=><CleanReimport key={item.id} item={item} busy={busy} setBusy={setBusy} onPublished={next=>saved(next)} onError={fail}/>,
};
