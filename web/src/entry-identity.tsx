import React from './runtime';
import type {EntryTabProps} from './entry-tab';
import LazyManagement from './lazy-management';

// The entry page's Identity tab. Owned by chunk E2. The problem strip above
// the tabs lists what the entry needs, so the body does not repeat it. For
// types whose entries combine into one (`albumGroups`), album grouping sits
// after name, match and cover, since the server suggests grouping from
// matching albums.
export default function EntryIdentity({entry,type,partProps,userId,editor,onChanged,onOpenEntry,onSessionExpired}:EntryTabProps){
 const {Identity}=type.components;
 return (Identity?<Identity {...partProps}/>:<><p className="muted">{type.identifiedBy}</p><LazyManagement key={entry.id} name="curation" part="IdentityReview" props={{userId,item:entry,onChanged,onSessionExpired}}/>{type.albumGroups&&<LazyManagement key={`${entry.id}/grouping`} name="curation" part="EntryGrouping" props={{userId,item:entry,onChanged,onOpenEntry,onSessionExpired}}/>}<section className="identity-details" aria-labelledby="entry-details-heading"><h3 id="entry-details-heading">Details</h3>{editor('details')}</section></>);
}
