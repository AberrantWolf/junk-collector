import React,{useEffect,useState,requestErrorMessage} from '@collector/runtime';

// Curator and administrator screens ship as separate files that the server
// serves only where curation or administration is allowed, so app.js (served
// to every viewer) stays small. This loads one file and renders its default
// export, or the named export `part`. It imports only the shared runtime, so
// lazily loaded pages can use it too.
type ManagementModule='curation'|'administration'|'security'|'collection-access'|'purchase-inbox';
const loaded=new Map<string,Promise<Record<string,unknown>>>();const failures=new Map<string,number>();
// One load per file, shared by every part from it. A failed load is
// forgotten so the next one tries again, under a new address: the browser
// keeps a module that failed to load failed for its address.
function load(name:ManagementModule){
 let request=loaded.get(name);if(request)return request;
 const failed=failures.get(name)??0;
 request=import(/* @vite-ignore */ `/${name}.js${failed?`?retry=${failed}`:''}`);loaded.set(name,request);
 request.catch(()=>{loaded.delete(name);failures.set(name,failed+1);});
 return request;
}
export default function LazyManagement({name,part='default',props}:{name:ManagementModule;part?:string;props:Record<string,unknown>}){
 const [Component,setComponent]=useState<React.ComponentType<Record<string,unknown>>>();const [error,setError]=useState('');const [attempt,setAttempt]=useState(0);
 useEffect(()=>{let current=true;setError('');
  load(name).then(module=>{if(current)setComponent(()=>module[part] as React.ComponentType<Record<string,unknown>>);}).catch(e=>{if(current)setError(requestErrorMessage(e));});return()=>{current=false;};},[name,part,attempt]);
 if(error)return <p role="alert" className="notice error">{error} <button type="button" onClick={()=>setAttempt(value=>value+1)}>Retry</button></p>;
 return Component?<Component {...props}/>:<p role="status">Loading…</p>;
}
