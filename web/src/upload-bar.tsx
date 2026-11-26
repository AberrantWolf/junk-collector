import React,{useEffect,useState,runningUploads,subscribeUploads,dismissUpload} from './runtime';
import {bytes} from './work-progress';

// A small bar on every page while uploads started on Add are sending, since
// they keep running when the person moves to another page. An upload that
// stopped says why and stays until dismissed. "Show" opens that import on
// Add, where it can be resumed. Owned by chunk A4.
export default function UploadBar({onShow}:{onShow:(importId:string)=>void}){
 const [uploads,setUploads]=useState(runningUploads);
 useEffect(()=>subscribeUploads(()=>setUploads(runningUploads())),[]);
 if(!uploads.length)return null;
 const sending=uploads.filter(upload=>!upload.failed);const stopped=uploads.filter(upload=>upload.failed);
 const sent=sending.reduce((sum,upload)=>sum+upload.sent,0);const total=sending.reduce((sum,upload)=>sum+upload.total,0);
 const label=sending.length===1?`Uploading ${sending[0].label}`:`Uploading ${sending.length} imports`;
 return <>
  {sending.length>0&&<div className="upload-bar" role="status" aria-label="Uploads in progress"><span>{label}{total>0?` · ${bytes(sent)} of ${bytes(total)}`:'…'}</span>{total>0&&<progress max={total} value={sent} aria-label="Upload progress"/>}<button type="button" onClick={()=>onShow(sending[0].importId)}>Show</button></div>}
  {stopped.map(upload=><div key={upload.key} className="upload-bar error" role="alert"><span>Upload of {upload.label} stopped: {upload.failed}</span><button type="button" onClick={()=>onShow(upload.importId)}>Show</button><button type="button" onClick={()=>dismissUpload(upload.key)}>Dismiss</button></div>)}
 </>;
}
