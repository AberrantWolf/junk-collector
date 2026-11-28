import React from './runtime';
import type {Choice} from './runtime';
import type {BrowseLocation} from './browse-navigation';

// The Library's Sort by and Show controls. Owned by chunk L2. The choices
// beyond the common ones come from the selected collection's type. Show is
// about what you own and what plays; what needs fixing is on Review, and a
// row that needs you carries its own mark.
export default function LibraryFilters({sort,filter,search,sortChoices,filterChoices,canCurate,onNavigate}:{sort:string;filter:string;search:string;sortChoices:Choice[];filterChoices:Choice[];canCurate:boolean;onNavigate:(change:Partial<BrowseLocation>,replace?:boolean)=>void}){
 return <div className="browse-options"><label>Sort by<select aria-label="Sort by" value={sort} onChange={e=>onNavigate({sort:e.target.value as BrowseLocation['sort'],item:''})}><option value="title">Title</option><option value="recently_added">Recently added</option>{sortChoices.map(choice=><option key={choice.id} value={choice.id}>{choice.label}</option>)}</select></label><label>Show<select aria-label="Show" value={filter} onChange={e=>onNavigate({filter:e.target.value as BrowseLocation['filter'],item:''})}><option value="all">All entries</option><option value="wishlist">Wishlist</option><option value="files_attached">Files attached</option>{filterChoices.map(choice=><option key={choice.id} value={choice.id}>{choice.label}</option>)}{canCurate&&<option value="removed">Removed entries</option>}</select></label>{(search||filter!=='all')&&<button onClick={()=>onNavigate({search:'',filter:'all',item:''})}>Clear filters</button>}</div>;
}
