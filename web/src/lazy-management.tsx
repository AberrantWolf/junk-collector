import React,{useEffect,useState,requestErrorMessage} from '@collector/runtime';

// Curator and administrator screens ship as separate files that the server
// serves only where curation or administration is allowed, so app.js (served
// to every viewer) stays small. This loads one file and renders its default
// export, or the named export `part`. It imports only the shared runtime, so
// lazily loaded pages can use it too.
type ManagementModule='curation'|'administration'|'security'|'collection-access'|'purchase-inbox';
const loaded=new Map<string,Promise<Record<string,unknown>>>();
export default function LazyManagement({name,part='default',props}:{name:ManagementModule;part?:string;props:Record<string,unknown>}){
 const [Component,setComponent]=useState<React.ComponentType<Record<string,unknown>>>();const [error,setError]=useState('');
 useEffect(()=>{let current=true;setError('');const entrypoint=`/${name}.js`;let request=loaded.get(entrypoint);if(!request){request=import(/* @vite-ignore */ entrypoint);loaded.set(entrypoint,request);request.catch(()=>loaded.delete(entrypoint));}
  request.then(module=>{if(current)setComponent(()=>module[part] as React.ComponentType<Record<string,unknown>>);}).catch(e=>{if(current)setError(requestErrorMessage(e));});return()=>{current=false;};},[name,part]);
 if(error)return <p role="alert" className="notice error">{error}</p>;
 return Component?<Component {...props}/>:<p role="status">Loading…</p>;
}
