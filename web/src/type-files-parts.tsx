import React,{registerTypeComponents,type EntryPartProps} from './runtime';
import AudioCheckStatus from './audio-check-status';

// The Files tab's part each collection type supplies, shown at the top of
// the tab. Owned by chunk E4. Only app.js loads this file.

function MusicFiles({item,canEdit,editor}:EntryPartProps){
 return <><p className="entry-check-line"><strong>AccurateRip</strong> <AudioCheckStatus item={item}/></p>{canEdit&&item.supports_listening&&<section aria-labelledby="entry-extra-formats"><h3 id="entry-extra-formats">Extra formats</h3>{editor('extra-formats')}</section>}</>;
}
registerTypeComponents('org.junk.music',{FilesExtras:MusicFiles});

function GameFiles({item,canEdit,editor}:EntryPartProps){
 return canEdit&&item.supports_listening?<section aria-labelledby="entry-extra-formats"><h3 id="entry-extra-formats">Extra formats for the soundtrack</h3>{editor('extra-formats')}</section>:null;
}
registerTypeComponents('org.junk.games',{FilesExtras:GameFiles});
