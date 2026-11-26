import type {DvdTrack} from './video-session';

const streamLanguages=new Intl.DisplayNames(undefined,{type:'language'});
export function trackLabel(track:DvdTrack,index:number){
 const code=track.language;
 const language=code&&/^[a-z]{2,3}$/.test(code)?streamLanguages.of(code)||code:'Unknown language';
 return `${language} · Track ${index+1}${track.channels?` · ${track.channels} ch`:''}`;
}
