import React from './runtime';
import LazyManagement from './lazy-management';
import RemoteMediaTest from './remote-media-test';
import type {Section,SectionContext} from './settings-sections';

// Settings → You: the person's own settings. Owned by chunk S3. The forms
// load from security.js.

function security(...parts:string[]){
 return ({onSessionExpired,onRecoveryCodesIssued,onProfile}:SectionContext)=><LazyManagement name="security" props={{parts,onSessionExpired,onRecoveryCodesIssued,onProfile}}/>;
}
const PlaybackSettings=security('playback');
function Playback(context:SectionContext){return <><PlaybackSettings {...context}/><h3>Remote playback test</h3><RemoteMediaTest embedded/></>;}

export const youSections:Section[]=[
 {id:'profile',label:'Profile',Component:security('profile')},
 {id:'sign-in',label:'Sign-in',Component:security('password','passkeys','recovery')},
 {id:'devices',label:'Devices and apps',Component:security('sessions','devices')},
 {id:'playback',label:'Playback',Component:Playback},
 {id:'appearance',label:'Appearance',Component:security('appearance')},
];
