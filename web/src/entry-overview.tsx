import React from './runtime';
import type {EntryTabProps} from './entry-tab';
import DocumentAttachments from './document-attachments';
import {EntryFacts} from './entry-parts';

// The entry page's Overview tab. Owned by chunk E1.
export default function EntryOverview({entry,type,partProps,canEdit,onTab,onSessionExpired}:EntryTabProps){
 const {Overview}=type.components;const noun=type.nouns.entry.one;
 return <>{Overview&&!entry.deleted&&<Overview {...partProps}/>}{!entry.deleted&&<DocumentAttachments item={entry} onEdit={canEdit?()=>onTab('attachments'):undefined} onSessionExpired={onSessionExpired}/>}<EntryFacts item={entry} heading={`${noun[0].toUpperCase()}${noun.slice(1)} details`}/></>;
}
