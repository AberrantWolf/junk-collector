import React,{useEffect,useState,requestErrorMessage} from './runtime';
import type {Props as ActivityProps} from './library-activity';

// Activity: batch jobs plus the full work history (what the "Work & history"
// dialog used to show). Reached from the running-work line at the foot of the
// sidebar, from Settings, and from an entry's menu (then filtered to that
// entry). Not a daily destination. The body ships as library-activity.js.
export default function ActivityPage(props:ActivityProps){
 const [Body,setBody]=useState<React.ComponentType<ActivityProps>>();const [error,setError]=useState('');const [attempt,setAttempt]=useState(0);
 useEffect(()=>{let current=true;setError('');
  // Retry asks under a new address: the browser keeps a module that failed
  // to load failed for its address.
  void import(/* @vite-ignore */ `/library-activity.js${attempt?`?retry=${attempt}`:''}`).then(module=>{if(current)setBody(()=>module.default);}).catch(e=>{if(current)setError(requestErrorMessage(e));});return()=>{current=false;};},[attempt]);
 if(error)return <p role="alert" className="notice error">{error} <button type="button" onClick={()=>setAttempt(value=>value+1)}>Retry</button></p>;
 return Body?<Body {...props}/>:<p role="status">Opening activity…</p>;
}
