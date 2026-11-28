import type {components} from './generated/api';
// The server sends each reason with its level, words and ways out, worded by
// the collection type. Nothing here names a reason or a type.
export type ReviewReason=components['schemas']['ReviewReason'];
export type ReviewReasonView=components['schemas']['ReviewReasonView'];
export type ReviewAction=components['schemas']['ReviewAction'];
export type ReviewLevel=components['schemas']['ReviewLevel'];
export type ReviewReasonOption=components['schemas']['ReviewReasonOption'];

// Only a plain "Accept as is" may be applied to many entries at once; "Keep
// as files only" is a choice about one entry.
export const plainAccept=(reason:ReviewReasonView)=>reason.ways_out.some(way=>way.action==='accept_as_is');

// Where on Review's panel each way out is done, for the link on a reason's
// sentence. Layout only: the server decides which ways out a reason has.
// Fixes done in one step (accept, retry, check again, discard) are buttons
// beside the sentence instead (entry-problems.ts).
const sections:Partial<Record<ReviewAction,string>>={choose_match:'fix-match',search:'fix-search',name_it:'fix-name',use_match_name:'fix-name',add_cover:'fix-cover',keep_separate:'fix-group',group_album:'fix-group',number_discs:'fix-import',edit_tracks:'fix-import',choose_main_file:'fix-import',game_catalogs:'fix-game',extra_formats:'fix-formats',open_import:'fix-import'};
export function reasonSection(reason:ReviewReasonView){for(const way of reason.ways_out){const section=sections[way.action];if(section)return section;}return 'fix-import';}
