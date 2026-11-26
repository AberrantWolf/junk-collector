import React,{useEffect,useState,requestErrorMessage} from './runtime';
import type {Props as ActivityProps} from './library-activity';

// Activity: batch jobs plus the full work history (what the "Work & history"
// dialog used to show). Reached from the running-work line at the foot of the
// sidebar, from Settings, and from an entry's menu (then filtered to that
// entry). Not a daily destination. The body ships as library-activity.js.
export default function ActivityPage(props:ActivityProps){
 const [Body,setBody]=useState<React.ComponentType<ActivityProps>>();const [error,setError]=useState('');
 useEffect(()=>{let current=true;const entrypoint='/library-activity.js';void import(/* @vite-ignore */ entrypoint).then(module=>{if(current)setBody(()=>module.default);}).catch(e=>{if(current)setError(requestErrorMessage(e));});return()=>{current=false;};},[]);
 if(error)return <p role="alert" className="notice error">{error}</p>;
 return Body?<Body {...props}/>:<p role="status">Opening activity…</p>;
}
