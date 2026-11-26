import React,{collectionType,type EntryPartProps} from './runtime';
import type {components} from './generated/api';
import ActionMenu from './action-menu';
import DocumentAttachments from './document-attachments';
import {Artwork,ImportProgress,EntryFacts,EntryStoredFiles} from './entry-parts';
import type {EntryTab} from './entry-tab';

// One Library row, and the side pane for the selected entry. Owned by chunk
// L1, which replaces the pane with rows that expand in place. The row's
// status column and notice come from the type (type-row-parts.tsx, L2).

type Item=components['schemas']['PresentedItem'];
type LibraryRow=components['schemas']['LibraryEntry'];
type CollectionType=components['schemas']['ModuleDescriptor'];

export function LibraryRowView({item,collectionTypes,selected,expanded,onSelect,onOpenFiles}:{item:LibraryRow;collectionTypes:CollectionType[];selected:boolean;expanded:boolean;onSelect:()=>void;onOpenFiles?:()=>void}){
 const descriptor=collectionTypes.find(value=>value.id===item.module);const type=collectionType(item.module);const {RowStatus,RowNotice}=type.components;return <div className="collection-entry"><button className={`collection-row ${selected?'selected':''}`} data-item-id={item.id} aria-expanded={expanded} onClick={onSelect}><Artwork item={item}/><span className="row-text"><strong>{item.title}</strong><span>{type.rowFacts(item).join(' · ')||'No edition details'}</span><small>{descriptor?.collection_type_label||`Unavailable type · ${item.module}`}{item.wishlist?' · Wishlist':''}</small>{item.import_in_progress?<ImportProgress/>:RowNotice&&<RowNotice row={item}/>}</span></button>{item.summary_state!=='ready'?<span className="audio-check-status">{item.summary_state==='retrying'?'Summary unavailable · retrying…':'Updating summary…'}</span>:RowStatus?<RowStatus row={item} onOpen={onOpenFiles}/>:<span className={`identity ${item.identity}`}>{item.identity==='tentative'?'Suggested match':item.identity==='unidentified'?'Unidentified':item.identity==='confirmed'?'Confirmed':'Selected match'}</span>}</div>;
}

// The Library side pane, for listening. "Open" leads to the entry's page,
// where all editing happens. Its menu is the entry page's menu. The Library
// owner is expected to replace this pane with rows that expand in place.
export function Detail({item,curation,menu,refresh,onTracksChanged,onAddPartToList,onOpen,onActivity,onClose,onSessionExpired}:{item:Item;curation:boolean;menu:React.ReactNode[];refresh:number;onTracksChanged:(item:Item)=>void;onAddPartToList:(source?:string,track?:number)=>void;onOpen:(tab:EntryTab)=>void;onActivity:()=>void;onClose:()=>void;onSessionExpired:()=>void}){
 const type=collectionType(item.domain.module);const {Overview,HeaderActions,Problems}=type.components;
 const facts=type.components.facts?.(item)??[item.subtitle].filter(Boolean);
 const noun=type.nouns.entry.one;const Noun=`${noun[0].toUpperCase()}${noun.slice(1)}`;
 const partProps:EntryPartProps={item,canEdit:curation&&item.content_permissions.can_edit&&!item.deleted,onAddToList:curation&&item.effective_permissions.can_curate&&!item.deleted?onAddPartToList:undefined,onOpenFiles:()=>onOpen('files'),onOpenActivity:onActivity,onChanged:onTracksChanged,onSessionExpired,editor:()=>null};
 return <aside className="detail music-detail" aria-label={`${item.title} details`}><button className="close" onClick={onClose} aria-label="Close details">×</button><header className="album-entry-heading"><Artwork item={item} retryable/><div><h2>{item.title}</h2>{facts.length>0&&<p className="muted">{facts.join(' · ')}</p>}<button type="button" className="primary entry-open" onClick={()=>onOpen('overview')}>Open</button></div></header><div className="detail-actions">{HeaderActions&&<HeaderActions {...partProps}/>}{menu.length>0&&<ActionMenu label={`${item.title} actions`}>{menu}</ActionMenu>}</div>{Problems&&<Problems item={item}/>}{item.deleted&&!item.merged_into&&<p className="notice">This entry is removed. Restore it to download or play its files.</p>}{!item.deleted&&Overview&&<Overview {...partProps}/>}{!item.deleted&&<DocumentAttachments item={item} onEdit={partProps.canEdit?()=>onOpen('attachments'):undefined} onSessionExpired={onSessionExpired}/>}<details className="entry-inspection"><summary>{`${Noun} details & files`}</summary><EntryFacts item={item} heading={`${Noun} details`}/><EntryStoredFiles item={item} refresh={refresh} onSessionExpired={onSessionExpired}/></details></aside>;
}
