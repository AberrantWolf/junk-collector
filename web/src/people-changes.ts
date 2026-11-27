// Rules for changing who has access to a collection (Settings → This
// collection → People), kept apart from the form so they can be tested.
// Owned by chunk S2.

export type Role='viewer'|'curator'|'owner';
const rank:Record<Role,number>={viewer:0,curator:1,owner:2};

// What changing your own access takes away, said before it is saved.
// `next` null means removing your access. Undefined when nothing is lost.
export function ownAccessLoss(current:Role,next:Role|null):string|undefined{
 if(next===null)return 'You will no longer see this collection unless an Owner gives you access again.';
 if(rank[next]>=rank[current])return undefined;
 const lost=[
  ...(next==='viewer'?['add or edit entries']:[]),
  ...(current==='owner'?['manage who has access, its import defaults and its name']:[]),
 ];
 return `You will no longer ${lost.join(', or ')}. Only an Owner can give that back.`;
}

// After changing your own access, whether you may still use People. When
// not, the list must not be read again (the server would refuse) and the
// page moves on once the collection's permissions are read again.
export function stillManages(next:Role|null):boolean{return next==='owner';}

// Whether you are the collection's only Owner, so the server would refuse
// to let you step down. Only known when every row is loaded.
export function onlyOwner(rows:{user_id:string;role:string}[],me:string|undefined,complete:boolean):boolean{
 if(!complete||!me)return false;
 const owners=rows.filter(row=>row.role==='owner');
 return owners.length===1&&owners[0].user_id===me;
}
