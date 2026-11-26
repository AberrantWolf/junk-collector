import type React from 'react';

// The Review queue bar on an entry page opened from Review: "N of M",
// Previous and "Done, next". Owned by the Review chunk, which fills it in.
// Until then it shows nothing, so the entry page offers only "‹ Review".
// `onOpenEntry` keeps the next entry inside the queue (`from=review`); the
// Review list's own settings for "N of M" are not in the address yet (R3).
export type ReviewQueueBarProps={itemId:string;collection:string;onOpenEntry:(item:string)=>void;onSessionExpired:()=>void};
export default function ReviewQueueBar(_props:ReviewQueueBarProps):React.ReactNode{return null;}
