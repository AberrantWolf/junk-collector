import type {components} from './generated/api';
// The server sends each reason with its level, words and ways out, worded by
// the collection type. Nothing here names a reason or a type.
export type ReviewReason=components['schemas']['ReviewReason'];
export type ReviewReasonView=components['schemas']['ReviewReasonView'];
export type ReviewAction=components['schemas']['ReviewAction'];
export type ReviewLevel=components['schemas']['ReviewLevel'];
export type ReviewReasonOption=components['schemas']['ReviewReasonOption'];

// Ways out that accept a reason as it is, through accept_review.
export const acceptAction=(reason:ReviewReasonView)=>reason.ways_out.find(way=>way.action==='accept_as_is'||way.action==='keep_files_only');
// Only a plain "Accept as is" may be applied to many entries at once; "Keep
// as files only" is a choice about one entry.
export const plainAccept=(reason:ReviewReasonView)=>reason.ways_out.some(way=>way.action==='accept_as_is');

// Where on the entry's review each way out is done. Layout only: the server
// decides which ways out a reason has.
const sections:Partial<Record<ReviewAction,string>>={choose_match:'fix-match',search:'fix-search',name_it:'fix-name',use_match_name:'fix-name',add_cover:'fix-cover',retry:'fix-search',keep_separate:'fix-group',group_album:'fix-group',number_discs:'fix-import',edit_tracks:'fix-import',choose_main_file:'fix-import',game_catalogs:'fix-game',extra_formats:'fix-formats',open_import:'fix-import'};
export function reasonSection(reason:ReviewReasonView){for(const way of reason.ways_out){const section=sections[way.action];if(section)return section;}return 'fix-import';}
