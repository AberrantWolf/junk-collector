import React from './runtime';
import type {EntryTabProps} from './entry-tab';
import {EntryStoredFiles} from './entry-parts';

// The entry page's Files tab. Owned by chunk E4.
export default function EntryFiles({entry,type,partProps,editor,analysis,refresh,onSessionExpired}:EntryTabProps){
 const {FilesExtras}=type.components;
 return <>{FilesExtras&&<FilesExtras {...partProps}/>}<section aria-label="Stored files"><EntryStoredFiles item={entry} refresh={refresh} onSessionExpired={onSessionExpired}/></section><section aria-labelledby="entry-add-files"><h3 id="entry-add-files">Add files</h3>{editor('add-files')}</section>{entry.captures.length>0&&<section aria-labelledby="entry-replace"><h3 id="entry-replace">Replace files</h3>{editor('reimport')}</section>}<details className="entry-expert" open={!!analysis||undefined}><summary>Expert checks</summary>{editor('expert')}</details></>;
}
