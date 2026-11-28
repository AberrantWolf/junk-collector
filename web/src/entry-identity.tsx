import React from './runtime';
import type {EntryTabProps} from './entry-tab';
import LazyManagement from './lazy-management';

// The entry page's Identity tab. Owned by chunk E2.
export default function EntryIdentity({entry,type,partProps,userId,editor,onChanged,onSessionExpired}:EntryTabProps){
 const {Identity}=type.components;
 return (Identity?<Identity {...partProps}/>:<><p className="muted">{type.identifiedBy}</p><LazyManagement key={entry.id} name="curation" part="IdentityReview" props={{userId,item:entry,onChanged,onSessionExpired}}/><section className="identity-details" aria-labelledby="entry-details-heading"><h3 id="entry-details-heading">Details</h3>{editor('details')}</section></>);
}
