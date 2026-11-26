import React,{registerTypeComponents} from './runtime';
import type {components} from './generated/api';
import AudioCheckStatus from './audio-check-status';

// Library-row parts each collection type supplies: the status column and a
// notice under the title. Owned by the Library chunk. Only app.js loads it.

type Item=components['schemas']['PresentedItem'];
type LibraryRow=components['schemas']['LibraryEntry'];

// An album that will not play as a whole says why, under its Library row and
// in the entry page's problem strip.
export function AlbumPlaybackNotice({item,detail}:{item:Pick<Item,'album_playback'>|Pick<LibraryRow,'album_playback'>;detail:boolean}){
 const state=item.album_playback;
 if(state?.status!=='needs_attention')return null;
 return <span className={detail?'album-playback-notice':'album-playback-status'} title={state.reason}><span aria-hidden="true">⚠ </span><strong>Album playback needs attention</strong>{detail?<span>{state.reason}</span>:null}</span>;
}

registerTypeComponents('org.junk.music',{
 RowStatus:({row,onOpen})=><AudioCheckStatus item={row} onOpen={onOpen}/>,
 RowNotice:({row}:{row:LibraryRow})=><AlbumPlaybackNotice item={row} detail={false}/>,
});
