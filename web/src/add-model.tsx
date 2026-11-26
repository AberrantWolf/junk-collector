import ImportFileTree from './import-file-tree';
import {audioFormat,compareImportFiles,freezeTrackOrder} from './import-file-order';
import MoreButton from './more-button';
import ImportAlbumEditor,{type AlbumTarget} from './import-album-editor';
import {ImportPreparation,importPreparation,type ImportPreparationChoice} from './audio-profiles';
import PurchaseFields from './purchase-fields';
import IngestStatus from './ingest-status';
import {presentationLabel} from './presentation-labels';
import React,{useEffect,useRef,useState,api,requestErrorMessage,isApiRequestError,retainUnchanged,collectionTypeOf,startUpload,updateUpload,finishUpload} from '@collector/runtime';
import type {components} from './generated/api';
import InboxPackageChooser from './inbox-package-chooser';
import ManualEntry from './manual-entry';
import DestinationChooser from './destination-chooser';
import {uploadPackage,type UploadProgress} from './package-upload';
import {loadDraft,saveDraft} from './intake-drafts';
import {UploadMeter,bytes} from './work-progress';

// Shared types and small helpers for the Add page's parts. Owned by chunk A1.
export type PendingManifest={key:string;id?:string;packages:Package[];automatic:boolean;prepare:boolean;analysis?:'automatic'|'preserve_only';audio_preparation?:S['ImportAudioPreparation'];reviewed_opus_import?:S['OpusImportDefault']};
export type S=components['schemas'];export type Session=S['IntakeSession'];export type Member=S['IntakeMemberView'];export type Plan=S['IngestPlanPackage'];export type Package=S['IntakePackage']&{manualFileGroups?:string[]};export type Item=S['PresentedItem'];
export type FolderLayout='auto'|'items'|'album';
export const name=(f:File)=>f.webkitRelativePath||f.name;
export const digitalPackage=(p:Package)=>p.package.files.some(f=>audioFormat(f.name))&&!p.package.files.some(f=>/\.(cue|toc)$/i.test(f.name));

// Loads the next slice when it scrolls into view; the button also works alone.
export function ShowMore({onMore,label}:{onMore:()=>void;label:string}){const ref=useRef<HTMLButtonElement>(null);const latest=useRef(onMore);latest.current=onMore;useEffect(()=>{const element=ref.current;if(!element)return;const observer=new IntersectionObserver(entries=>{if(entries.some(entry=>entry.isIntersecting))latest.current();},{rootMargin:'300px'});observer.observe(element);return()=>observer.disconnect();},[label]);return <button ref={ref} onClick={onMore}>{label}</button>;}
