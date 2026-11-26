import {initializeAppearance} from './appearance';
import {useBrowseScrollRestore} from './browse-scroll-restore';
import MoreButton from './more-button';
import {pendingDigitalSubmissions,recoverDigitalSubmissions,submitDigitalAlbum,dismissDigitalSubmission,type DigitalSubmission} from './digital-submissions';
export {queueDigitalAlbum} from './digital-submissions';
import AudioCheckStatus from './audio-check-status';
import ActionMenu from './action-menu';
import {presentationLabel} from './presentation-labels';
import React,{useEffect,useRef,useState,api,isApiRequestError,requestErrorMessage,setRecentAuthenticationHandler,setApiIdentity,useOperationScope,retainUnchanged} from './runtime';
import {createRoot} from 'react-dom/client';
import type {components} from './generated/api';
import MusicTracks from './music-tracks';
import DocumentAttachments from './document-attachments';
import PairDevice from './pair-device';
import RemoteMediaTest from './remote-media-test';
import {registerPasskey} from './passkeys';
export {registerPasskey};
import MediaDock from './media-dock';
import './music-player';
import CollectionLists from './collection-lists';
import CollectionListChooser from './collection-list-chooser';
import {setMusicQueueUser,addMusicTracks,audioMediaType} from './music-queue';
import {readLocation,useBrowseNavigation,type BrowseLocation} from './browse-navigation';
import {pushWorkLocation} from './work-navigation';
import type {Props as PreparationPageProps} from './library-preparation';
import type {Props as ActivityPageProps} from './library-activity';
import type {Props as ImportsPageProps} from './library-imports';
import type {Props as MetadataPageProps} from './library-metadata';

export {useMusicQueue,addMusicTracks,startMusicTracks,usePlaybackPreference,setPlaybackPreference,validOpusBitrate} from './runtime';
export {OperationScope,useOperationScope,setApiIdentity,getApiIdentity,default,useState,useEffect,useRef,useId,ApiRequestError,isApiRequestError,requestErrorMessage,retainUnchanged,api} from './runtime';

type Collection=components['schemas']['PresentedCollection'];
type CollectionPageState={key:string;items:Collection[];cursor:string|null;ready:boolean;loading:boolean;error:string};
type Features=components['schemas']['FeaturesResponse'];
type Item=components['schemas']['PresentedItem'];
type LibraryRow=components['schemas']['LibraryEntry'];
type Page=components['schemas']['LibraryPage'];
type Principal=components['schemas']['Principal'];
type Account=components['schemas']['AccountView'];
type CollectionType=components['schemas']['ModuleDescriptor'];

async function usePasskey(username:string,signal?:AbortSignal):Promise<Principal>{
 const started=await api<{ceremony_id:string;options:{publicKey:PublicKeyCredentialRequestOptionsJSON}}>('/auth/passkeys/login/start',{method:'POST',signal,body:JSON.stringify({username})});
 const publicKey=PublicKeyCredential.parseRequestOptionsFromJSON(started.options.publicKey);
 const credential=await navigator.credentials.get({publicKey,signal}) as PublicKeyCredential|null;
 if(!credential)throw new Error('Passkey sign-in was cancelled.');
 const result=await api<{principal:Principal}>('/auth/passkeys/login/finish',{method:'POST',signal,body:JSON.stringify({ceremony_id:started.ceremony_id,credential:credential.toJSON()})});return result.principal;
}


import type {Props as PurchaseInboxProps} from './purchase-inbox';
import {RemoveEntryDialog} from './remove-entry';
import {bytes} from './work-progress';

type NavigationIconName=BrowseLocation['page']|'access'|'server'|'account';
function NavigationIcon({name}:{name:NavigationIconName}){
 const paths:Record<NavigationIconName,string>={purchases:'M3 5h18v14H3z M3 5l9 7 9-7',library:'M4 4h6v16H4z M14 4h6v16h-6z M4 8h6 M14 8h6',lists:'M9 6h11 M9 12h11 M9 18h11 M4 6h.01 M4 12h.01 M4 18h.01',imports:'M12 3v12 m-4-4 4 4 4-4 M4 15v5h16v-5',metadata:'M4 4h16v16H4z M7 8h10 M7 12h6 M7 16h8',preparation:'M9 18V5l11-2v13 M9 8l11-2 M9 18c0 1.7-1.8 3-4 3s-3-1.3-3-3 1.8-3 4-3 3 1.3 3 3 M20 16c0 1.7-1.8 3-4 3s-3-1.3-3-3 1.8-3 4-3 3 1.3 3 3',activity:'M3 12h4l3-7 4 14 3-7h4',access:'M12 3l8 4v6c0 4-8 8-8 8s-8-4-8-8V7z M8 12l3 3 5-6',server:'M4 3h16v7H4z M4 14h16v7H4z M7 6h.01 M7 17h.01 M11 6h6 M11 17h6',account:'M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0 M4 21v-2a8 8 0 0 1 16 0v2'};
 return <svg className="navigation-icon" aria-hidden="true" viewBox="0 0 24 24"><path d={paths[name]}/></svg>;
}

function Artwork({item,large=false,retryable=false}:{item:Item|LibraryRow;large?:boolean;retryable?:boolean}){
 const updating='summary_state' in item&&item.summary_state!=='ready';
 const artwork='assets' in item?item.assets.find(asset=>asset.id===item.primary_artwork):item.artwork;const [failed,setFailed]=useState(false);const [attempt,setAttempt]=useState(0);
 useEffect(()=>{setFailed(false);setAttempt(0);},[artwork?.id,artwork?.revision]);
 return <div className="artwork-stack"><div className={`artwork ${large?'large':''}`}>{updating?<span role="img" aria-label="Artwork summary updating" className="art-placeholder"><b aria-hidden="true">…</b><small>Updating</small></span>:artwork?(failed?<span className="preview-failed"><small>Preview unavailable</small>{(large||retryable)&&<button aria-label="Retry artwork" onClick={()=>{setFailed(false);setAttempt(v=>v+1);}}>{large?'Retry artwork':'↻'}</button>}</span>:<img key={attempt} src={`/api/v1/collections/${item.collection_id}/assets/${artwork.id}/thumbnail?revision=${artwork.revision}&retry=${attempt}`} loading="lazy" alt={artwork.alt_text||`${item.title} artwork`} onError={()=>setFailed(true)}/>):<span role="img" aria-label="No artwork attached" className="art-placeholder"><b aria-hidden="true">◇</b><small>No art</small></span>}</div>{('metadata_tentative' in item?item.metadata_tentative:item.effective_metadata.resolution==='tentative')&&<small className="metadata-state">Suggested metadata</small>}</div>;
}

// Games show what matters for a game: its system, whether a game catalog
// identified the files, and what each owned copy includes.
const componentNames:Record<string,string>={cartridge:'cartridge',optical_disc:'disc',tape:'tape',memory_card:'memory card',case:'case',booklet:'manual',insert:'insert',other_data:'other data',other_physical:'other item'};
function GameHeading({item}:{item:Item}){
 const system=item.effective_metadata.domain_fields?.platform?.value;
 const provider=item.effective_metadata.candidate?.provider;
 const check=provider==='org.junk.providers.local-dat'?'Identified by a game catalog':item.effective_metadata.title.source.source==='manual'?'Named by hand':item.captures.length?'Not identified by a game catalog yet':'No game files attached';
 return <header className="album-entry-heading game-entry-heading"><Artwork item={item} retryable/><div><h2>{item.title}</h2>{item.subtitle&&<p>{item.subtitle}</p>}<p className="muted">{[system||'System not identified',check].join(' · ')}</p>{item.specimens.map(specimen=><p className="muted" key={specimen.id}>{specimen.label||'Copy'}: {specimen.components.length?specimen.components.map(component=>componentNames[component.kind]??component.kind).join(', '):'no parts recorded'}</p>)}</div></header>;
}

function AlbumPlaybackStatus({item,detail=false}:{item:Pick<Item,'import_in_progress'|'album_playback'>;detail?:boolean}){
 if(!detail&&item.import_in_progress)return <span className="album-import-status"><svg aria-hidden="true" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg><strong>Import in progress</strong></span>;
 const state=item.album_playback;
 if(state?.status!=='needs_attention')return null;
 return <span className={detail?'album-playback-notice':'album-playback-status'} title={state.reason}><span aria-hidden="true">⚠ </span><strong>Album playback needs attention</strong>{detail?<span>{state.reason}</span>:null}</span>;
}

function App(){
 const navigation=useBrowseNavigation();const {route,navigate,close:closeDetails}=navigation;const {collection,search,sort,filter}=route;
 const [menuOpen,setMenuOpen]=useState(false);
 const collectionPicker=useRef<HTMLDetailsElement>(null);
 const menuToggle=useRef<HTMLButtonElement>(null);
 const [detailError,setDetailError]=useState('');const [detailLoading,setDetailLoading]=useState(false);const [detailRetry,setDetailRetry]=useState(0);const [listFailed,setListFailed]=useState(false);
 const detailsRef=useRef<HTMLElement>(null);const listScope=useRef('');
 const pageCache=useRef<{scope:string;refresh:number;items:LibraryRow[];cursor:string|null;pages:number;summaryState:Page['summary_state'];catalogRevision:string;membershipRevision:string;poll:number}|undefined>(undefined);
 function changeScope(change:Partial<BrowseLocation>,replace=false){
  const picker=collectionPicker.current;
  if(picker?.open)picker.open=false;
  if(change.collection!==undefined)picker?.querySelector('summary')?.focus();
  else if(menuOpen)menuToggle.current?.focus();
  setMenuOpen(false);
  managementRequest.current?.abort();setSelected(undefined);setError('');
  navigate({...change,item:'',batch:'',group:'',...(change.collection!==undefined&&change.collection!==collection?{list:''}:{})},replace);
 }
 const [listAddition,setListAddition]=useState<{item:Item;source?:string;track?:number;audio?:boolean}>();const [removal,setRemoval]=useState<Item>();
 useEffect(()=>setListAddition(undefined),[route.page,route.collection,route.item]);
 const [recovered,setRecovered]=useState(false);const [features,setFeatures]=useState<Features>();const [actor,setActorState]=useState<Principal>();const [ready,setReady]=useState(false);
 const [collectionPage,setCollectionPage]=useState<CollectionPageState>({key:'',items:[],cursor:null,ready:false,loading:true,error:''});const [collectionSearch,setCollectionSearch]=useState('');const [collectionRevision,setCollectionRevision]=useState(0);const [selectedCollectionExact,setSelectedCollectionExact]=useState<Collection>();const [collectionTypes,setCollectionTypes]=useState<CollectionType[]>([]);const [items,setItems]=useState<LibraryRow[]>([]);const [cursor,setCursor]=useState<string|null>(null);const [selected,setSelected]=useState<Item>();const [error,setError]=useState('');const [loginMessage,setLoginMessage]=useState('');const [notice,setNotice]=useState('');const [busy,setBusy]=useState(false);const [refresh,setRefresh]=useState(0);
 const [libraryTotal,setLibraryTotal]=useState<number|null>(null);const [libraryLoaded,setLibraryLoaded]=useState(0);
 const [digitalAdmissions,setDigitalAdmissions]=useState<DigitalSubmission[]>([]);
 useEffect(()=>{const user=actor?.user_id;const update=()=>setDigitalAdmissions(user?pendingDigitalSubmissions(user):[]);update();if(user)recoverDigitalSubmissions(user);window.addEventListener('collector-digital-submission',update);return()=>window.removeEventListener('collector-digital-submission',update);},[actor?.user_id]);
 const [account,setAccount]=useState<Account>();
 const [canCurateAny,setCanCurateAny]=useState(false);const [canManageAny,setCanManageAny]=useState(false);
 const [importPoll,setImportPoll]=useState(0);const [summaryState,setSummaryState]=useState<Page['summary_state']>('ready');
 useEffect(()=>{if(!actor||route.page!=='library'||busy||!(summaryState!=='ready'||items.some(item=>item.import_in_progress)))return;const timer=setTimeout(()=>setImportPoll(value=>value+1),2000);return()=>clearTimeout(timer);},[actor,route.page,collection,search,sort,filter,items,summaryState,importPoll,busy]);
 const collectionKey=JSON.stringify([actor?.user_id,collectionSearch,collectionRevision]);const collectionReads=useOperationScope(collectionKey);const collectionCurrent=collectionPage.key===collectionKey;const collections=collectionCurrent?collectionPage.items:[];const collectionCursor=collectionCurrent?collectionPage.cursor:null;const collectionsReady=collectionCurrent&&collectionPage.ready;const collectionLoading=!collectionCurrent||collectionPage.loading;const collectionError=collectionCurrent?collectionPage.error:'';
 useEffect(()=>{function escape(event:KeyboardEvent){if(event.key!=='Escape'||document.querySelector('[role="dialog"], :popover-open'))return;if(collectionPicker.current?.open){collectionPicker.current.open=false;collectionPicker.current.querySelector('summary')?.focus();return;}if(menuOpen){setMenuOpen(false);menuToggle.current?.focus();return;}if(route.item){managementRequest.current?.abort();closeDetails();}}function outside(event:PointerEvent){const picker=collectionPicker.current;if(picker?.open&&event.target instanceof Node&&!picker.contains(event.target))picker.open=false;}document.addEventListener('keydown',escape);document.addEventListener('pointerdown',outside);return()=>{document.removeEventListener('keydown',escape);document.removeEventListener('pointerdown',outside);};},[route.item,menuOpen]);
 useEffect(()=>{setMusicQueueUser(actor?.user_id);return()=>setMusicQueueUser(undefined);},[actor?.user_id]);
 function setActor(value?:Principal){setApiIdentity(value);setActorState(value);}
 function adoptAccount(next:Account){
  setAccount(current=>current?.id===next.id&&current.revision>next.revision?current:next);
 }
 useEffect(()=>{
  const userId=actor?.user_id;
  if(!userId||location.pathname==='/pair'||location.pathname==='/remote-media')return;
  const controller=new AbortController();
  api<Account>('/me/profile',{signal:controller.signal,operation:'Load signed-in account'}).then(next=>{
   if(!controller.signal.aborted&&next.id===userId)adoptAccount(next);
  }).catch(error=>{
   if(!controller.signal.aborted&&isApiRequestError(error)&&error.code==='unauthenticated')handleFailure(error);
  });
  return()=>controller.abort();
 },[actor?.user_id]);
 const [reauth,setReauth]=useState<number|null>(null);const reauthGeneration=useRef(0);const [reauthUsername,setReauthUsername]=useState('');const reauthSettlement=useRef<{id:number;userId:string;resolve:(identity:Principal)=>void;reject:(error:Error)=>void}|null>(null);
 useEffect(()=>{setRecentAuthenticationHandler(async({identity,signal})=>{
  const id=++reauthGeneration.current;const profile=await api<{username:string}>('/me/profile',{signal});
  signal.throwIfAborted();if(id!==reauthGeneration.current)throw new Error('Sign-in cancelled.');setReauthUsername(profile.username);
  return new Promise<Principal>((resolve,reject)=>{
   const abort=()=>finishReauth(undefined,id);
   signal.addEventListener('abort',abort,{once:true});
   reauthSettlement.current={id,userId:identity.user_id,resolve:value=>{signal.removeEventListener('abort',abort);if(value.user_id!==identity.user_id)reject(new Error('Account changed. Review the pending action.'));else resolve(value);},reject:error=>{signal.removeEventListener('abort',abort);reject(error);}};setReauth(id);
  });
 });return()=>setRecentAuthenticationHandler();},[]);
 function finishReauth(value:Principal|undefined,id:number){const settlement=reauthSettlement.current;if(settlement?.id!==id)return;reauthSettlement.current=null;reauthGeneration.current++;setReauth(null);if(value){if(value.user_id!==settlement.userId){settlement.reject(new Error('Account changed. The pending action was not submitted.'));clearSession('You are signed in as a different account. Sign in again.');return;}setActor(value);settlement.resolve(value);}else settlement.reject(new Error('Sign-in cancelled. Your changes are still here.'));}
 const [PreparationPage,setPreparationPage]=useState<React.ComponentType<PreparationPageProps>>();
 const [ActivityPage,setActivityPage]=useState<React.ComponentType<ActivityPageProps>>();
 useEffect(()=>{if(!['preparation','activity'].includes(route.page)||!features?.curation)return;let current=true;const entrypoint=route.page==='preparation'?'/library-preparation.js':'/library-activity.js';void import(/* @vite-ignore */ entrypoint).then(module=>{if(current){if(route.page==='preparation')setPreparationPage(()=>module.default);else setActivityPage(()=>module.default);}}).catch(handleFailure);return()=>{current=false;};},[route.page,features?.curation]);
 const [PurchaseInboxPage,setPurchaseInboxPage]=useState<React.ComponentType<PurchaseInboxProps>>();
 useEffect(()=>{if(route.page!=='purchases'||!features?.curation)return;let current=true;const entrypoint='/purchase-inbox.js';void import(/* @vite-ignore */ entrypoint).then(module=>{if(current)setPurchaseInboxPage(()=>module.default);}).catch(handleFailure);return()=>{current=false;};},[route.page,features?.curation]);
 const [ImportsPage,setImportsPage]=useState<React.ComponentType<ImportsPageProps>>();
 useEffect(()=>{if(route.page!=='imports'||!features?.curation)return;let current=true;const entrypoint='/library-imports.js';void import(/* @vite-ignore */ entrypoint).then(module=>{if(current)setImportsPage(()=>module.default);}).catch(handleFailure);return()=>{current=false;};},[route.page,features?.curation]);
 const [MetadataPage,setMetadataPage]=useState<React.ComponentType<MetadataPageProps>>();
 // The sidebar badge counts entries that need the curator. Only the Review
 // page polls quickly; elsewhere a slow refresh is enough.
 const [reviewCounts,setReviewCounts]=useState<{needs_you:number;nice_to_haves:number;setup:number}>();
 useEffect(()=>{if(!features?.curation||!actor)return;const controller=new AbortController();let timer:ReturnType<typeof setTimeout>;async function load(){try{const value=await api<{needs_you:number;nice_to_haves:number;setup:number}>(`/review/counts${collection?'?collection_id='+collection:''}`,{signal:controller.signal});if(!controller.signal.aborted)setReviewCounts(value);}catch{/* The badge is optional; pages report their own errors. */}if(!controller.signal.aborted)timer=setTimeout(()=>void load(),30000);}void load();return()=>{controller.abort();clearTimeout(timer);};},[features?.curation,actor?.user_id,collection,refresh]);
 useEffect(()=>{if(route.page!=='metadata'||!features?.curation)return;let current=true;const entrypoint='/library-metadata.js';void import(/* @vite-ignore */ entrypoint).then(module=>{if(current)setMetadataPage(()=>module.default);}).catch(handleFailure);return()=>{current=false;};},[route.page,features?.curation]);
 const [management,setManagement]=useState<React.ReactNode>(null);const generation=useRef(0);const managementRequest=useRef<AbortController|null>(null);

 function clearSession(message:string){
  if(location.pathname!=='/pair')navigation.reset();setApiIdentity(undefined);if(reauthSettlement.current)finishReauth(undefined,reauthSettlement.current.id);else reauthGeneration.current++;setMusicQueueUser(undefined);
  setAccount(undefined);managementRequest.current?.abort();collectionReads.cancel();openedWorkLink.current=false;generation.current++;pageCache.current=undefined;setBusy(false);setItems([]);setCollectionPage({key:'',items:[],cursor:null,ready:false,loading:true,error:''});setSelectedCollectionExact(undefined);setCanCurateAny(false);setCanManageAny(false);setCollectionTypes([]);setSelected(undefined);setManagement(null);setError('');setNotice('');setLoginMessage(message);setActor(undefined);
 }
 function handleFailure(value:unknown,forbiddenMessage?:string){
  if(isApiRequestError(value)&&value.code==='unauthenticated'){
   clearSession('Your session ended. Sign in again; the last change was not saved.');return;
  }
  setError(requestErrorMessage(value,forbiddenMessage));
 }

 useEffect(()=>{
  api<Features>('/features').then(setFeatures).catch(e=>setError(requestErrorMessage(e)));
  const recoveredUser=history.state?.recoveredUser;
  const refreshedSessionDocument=history.state?.refreshedSessionDocument;
  if(recoveredUser||refreshedSessionDocument){const state={...history.state};delete state.recoveredUser;delete state.refreshedSessionDocument;history.replaceState(state,'');}
  api<Principal>('/me').then(value=>{
   // Cross-site navigation can omit the Strict cookie even when same-origin API calls have it.
   if(!refreshedSessionDocument&&!document.querySelector('meta[name="collector-session"]')){
    history.replaceState({...history.state,recoveredUser,refreshedSessionDocument:true},'');
    location.replace(location.href);
    return;
   }
   setRecovered(recoveredUser===value.user_id);setActor(value);setLoginMessage('');setReady(true);
  }).catch(e=>{if(!isApiRequestError(e)||e.code!=='unauthenticated')setError(requestErrorMessage(e));setReady(true);});
 },[]);
 useEffect(()=>{if(!actor)return;collectionReads.cancel();setCollectionPage(state=>state.key===collectionKey?{...state,loading:true,error:''}:{key:collectionKey,items:[],cursor:null,ready:false,loading:true,error:''});const timer=setTimeout(()=>{const query=new URLSearchParams({search:collectionSearch,limit:'50'});void collectionReads.run(attempt=>api<{items:Collection[];next_cursor:string|null}>(`/collection-search?${query}`,{signal:attempt.signal}),{success:page=>setCollectionPage({key:collectionKey,items:page.items,cursor:page.next_cursor,ready:true,loading:false,error:''}),failure:e=>{setCollectionPage(state=>state.key===collectionKey?{...state,error:requestErrorMessage(e)}:state);if(isApiRequestError(e)&&e.code==='unauthenticated')handleFailure(e);},settled:()=>setCollectionPage(state=>state.key===collectionKey?{...state,loading:false}:state)});},150);return()=>clearTimeout(timer);},[collectionKey,refresh]);
 useEffect(()=>{if(!actor)return;const controller=new AbortController();Promise.all([api<{items:Collection[]}>(`/collection-search?limit=1&min_role=1`,{signal:controller.signal,operation:'Load curation access'}),api<{items:Collection[]}>(`/collection-search?limit=1&min_role=2`,{signal:controller.signal,operation:'Load collection management access'})]).then(([curators,owners])=>{if(!controller.signal.aborted){setCanCurateAny(curators.items.length>0);setCanManageAny(owners.items.length>0);}}).catch(e=>{if(!controller.signal.aborted)handleFailure(e);});return()=>controller.abort();},[actor,refresh]);
 useEffect(()=>{if(!actor||!collection){setSelectedCollectionExact(undefined);return;}const known=collections.find(value=>value.id===collection);if(known){setSelectedCollectionExact(known);return;}const controller=new AbortController();api<Collection>(`/collections/${collection}`,{signal:controller.signal}).then(value=>{if(!controller.signal.aborted)setSelectedCollectionExact(value);}).catch(e=>{if(!controller.signal.aborted)handleFailure(e);});return()=>controller.abort();},[actor,collection,collections]);
 async function moreCollections(){if(!collectionCurrent||!collectionCursor||collectionLoading)return;setCollectionPage(state=>state.key===collectionKey?{...state,loading:true,error:''}:state);const query=new URLSearchParams({search:collectionSearch,limit:'50',cursor:collectionCursor});await collectionReads.run(attempt=>api<{items:Collection[];next_cursor:string|null}>(`/collection-search?${query}`,{signal:attempt.signal}),{success:page=>setCollectionPage(state=>state.key===collectionKey?{...state,items:[...state.items,...page.items.filter(value=>!state.items.some(previous=>previous.id===value.id))],cursor:page.next_cursor}:state),failure:e=>{setCollectionPage(state=>state.key===collectionKey?{...state,error:requestErrorMessage(e)}:state);if(isApiRequestError(e)&&e.code==='unauthenticated')handleFailure(e);},settled:()=>setCollectionPage(state=>state.key===collectionKey?{...state,loading:false}:state)});}
 useEffect(()=>{let active=true;if(actor)api<CollectionType[]>('/collection-types').then(value=>{if(active)setCollectionTypes(value);}).catch(e=>{if(active)handleFailure(e);});return()=>{active=false;};},[actor]);
 useEffect(()=>{
  if(!actor||route.page!=='library')return;
  const current=++generation.current;
  const controller=new AbortController();
  const scope=JSON.stringify([actor.user_id,collection,search,sort,filter]);
  const sameScope=listScope.current===scope;
  const previous=sameScope&&pageCache.current?.scope===scope?pageCache.current:undefined;
  const append=previous?.refresh===refresh&&previous.poll===importPoll&&previous.pages<navigation.pages;
  const background=!!(previous&&previous.refresh===refresh&&previous.poll!==importPoll&&previous.pages===navigation.pages);
  if(!background){setBusy(true);setListFailed(false);}
  if(!sameScope){
   listScope.current=scope;
   setItems([]);setCursor(null);setLibraryTotal(null);setLibraryLoaded(0);setSummaryState('ready');
  }
  const isCurrent=()=>!controller.signal.aborted&&current===generation.current;
  const scopeQuery=new URLSearchParams({sort,filter});
  if(collection)scopeQuery.set('collection_id',collection);
  if(search)scopeQuery.set('search',search);
  const readCount=()=>api<components['schemas']['CatalogSummary']>(
   `/library/summary?${scopeQuery}`,{signal:controller.signal},
  ).catch(()=>undefined);

  async function readPages(start?:NonNullable<typeof previous>){
   let next=start?.cursor??null;
   let found=start?.items??[];
   let pending:Page['summary_state']=start?.summaryState??'ready';
   let catalogRevision=start?.catalogRevision??'';
   let membershipRevision=start?.membershipRevision??'';
   for(let index=start?.pages??0;index<navigation.pages;index++){
    let page:Page;
    do {
     const query=new URLSearchParams(scopeQuery);
     query.set('limit','50');
     if(next)query.set('cursor',next);
     page=await api<Page>(`/library?${query}`,{signal:controller.signal});
     controller.signal.throwIfAborted();
     if(page.summary_state==='retrying'||(page.summary_state==='pending'&&pending==='ready'))pending=page.summary_state;
     next=page.next_cursor??null;
    } while(filter==='album_playback_needs_attention'&&!page.items.length&&next);
    catalogRevision=page.catalog_revision;membershipRevision=page.membership_revision;
    found=[...found,...page.items];
    if(isCurrent()&&(!previous||start)){
     setItems(found);setLibraryLoaded(found.length);setCursor(next);setSummaryState(pending);
    }
    if(!next)break;
   }
   return {items:found,cursor:next,summaryState:pending,catalogRevision,membershipRevision};
  }

  async function refreshRows(start:NonNullable<typeof previous>){
   const pendingRows=start.items.filter(row=>row.summary_state!=='ready'||row.import_in_progress);
   if(!pendingRows.length)return;
   const changed=new Map<string,LibraryRow>();
   let catalogRevision=start.catalogRevision;
   for(let index=0;index<pendingRows.length;index+=20){
    const rows=pendingRows.slice(index,index+20);
    const query=new URLSearchParams(scopeQuery);
    query.set('row_ids',rows.map(row=>row.id).join(','));
    query.set('membership_revision',start.membershipRevision);
    query.set('max_bytes','131072');
    const page=await api<Page>(`/library?${query}`,{signal:controller.signal});
    if(page.next_cursor||page.items.length!==rows.length)return;
    for(const row of page.items)changed.set(row.id,row);
    catalogRevision=page.catalog_revision;
   }
   const items=start.items.map(row=>changed.get(row.id)??row);
   const summaryState:Page['summary_state']=items.some(row=>row.summary_state==='retrying')?'retrying':
    items.some(row=>row.summary_state==='pending')?'pending':'ready';
   return {...start,items,summaryState,catalogRevision};
  }

  const timer=setTimeout(async()=>{
   try{
    const refreshVisible=previous&&background&&filter!=='album_playback_needs_attention';
    if(refreshVisible){
     let updated;
     try{updated=await refreshRows(previous);}
     catch(error){
      if(!isApiRequestError(error)||error.code!=='revision_conflict')throw error;
     }
     if(!isCurrent())return;
     if(updated){
      pageCache.current={...updated,poll:importPoll};
      setItems(current=>retainUnchanged(current,updated.items));setSummaryState(updated.summaryState);setListFailed(false);setError('');
      return;
     }
    }
    // Optional counts share the scope, but never gate the page request.
    const count=readCount();
    let result;
    try{result=await readPages(append?previous:undefined);}
    catch(error){
     if(!isCurrent()||!isApiRequestError(error)||error.code!=='revision_conflict')throw error;
     result=await readPages();
    }
    if(!isCurrent())return;
    pageCache.current={...result,scope,refresh,poll:importPoll,pages:navigation.pages};
    setSummaryState(result.summaryState);setItems(current=>retainUnchanged(current,result.items));setCursor(result.cursor);
    setLibraryLoaded(result.items.length);setListFailed(false);
    if(!background||previous.catalogRevision!==result.catalogRevision)setLibraryTotal(null);
    setError('');
    setBusy(false);
    const summary=await count;
    if(isCurrent()&&summary?.catalog_revision===result.catalogRevision&&summary.total_is_exact){
     setLibraryTotal(summary.total_items);
    }
   }catch(error){
    if(!isCurrent())return;
    const accessLost=isApiRequestError(error)&&['forbidden','unauthenticated'].includes(error.code);
    if(!background||accessLost){pageCache.current=undefined;setCursor(null);}
    if(accessLost){
     setItems([]);setLibraryTotal(null);setLibraryLoaded(0);
    }
    if(isApiRequestError(error)&&['revision_conflict','catalog_busy'].includes(error.code)){
     setListFailed(error.status===503);setSummaryState('pending');
     setError(error.status===503?'Library is busy; retrying…':'Library is changing; refreshing…');
    }else{setListFailed(true);handleFailure(error);}
   }finally{if(isCurrent())setBusy(false);}
  },180);
  return()=>{clearTimeout(timer);controller.abort();generation.current++;};
 },[actor,collection,search,sort,filter,refresh,importPoll,navigation.pages,route.page]);

 useEffect(()=>{
  if(!actor||!route.item||route.page!=='library'){setSelected(undefined);setDetailLoading(false);setDetailError('');return;}
  const controller=new AbortController();setSelected(current=>current?.id===route.item?current:undefined);setDetailLoading(true);setDetailError('');
  api<Item>(`/items/${encodeURIComponent(route.item)}`,{signal:controller.signal}).then(item=>{
   if(controller.signal.aborted)return;
   if(item.deleted&&filter!=='removed')throw new Error('This entry was removed. Restore it from Removed entries.');
   if(collection&&item.collection_id!==collection)throw new Error('This entry is not in the selected collection.');
   setSelected(item);
  }).catch(e=>{if(controller.signal.aborted)return;setSelected(undefined);if(isApiRequestError(e)&&e.code==='unauthenticated')handleFailure(e);else setDetailError(isApiRequestError(e)&&[403,404].includes(e.status)?'This entry is unavailable or you no longer have access.':requestErrorMessage(e));}).finally(()=>{if(!controller.signal.aborted)setDetailLoading(false);});
  return()=>controller.abort();
 },[actor,route.item,collection,filter,refresh,detailRetry,route.page]);
 useEffect(()=>{if(route.item&&!management)detailsRef.current?.focus({preventScroll:true});},[route.item,detailLoading,management]);
 useBrowseScrollRestore(navigation.restore,route.page==='library'&&!busy&&!management&&pageCache.current?.scope===JSON.stringify([actor?.user_id,collection,search,sort,filter]),navigation.revision,!route.item);
 function openItem(item:Pick<Item,'id'>){managementRequest.current?.abort();navigate({item:item.id});}
 function loadMore(){if(cursor&&!busy)navigation.setPages(navigation.pages+1);}
 async function changeItemVisibility(item:Item,removed:boolean){
  try{
   await api<Item>(`/items/${item.id}/${removed?'remove':'restore'}`,{method:'POST',body:JSON.stringify({expected_revision:item.revision})});
   setNotice(removed?'Entry removed.':'Entry restored.');
   navigate({filter:removed?'removed':'all',item:item.id});setRefresh(value=>value+1);
  }catch(error){handleFailure(error,'You no longer have permission to change this entry.');}
 }
 async function openManagement(kind:'curation'|'administration'|'security'|'work-history'|'collection-access',adding=false,initialSection:'details'|'files'|'evidence'|'reimport'|'recovery'|'documents'='details',target:Pick<Item,'id'|'collection_id'>|undefined=selected,initialAnalysis?:{sourceId?:string;operation:'structure'|'accuraterip'|'files'}){
  if(menuOpen)menuToggle.current?.focus();setMenuOpen(false);
  if(kind==='work-history'&&!new URL(location.href).searchParams.has('work'))pushWorkLocation('list');
  managementRequest.current?.abort();const controller=new AbortController();managementRequest.current=controller;
  try{
   // Browse rows can lag a just-published Capture. Open curation from a fresh
   // authorized Item so its module panels never inherit an obsolete graph.
   const [module,currentItem]=await Promise.all([
    import(/* @vite-ignore */ `/${kind}.js`),
    kind==='curation'&&!adding&&target?api<Item>(`/items/${target.id}`,{signal:controller.signal,operation:'Load entry for editing'}):Promise.resolve(undefined),
   ]);
   if(controller.signal.aborted)return;
   if(currentItem&&route.item===currentItem.id)setSelected(currentItem);
   const targetCollection=currentItem?.collection_id||selected?.collection_id||collection;
   const exact=targetCollection&&!collections.some(value=>value.id===targetCollection)?await api<Collection>(`/collections/${targetCollection}`,{signal:controller.signal}):undefined;
   if(controller.signal.aborted)return;
   const available=exact?[exact,...collections]:collections;
   setManagement(React.createElement(module.default,{collections:kind==='curation'?available.filter(value=>value.content_permissions.can_edit):available,initialCollectionId:kind==='collection-access'?targetCollection:available.find(value=>value.id===targetCollection&&value.content_permissions.can_edit)?.id,collectionTypes,initialSection,initialAnalysis,onRecoveryCodesIssued:()=>setRecovered(false),onProfile:(next:Account)=>{if(!controller.signal.aborted&&next.id===actor?.user_id)adoptAccount(next);},selected:currentItem,initialItemId:kind==='work-history'?route.item:undefined,onClose:()=>{controller.abort();if(kind==='work-history'){const url=new URL(location.href);url.searchParams.delete('work');history.replaceState({...history.state},'',url);}setManagement(null);setRefresh(n=>n+1);},onSaved:(item:Item,replacedItemId?:string)=>{if(controller.signal.aborted)return;if(kind!=='work-history'&&(!route.item||route.item===item.id||route.item===replacedItemId)){navigate({item:item.id},!!route.item);setSelected(item);}setRefresh(n=>n+1);},onSessionExpired:()=>{if(!controller.signal.aborted)clearSession('Your session ended. Sign in again; the last change was not saved.');}}));
  }catch(e){if(!controller.signal.aborted)handleFailure(e);}
 }
 useEffect(()=>{const open=(event:Event)=>{const detail=(event as CustomEvent<{item:string;collection:string}>).detail;setManagement(null);navigate({page:'metadata',item:detail.item,collection:detail.collection});};window.addEventListener('collector-open-metadata',open);return()=>window.removeEventListener('collector-open-metadata',open);},[route]);
 // The Library dialog sends imports here, so every import takes one path.
 useEffect(()=>{const open=(event:Event)=>{const detail=(event as CustomEvent<{collection:string;attach:string}>).detail;setManagement(null);navigate({page:'imports',collection:detail.collection,item:'',attach:detail.attach});};window.addEventListener('collector-open-imports',open);return()=>window.removeEventListener('collector-open-imports',open);},[route]);
 useEffect(()=>{const open=()=>void openManagement('work-history');window.addEventListener('collector-open-work',open);return()=>window.removeEventListener('collector-open-work',open);},[collections,route.item,collection]);
 const openedWorkLink=useRef(false);
 useEffect(()=>{if(actor&&collectionsReady&&features?.curation&&(route.page!=='activity'||!!route.batch)&&new URL(location.href).searchParams.has('work')&&!openedWorkLink.current){openedWorkLink.current=true;void openManagement('work-history');}},[actor,collectionsReady,features?.curation]);
 useEffect(()=>{const reopen=()=>{const current=readLocation();if(actor&&collectionsReady&&features?.curation&&!management&&(current.page!=='activity'||!!current.batch)&&new URL(location.href).searchParams.has('work'))void openManagement('work-history');};window.addEventListener('popstate',reopen);return()=>window.removeEventListener('popstate',reopen);},[actor,collectionsReady,features?.curation,management,collections,route.item,collection]);
 async function signOut(){
  try{await api('/auth/logout',{method:'POST'});clearSession('');}
  catch(e){if(isApiRequestError(e)&&e.code==='unauthenticated')clearSession('');else handleFailure(e);}
 }

 if(!ready)return <div className="loading">Opening your collection…</div>;
 if(!actor)return <Login features={features} error={loginMessage||error} onLogin={(value,recovery)=>{
  if(recovery)history.replaceState({...history.state,recoveredUser:value.user_id},'');
  // Load the document with the session cookie so its playback policy can include trusted origins.
  location.reload();
 }}/>;
 if(location.pathname==='/remote-media')return <RemoteMediaTest key={actor.user_id}/>;
 if(location.pathname==='/pair')return <><PairDevice key={actor.user_id} onSignOut={()=>void signOut()} onSessionExpired={()=>clearSession('Sign in again to approve this app.')}/>{reauth!==null&&<RecentAuthentication key={reauth} username={reauthUsername} passkeys={!!features?.passkeys} onAuthenticated={value=>finishReauth(value,reauth)} onCancel={()=>finishReauth(undefined,reauth)}/>}</>;
 const clientOnly=!!features&&!features.curation&&!features.administration;
 const noCollections=collectionsReady&&collections.length===0&&!collectionSearch;
 const selectedCollection=selectedCollectionExact?.id===collection?selectedCollectionExact:collections.find(c=>c.id===collection);
 const accountName=account?.id===actor.user_id?account.display_name||account.username:'';
 const pageTitles:Record<BrowseLocation['page'],string>={purchases:'Purchase inbox',library:'Library',lists:'Lists',imports:'Add to library',metadata:'Review',preparation:'Saved formats',activity:'Activity'};
 function destination(page:BrowseLocation['page']){return <button type="button" aria-label={pageTitles[page]} aria-current={route.page===page?'page':undefined} className={`nav-destination ${route.page===page?'active':''}`} onClick={()=>changeScope({page})}><NavigationIcon name={page}/><span><strong>{pageTitles[page]}</strong></span>{page==='metadata'&&!!reviewCounts?.needs_you&&<span className="nav-badge" aria-label={`${reviewCounts.needs_you} need you`}>{reviewCounts.needs_you}</span>}</button>;}
 return <div className={`shell ${route.item?'viewing-entry':''}`}><a className="skip-link" href="#workspace">Skip to content</a><aside className={`sidebar ${menuOpen?'menu-open':''}`} aria-label="App sidebar"><header className="sidebar-header"><a className="brand" href="/"><NavigationIcon name="library"/><span>Junk Collector</span></a><button className="menu-toggle" ref={menuToggle} type="button" aria-expanded={menuOpen} aria-controls="app-navigation" onClick={()=>setMenuOpen(value=>!value)}>{menuOpen?'Close menu':'Menu'}</button></header><details className="collection-scope" ref={collectionPicker}><summary><span>Collection</span><strong>{selectedCollection?.name||(collection?'Selected collection':'All collections')}</strong><svg aria-hidden="true" viewBox="0 0 24 24"><path d="m7 10 5 5 5-5"/></svg></summary><div className="collection-options"><nav aria-label="Collections"><label className="collection-search">Find a collection<input type="search" maxLength={256} value={collectionSearch} onChange={event=>setCollectionSearch(event.target.value)}/></label><button aria-pressed={!collection} onClick={()=>changeScope({collection:''})}>All collections</button>{selectedCollection&&!collections.some(value=>value.id===selectedCollection.id)&&<button aria-pressed="true" onClick={()=>changeScope({collection:selectedCollection.id})}>{selectedCollection.name}</button>}{collections.map(c=><button key={c.id} aria-pressed={collection===c.id} onClick={()=>changeScope({collection:c.id})}>{c.name}</button>)}{collectionLoading&&<span role="status">Loading collections…</span>}{collectionError&&<span role="alert">{collectionError} <button onClick={()=>setCollectionRevision(value=>value+1)}>Retry collections</button></span>}{collectionsReady&&!collections.length&&collectionSearch&&<p className="muted">No matching collections.</p>}{collectionCursor&&<button disabled={collectionLoading} onClick={()=>void moreCollections()}>More collections</button>}</nav></div></details><div className="sidebar-content" id="app-navigation"><nav className="task-navigation" aria-label="Collection tasks"><section className="nav-group" aria-labelledby="browse-navigation-title"><h2 id="browse-navigation-title">Browse</h2>{destination('library')}{destination('lists')}</section>{features?.curation&&<section className="nav-group" aria-labelledby="organize-navigation-title"><h2 id="organize-navigation-title">Organize</h2>{canCurateAny&&<>{destination('imports')}{destination('metadata')}{destination('purchases')}{(!collection||selectedCollection?.supports_listening)&&destination('preparation')}</>}{destination('activity')}</section>}</nav>{((features?.curation&&canManageAny)||(features?.administration&&actor.administrator))&&<nav className="management-navigation nav-group" aria-labelledby="manage-navigation-title"><h2 id="manage-navigation-title">Manage</h2>{features?.curation&&canManageAny&&<button aria-label="Manage collection access" onClick={()=>openManagement('collection-access')}><NavigationIcon name="access"/><span>Collection access</span></button>}{features?.administration&&actor.administrator&&<button onClick={()=>openManagement('administration')}><NavigationIcon name="server"/><span>Administration</span></button>}</nav>}<nav className="account-navigation" aria-label="Your account">{accountName&&<p className="sidebar-account-name">{accountName}</p>}<a href="/remote-media">Test remote playback access</a><button onClick={()=>openManagement('security')}><NavigationIcon name="account"/><span>Account &amp; security</span></button><button className="sign-out" onClick={signOut}>Sign out</button></nav></div></aside>
 <main id="workspace" tabIndex={-1}><header className="page-heading"><div><h1>{pageTitles[route.page]}</h1></div>{route.page==='library'&&<span className="collection-count">{items.length}{cursor?'+':''} {items.length===1&&!cursor?'entry':'entries'}</span>}</header>

 {recovered&&<p role="status" className="notice">Account recovered. Save new recovery codes before signing out. <button onClick={()=>void openManagement('security',false,'recovery')}>Save new recovery codes</button></p>}
 {clientOnly&&<div className="notice" role="note"><strong>Browse and play only at this address.</strong> To make changes, use the private management address printed by the server. Never expose that address publicly.</div>}
 {selectedCollection?.content_permissions.message&&<ContentNotice collection={selectedCollection}/>}{route.page!=='purchases'&&(route.page!=='lists'||!route.list)&&<div className="toolbar"><label className="search"><span aria-hidden="true">⌕</span><input type="search" value={search} maxLength={256} onChange={e=>changeScope({search:e.target.value},true)} placeholder={route.page==='lists'?'Find a list':'Find a title, artist, or platform'} aria-label="Search collection"/></label>{route.page==='library'&&features?.curation&&canCurateAny&&(!collection||selectedCollection?.content_permissions.can_edit)&&<button className="primary" disabled={!collectionTypes.length} onClick={()=>openManagement('curation',true)}>Add / import</button>}</div>}
 {digitalAdmissions.map(receipt=><p key={receipt.key} role={receipt.error?'alert':'status'} className={receipt.error?'notice error':'notice'}>{receipt.title}: {receipt.error?`${receipt.failure==='rejected'?'Queue request rejected.':'Queue unconfirmed.'} ${receipt.error}`:'Queueing album…'} {receipt.error&&<button disabled={receipt.unreadable} onClick={()=>void submitDigitalAlbum(receipt).catch(()=>{})}>Retry queue request</button>}{(receipt.failure==='rejected'||receipt.unreadable&&!!receipt.itemId)&&<button onClick={()=>dismissDigitalSubmission(receipt)}>{receipt.unreadable?'Discard unreadable receipt':'Dismiss'}</button>}</p>)}
 {route.page==='lists'?<CollectionLists key={`${actor.user_id}/${collection}`} collection={collection} listId={route.list} search={search} canEdit={!!features?.curation&&!!selectedCollection?.effective_permissions.can_curate} onSelect={list=>navigate({list,item:''})} onEntry={item=>navigate({page:'library',item,list:''})} onPrepare={item=>navigate({page:'preparation',item,list:''})} onSessionExpired={()=>clearSession('Your session ended. Sign in again.')}/>:route.page==='preparation'?(PreparationPage?<PreparationPage restore={navigation.restore} navigationRevision={navigation.revision} userId={actor.user_id} pages={navigation.pages} onMore={()=>navigation.setPages(navigation.pages+1)} collection={collection} search={search} attention={route.attention} preset={route.preparationPreset} itemId={route.item} batchId={route.batch} onQuery={navigate} onMetadata={(item,collection)=>navigate({page:'metadata',item,collection,batch:''})} onChanged={()=>setRefresh(v=>v+1)} onSessionExpired={()=>clearSession('Your session ended. Sign in again.')}/>:<p role="status">Opening audio preparation…</p>):route.page==='activity'?(ActivityPage?<ActivityPage collection={collection} collections={collections} itemId={route.item} batchId={route.batch} onQuery={navigate} onTask={(page,item,collection,preparationPreset)=>navigate({page:page==='review'?'metadata':page,item,collection,batch:'',...(preparationPreset?{preparationPreset}:{})})} onChanged={()=>setRefresh(v=>v+1)} onSessionExpired={()=>clearSession('Your session ended. Sign in again.')}/>:<p role="status">Opening activity…</p>):route.page==='purchases'?(features?.curation?(PurchaseInboxPage?<PurchaseInboxPage canAdminister={!!features?.administration&&actor.administrator} key={`${actor.user_id}:${collection}`} userId={actor.user_id} collection={collection} canCurate={!!selectedCollection?.effective_permissions.can_curate} canCreate={selectedCollection?.binding.state==='assigned'&&selectedCollection.binding.module==='org.junk.games'} onSessionExpired={()=>clearSession('Sign in again to review purchases.')} onChanged={()=>setRefresh(v=>v+1)}/>:<p role="status">Opening purchase inbox…</p>):<p>Use the private management address to review purchases.</p>):route.page==='imports'?(features?.curation?(ImportsPage?<ImportsPage key={`${actor.user_id}:${collection}`} userId={actor.user_id} collection={collection} collections={collections} itemId={route.item} attach={route.attach} onQuery={navigate} onMetadata={(item,collection)=>navigate({page:'metadata',item,collection})} onReview={change=>navigate({page:'metadata',item:'',ingest:'',intake:'',tab:'',...change})} onChanged={()=>setRefresh(v=>v+1)} onSessionExpired={()=>clearSession('Your session ended. Sign in again.')}/>:<p role="status">Opening Add to library…</p>):<p>Use the private management address to import files.</p>):route.page==='metadata'?(features?.curation?(MetadataPage?<MetadataPage restore={navigation.restore} navigationRevision={navigation.revision} userId={actor.user_id} collection={collection} search={search} itemId={route.item} ingestId={route.ingest} intake={route.intake} tab={route.tab} reason={route.reason} system={route.system} batchId={route.batch} groupIds={route.group} onBatch={batch=>navigate({batch,item:''})} onLibrary={item=>navigate({page:'library',collection:item.collection_id,item:item.id,...(item.deleted?{filter:'removed'}:{})})} onOpenEntry={(item,collection)=>navigate({page:'library',collection,item})} onOpenFormats={(item,collection)=>navigate({page:'preparation',collection,item,batch:''})} onQuery={navigate} onCounts={setReviewCounts} onChanged={()=>setRefresh(value=>value+1)} onSessionExpired={()=>clearSession('Your session ended. Sign in again.')}/>:<p role="status">Opening Review…</p>):<p role="alert">Use the private management address to review entries.</p>):<>
 <div className="browse-options"><label>Sort by<select aria-label="Sort by" value={sort} onChange={e=>changeScope({sort:e.target.value as BrowseLocation['sort']})}><option value="title">Title</option><option value="recently_added">Recently added</option><option value="artist">Artist</option><option value="platform">Platform</option></select></label><label>Show<select aria-label="Show" value={filter} onChange={e=>changeScope({filter:e.target.value as BrowseLocation['filter']})}><option value="all">All entries</option><option value="wishlist">Wishlist</option><option value="files_attached">Files attached</option>{(!selectedCollection||selectedCollection.supports_listening||filter==='playable'||filter==='album_playback_needs_attention')&&<><option value="playable">Playable audio</option><option value="album_playback_needs_attention">Album playback needs attention</option></>}<option value="needs_attention">Needs my attention</option>{features?.curation&&canCurateAny&&<option value="removed">Removed entries</option>}</select></label>{(search||filter!=='all')&&<button onClick={()=>changeScope({search:'',filter:'all'})}>Clear filters</button>}</div>
 {libraryTotal!==null&&<p role="status" className="muted">{libraryLoaded} of {libraryTotal} entries loaded{busy?'…':''}</p>}
 {summaryState!=='ready'&&<p role={summaryState==='retrying'?'alert':'status'} className="muted">{summaryState==='retrying'?'Some summaries could not be updated. Retrying…':'Updating library summaries…'}</p>}
 {filter==='album_playback_needs_attention'&&<p className="muted">Albums with missing discs or tracks that are not ready to play.</p>}{filter==='removed'&&<p className="muted">Removed entries keep their files and history. Open one to restore it or delete it permanently.</p>}
{notice&&<div role="status" className="notice">{notice}<button onClick={()=>setNotice('')} aria-label="Dismiss notice">×</button></div>}{error&&<div role="alert" className="notice error">{error}<button onClick={()=>setError('')} aria-label="Dismiss error">×</button></div>}
 <div className={`browser ${route.item?'has-detail':''}`}><section className="entry-list" aria-label="Collection entries" aria-busy={busy}><div className="list-heading"><span>Title / edition</span><span>{items.some(item=>item.module==='org.junk.music')?(items.every(item=>item.module==='org.junk.music')?'AccurateRip':'Checks / identity'):'Identity'}</span></div>{!items.length&&!busy&&!listFailed&&summaryState==='ready'?<EmptyState search={search||(filter!=='all'?'filtered':'')} noCollections={noCollections} canAdminister={!!features?.administration&&actor.administrator} canCurate={canCurateAny} onCreate={()=>openManagement('administration')}/>:items.map(item=>{const type=collectionTypes.find(value=>value.id===item.module);const summary=item.context;return <div className="collection-entry" key={item.id}><button className={`collection-row ${selected?.id===item.id?'selected':''}`} data-item-id={item.id} aria-expanded={route.item===item.id} onClick={()=>openItem(item)}><Artwork item={item}/><span className="row-text"><strong>{item.title}</strong><span>{[item.subtitle,summary].filter(Boolean).join(' · ')||'No edition details'}</span><small>{type?.collection_type_label||`Unavailable type · ${item.module}`}{item.wishlist?' · Wishlist':''}</small><AlbumPlaybackStatus item={item}/></span></button>{item.summary_state!=='ready'?<span className="audio-check-status">{item.summary_state==='retrying'?'Summary unavailable · retrying…':'Updating summary…'}</span>:item.module==='org.junk.music'?<AudioCheckStatus item={item} onOpen={features?.curation&&item.can_edit&&!item.deleted?()=>void openManagement('curation',false,'evidence',item,{operation:'accuraterip'}):undefined}/>:<span className={`identity ${item.identity}`}>{item.identity==='tentative'?'Suggested match':item.identity==='unidentified'?'Unidentified':item.identity==='confirmed'?'Confirmed':'Selected match'}</span>}</div>;})}{listFailed&&<div className="empty"><h2>Entries could not be loaded</h2><button onClick={()=>setRefresh(v=>v+1)}>Retry loading entries</button></div>}{cursor&&<MoreButton className="load-more" loading={busy} loadingText="Loading entries…" onClick={loadMore}>Load more</MoreButton>}{busy&&<p role="status" className="muted">Loading entries…</p>}</section>
 {route.item&&<section ref={detailsRef} tabIndex={-1} className="detail-view" aria-label="Selected entry"><button className="back-to-results" onClick={()=>{managementRequest.current?.abort();closeDetails();}}>Back to results</button>{detailLoading&&<p role="status">{selected?.id===route.item?'Updating entry…':'Loading entry…'}</p>}{detailError&&<div role="alert" className="notice error">{detailError}<button onClick={()=>setDetailRetry(v=>v+1)}>Retry entry</button></div>}{selected?.id===route.item&&<Detail key={selected.id} refresh={refresh} item={selected} onTracksChanged={item=>setSelected(current=>current?.id===item.id?item:current)} curation={!!features?.curation&&selected.content_permissions.can_edit} listEditing={!!features?.curation&&selected.effective_permissions.can_curate} onAddToList={(source,track,audio)=>setListAddition({item:selected,source,track,audio})} accessManagement={!!features?.curation&&selected.effective_permissions.can_manage_access} onMetadata={()=>navigate({page:'metadata',item:selected.id})} onPreparation={()=>navigate({page:'preparation',item:selected.id,collection:selected.collection_id,batch:''})} onOpenAnalysis={(sourceId,operation='accuraterip')=>void openManagement('curation',false,'evidence',selected,{sourceId,operation})} onEdit={()=>openManagement('curation')} onAttach={()=>openManagement('curation',false,'files')} onAttachDocument={()=>openManagement('curation',false,'documents')} onReimport={()=>openManagement('curation',false,'reimport')} onRemove={()=>setRemoval(selected)} onPurge={()=>setRemoval(selected)} onRestore={()=>void changeItemVisibility(selected,false)} onManageAccess={()=>openManagement('collection-access')} onOpenHistory={()=>openManagement('work-history')} onClose={()=>{managementRequest.current?.abort();closeDetails();}} onSessionExpired={()=>clearSession('Your session ended. Sign in again.')}/>}</section>}</div></>}</main><MediaDock key={actor.user_id} onSessionExpired={()=>clearSession('Your session ended. Sign in again.')}/>{removal&&actor&&<RemoveEntryDialog key={removal.id} item={removal} onClose={()=>setRemoval(undefined)} onSessionExpired={()=>clearSession('Your session ended. Sign in again.')} onDone={({removed,kept,freed})=>{const entry=removal;setRemoval(undefined);if(kept){setNotice(`Deleted the files of “${entry.title}” and freed ${bytes(freed??0)}. The entry stays.`);navigate({item:entry.id});}else if(freed!==undefined){setNotice(`Deleted “${entry.title}” permanently and freed ${bytes(freed)}.`);navigate({item:''});}else if(removed){setNotice('Entry removed.');navigate({filter:'removed',item:removed.id});}setRefresh(value=>value+1);}}/>}{listAddition&&<CollectionListChooser key={`${actor.user_id}/${listAddition.item.id}/${listAddition.source}/${listAddition.track}`} userId={actor.user_id} collectionId={listAddition.item.collection_id} itemId={listAddition.item.id} kind={listAddition.audio||listAddition.source||listAddition.item.domain.module==='org.junk.music'?'music_tracks':'items'} label={listAddition.track?`Track ${listAddition.track} from ${listAddition.item.title}`:listAddition.source?`Disc from ${listAddition.item.title}`:listAddition.item.title} source={listAddition.source} track={listAddition.track} onClose={()=>setListAddition(undefined)} onOpen={list=>{setListAddition(undefined);navigate({page:'lists',collection:listAddition.item.collection_id,list,item:''});}} onSessionExpired={()=>clearSession('Your session ended. Sign in again.')}/>} {management}{reauth!==null&&<RecentAuthentication key={reauth} username={reauthUsername} passkeys={!!features?.passkeys} onAuthenticated={value=>finishReauth(value,reauth)} onCancel={()=>finishReauth(undefined,reauth)}/>}</div>;
}

function ContentNotice({collection}:{collection:Collection}){
 return <div className="notice" role="note"><strong>{collection.content_permissions.status==='legacy_unassigned'?'Collection type not assigned.':'Collection content is read-only.'}</strong> {collection.content_permissions.message}{collection.content_permissions.administrator_commands?.map(command=><code className="admin-command" key={command}>{command}</code>)}</div>;
}

function EmptyState({search,noCollections,canAdminister,canCurate,onCreate}:{search:string;noCollections:boolean;canAdminister:boolean;canCurate:boolean;onCreate:()=>void}){
 if(search)return <div className="empty"><span aria-hidden="true">▤</span><h2>No matching entries</h2></div>;
 if(noCollections&&canAdminister)return <div className="empty"><span aria-hidden="true">▤</span><h2>Start with a collection.</h2><button className="primary" onClick={onCreate}>Create collection</button></div>;
 if(noCollections)return <div className="empty"><span aria-hidden="true">▤</span><h2>No collections are visible.</h2><p>Ask a collection owner for access.</p></div>;
 if(canCurate)return <div className="empty"><span aria-hidden="true">▤</span><h2>This collection is empty.</h2><p>Use Add / import to add an entry.</p></div>;
 return <div className="empty"><span aria-hidden="true">▤</span><h2>This collection is empty.</h2></div>;
}

function RecentAuthentication({username,passkeys,onAuthenticated,onCancel}:{username:string;passkeys:boolean;onAuthenticated:(principal:Principal)=>void;onCancel:()=>void}){
 const [password,setPassword]=useState('');const [error,setError]=useState('');const [busy,setBusy]=useState(false);const panel=useRef<HTMLElement>(null);const operation=useOperationScope(username);
 function cancel(){operation.cancel();onCancel();}
 useEffect(()=>{const previous=document.activeElement as HTMLElement|null;function keydown(event:KeyboardEvent){if(event.key==='Escape'){event.preventDefault();event.stopImmediatePropagation();cancel();}if(event.key==='Tab'&&panel.current){const controls=[...panel.current.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled)')];const first=controls[0],last=controls.at(-1);if(event.shiftKey&&document.activeElement===first){event.preventDefault();last?.focus();}else if(!event.shiftKey&&document.activeElement===last){event.preventDefault();first?.focus();}}}document.addEventListener('keydown',keydown,true);return()=>{operation.cancel();document.removeEventListener('keydown',keydown,true);if(previous?.isConnected)previous.focus();};},[]);
 async function authenticate(method:'password'|'passkey'){
  setBusy(true);setError('');await operation.run(async attempt=>{
   if(method==='passkey')await usePasskey(username,attempt.signal);
   else await api('/auth/login',{method:'POST',signal:attempt.signal,body:JSON.stringify({username,password,device_name:'Web browser'})});
   return api<Principal>('/me',{signal:attempt.signal});
  },{success:value=>{setPassword('');onAuthenticated(value);},failure:value=>setError(requestErrorMessage(value)),settled:()=>setBusy(false)});
 }

 return <div className="modal-backdrop reauth-backdrop"><section ref={panel} className="modal" role="dialog" aria-modal="true" aria-labelledby="reauth-title"><h2 id="reauth-title">Confirm it is you</h2><p>Your draft is still here. Sign in again as {username}; the pending action will be submitted after success. Cancel to review and submit it yourself later.</p><form onSubmit={event=>{event.preventDefault();void authenticate('password');}}><label>Password<input autoFocus type="password" autoComplete="current-password" value={password} onChange={event=>setPassword(event.target.value)}/></label><button disabled={busy||!password}>Continue</button></form>{passkeys&&<button disabled={busy} onClick={()=>void authenticate('passkey')}>Use a passkey</button>}<button onClick={cancel}>Cancel and keep draft</button>{error&&<p role="alert" className="notice error">{error}</p>}</section></div>;
}

function Login({features,error,onLogin}:{features?:Features;error:string;onLogin:(actor:Principal,recovery?:boolean)=>void}){
 const [enteredUsername,setEnteredUsername]=useState('');const [password,setPassword]=useState('');const [code,setCode]=useState('');const [newPassword,setNewPassword]=useState('');const [recovering,setRecovering]=useState(false);const [message,setMessage]=useState(error);const [busy,setBusy]=useState(false);
 const defaultUsername=features?.multi_user===false?features.default_username:undefined;
 const username=defaultUsername??enteredUsername;
 useEffect(()=>{setMessage(error);},[error]);
 async function completeLogin(recovery=false){const principal=await api<Principal>('/me');setPassword('');setCode('');setNewPassword('');onLogin(principal,recovery);}
 async function submitPassword(){setBusy(true);setMessage('');try{await api('/auth/login',{method:'POST',body:JSON.stringify({username,password,device_name:'Web browser'})});await completeLogin().catch(e=>{throw new Error(`Signed in, but account details could not be loaded: ${requestErrorMessage(e)} Reload the page.`);});}catch(e){setMessage(requestErrorMessage(e));}finally{setBusy(false);}}
 async function submitRecovery(){setBusy(true);setMessage('');try{await api('/auth/recovery',{method:'POST',body:JSON.stringify({username,code,new_password:newPassword,device_name:'Web browser recovery'})});setCode('');setPassword('');setNewPassword('');await completeLogin(true).catch(e=>{throw new Error(`Account recovered and credentials changed. Account details could not be loaded: ${requestErrorMessage(e)} Reload the page; the recovery code was consumed.`);});}catch(e){setMessage(requestErrorMessage(e));}finally{setBusy(false);}}
 return <main className="login"><div className="login-intro"><p>Junk Collector</p><h1>Your collection,<br/>with its story intact.</h1></div><form onSubmit={event=>{event.preventDefault();void (recovering?submitRecovery():submitPassword());}}><h2>{recovering?'Recover your account':'Open your collection'}</h2><p>{recovering?'Enter a recovery code to set a new password. This signs out other sessions and apps and replaces your recovery codes. Passkeys keep working.':features&&!features.administration?'This address is for browsing and playback. Use the private management address for setup and changes.':null}</p>{defaultUsername?<input type="hidden" autoComplete="username" value={defaultUsername}/>:<label>Username<input required autoComplete="username" value={enteredUsername} onChange={e=>setEnteredUsername(e.target.value)}/></label>} {recovering?<><label>Recovery code<input required autoComplete="off" value={code} onChange={e=>setCode(e.target.value)}/></label><label>New password<input required minLength={12} type="password" autoComplete="new-password" value={newPassword} onChange={e=>setNewPassword(e.target.value)}/></label></>:<label>Password<input required type="password" autoComplete="current-password" value={password} onChange={e=>setPassword(e.target.value)}/></label>}{message&&<p role="alert" className="error">{message}</p>}<button className="primary" disabled={busy}>{busy?'Working…':recovering?'Use recovery code':'Sign in'}</button>{!recovering&&features?.passkeys&&<button type="button" disabled={busy||!username} onClick={async()=>{setBusy(true);setMessage('');try{await usePasskey(username);await completeLogin().catch(e=>{throw new Error(`Signed in, but account details could not be loaded: ${requestErrorMessage(e)} Reload the page.`);});}catch(e){setMessage(requestErrorMessage(e));}finally{setBusy(false);}}}>Sign in with a passkey</button>}<button type="button" disabled={busy} onClick={()=>{setRecovering(value=>!value);setMessage('');setPassword('');setCode('');setNewPassword('');}}>{recovering?'Back to sign in':'Use a recovery code'}</button>{recovering&&<details><summary>Need help recovering your account?</summary><p>Use a registered passkey, or ask the server operator to stop the server, run <code>accounts</code>, then <code>recover-account --username NAME</code>. Run <code>paths</code> to see storage folders; if the configuration is damaged, add <code>--state PATH</code> pointing at the existing account-storage folder. This also removes passkeys. Do not create a new server profile.</p></details>}</form></main>;
}

function Detail({listEditing,onAddToList,item,onTracksChanged,onPurge,refresh,curation,accessManagement,onMetadata,onPreparation,onOpenAnalysis,onEdit,onAttach,onAttachDocument,onReimport,onRemove,onRestore,onManageAccess,onOpenHistory,onClose,onSessionExpired}: {item:Item;onTracksChanged:(item:Item)=>void;onPurge:()=>void;listEditing:boolean;onAddToList:(source?:string,track?:number,audio?:boolean)=>void;refresh:number;curation:boolean;accessManagement:boolean;onMetadata:()=>void;onPreparation:()=>void;onOpenAnalysis:(sourceId?:string,operation?:'structure'|'accuraterip'|'files')=>void;onEdit:()=>void;onAttach:()=>void;onAttachDocument:()=>void;onReimport:()=>void;onRemove:()=>void;onRestore:()=>void;onManageAccess:()=>void;onOpenHistory:()=>void;onClose:()=>void;onSessionExpired:()=>void}){
 const [evidence,setEvidence]=useState<{id:string;kind:string;outcome:string}[]>([]);const [error,setError]=useState('');const [loading,setLoading]=useState(true);const [retry,setRetry]=useState(0);
 useEffect(()=>{const controller=new AbortController();setEvidence([]);setError('');setLoading(true);api<typeof evidence>(`/items/${item.id}/evidence`,{signal:controller.signal}).then(value=>{if(!controller.signal.aborted)setEvidence(value);}).catch(e=>{if(controller.signal.aborted)return;if(isApiRequestError(e)&&e.code==='unauthenticated')onSessionExpired();else setError(requestErrorMessage(e));}).finally(()=>{if(!controller.signal.aborted)setLoading(false);});return()=>controller.abort();},[item.id,item.revision,refresh,retry]);
 const [queueNotice,setQueueNotice]=useState('');
 const presentation=item.presentation;const music=item.domain.module==='org.junk.music';
 const managementActions=<>{curation&&!item.deleted?<><button onClick={onEdit}>Edit / attach files</button><button onClick={onMetadata}>Review metadata</button>{item.supports_listening&&<><button onClick={onPreparation}>Prepare music</button>{!!item.accuraterip?.length&&<button onClick={()=>onOpenAnalysis()}>Check audio with AccurateRip</button>}</>}<button onClick={onAttach}>Attach original files</button>{item.captures.length>0&&<button onClick={onReimport}>Replace original files</button>}</>:accessManagement&&!item.deleted&&<button onClick={onManageAccess}>Manage collection access</button>}{listEditing&&!item.deleted&&item.domain.module!=='org.junk.music'&&<button onClick={()=>onAddToList()}>Add entry to list</button>}{curation&&<div className="item-lifecycle">{item.deleted?(item.merged_into?<a href={`/?filter=all&collection=${item.collection_id}&item=${item.merged_into}`}>Merged into album →</a>:<><button onClick={onRestore}>Restore entry</button><button onClick={onPurge}>Delete permanently</button></>):<button onClick={onRemove}>Remove item</button>}</div>}</>;
 return <aside className={music?'detail music-detail':'detail'} aria-label={`${item.title} details`}><button className="close" onClick={onClose} aria-label="Close details">×</button>{music?<header className="album-entry-heading"><Artwork item={item} retryable/><div><h2>{item.title}</h2>{item.subtitle&&<p>{item.subtitle}</p>}</div></header>:item.domain.module==='org.junk.games'?<GameHeading item={item}/>:<><Artwork item={item} large/><h2>{item.title}</h2><p>{item.subtitle}</p></>}<AlbumPlaybackStatus item={item} detail/>{item.deleted&&!item.merged_into&&<p className="notice">This entry is removed. Restore it to download or play its files.</p>}{music&&!item.deleted?(curation||accessManagement)&&<ActionMenu label="Album management">{managementActions}</ActionMenu>:managementActions}{!item.deleted&&<MusicTracks key={item.id} item={item} onPrepared={onTracksChanged} onAddToList={listEditing?(source,track)=>onAddToList(source,track,true):undefined} canPrepare={false} onOpenAnalysis={curation?onOpenAnalysis:undefined} onOpenHistory={onOpenHistory} onSessionExpired={onSessionExpired}/>}{!item.deleted&&<DocumentAttachments item={item} onEdit={curation?onAttachDocument:undefined} onSessionExpired={onSessionExpired}/>}<details className="entry-inspection" open={!music||undefined}><summary>{music?'Album details & files':'Entry details'}</summary><dl><dt>Physical copies</dt><dd>{item.specimens.length}</dd><dt>Original imports</dt><dd>{item.captures.length}</dd><dt>Identification</dt><dd>{presentationLabel(item.identity)}</dd></dl>{presentation&&<section aria-label="Additional details"><h3>{item.domain.module==='org.junk.music'?'Album details':item.domain.module==='org.junk.games'?'Game details':'Additional details'}</h3>{presentation.available&&presentation.fields.map(field=><p key={field.label}><strong>{field.label}:</strong> {field.value}</p>)}{presentation.badges.map(badge=><span className={`identity ${badge.tone}`} key={badge.label}>{badge.label}</span>)}{presentation.limitations.map(value=><p className="muted" key={value}>{value}</p>)}{!presentation.available&&<details><summary>Technical details</summary>{presentation.fields.map(field=><p key={field.label}>{field.label}: {field.value}</p>)}</details>}{!presentation.available&&presentation.values.map(value=><details key={value.label}><summary>Technical details: {value.label}</summary><pre>{JSON.stringify(value.value,null,2)}</pre></details>)}</section>}{item.purchase_orders?.length?<section aria-label="Accepted purchases"><h3>Purchases &amp; preorders</h3>{item.purchase_orders.map(order=><p key={order.id}><strong>{order.title}</strong>: {order.status.replaceAll('_',' ')} · {order.retailer} · {order.platform} {order.edition}{order.intentional_duplicate?" · Intentional duplicate":""}</p>)}</section>:null}<h3>Checks</h3>{loading?<p role="status">Loading checks…</p>:error?<div role="alert" className="error">Checks could not be loaded. {error}<button onClick={()=>setRetry(v=>v+1)}>Retry checks</button></div>:!evidence.length?<p className="muted">No checks recorded.</p>:evidence.map(e=><p className="evidence" key={e.id}><span>{presentationLabel(e.kind,'Check')}</span><strong>{e.outcome}</strong></p>)}<h3>Stored files</h3>{queueNotice&&<p role="status">{queueNotice}</p>}{item.captures.flatMap(c=>c.representations).flatMap(r=>r.files.map((f,i)=>{const url=`/api/v1/items/${item.id}/representations/${r.id}/${f.index}`;return <div className="stored-file" key={`${r.id}/${f.index}`}>{item.deleted?<span>{f.name}</span>:<a href={url} download={f.name}>{f.name}</a>}<small>{(f.bytes/1048576).toFixed(1)} MiB · {r.role==='preservation_master'?'Original':r.role==='lossless_derivative'?'Lossless copy':'Lossy copy'}</small>{!item.deleted&&r.role==='preservation_master'&&audioMediaType(f.name)&&<button onClick={()=>{const count=addMusicTracks([{itemId:item.id,collectionId:item.collection_id,album:item.title,title:f.name,position:i+1,representationId:r.id,fileIndex:f.index,mediaType:audioMediaType(f.name)!,artwork:item.primary_artwork||undefined,original:true}]);setQueueNotice(count?'Added file to your queue.':'Your queue is full. Remove tracks to add more.');}}>Add file to queue</button>}</div>;}))}</details></aside>;
}

initializeAppearance();
createRoot(document.getElementById('root')!).render(<App/>);
