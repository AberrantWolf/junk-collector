/** Presentation only: never use these labels to decide permissions or actions. */

// The step an import is on, in words that say what is happening (`doing`),
// that it waits its turn (`waiting`) and that it finished (`done`). Keys are
// an import's phases (`staging_inbox` is a copy from a server folder) and the
// kinds of tasks an import runs. `import-step.ts` picks the key from what the server reports.
const steps:Record<string,{doing:string;waiting:string;done:string}>={
 staging:{doing:'Uploading files',waiting:'Waiting to upload files',done:'Files uploaded'},
 staging_inbox:{doing:'Copying files from the server folder',waiting:'Waiting to copy files from the server folder',done:'Files copied from the server folder'},
 analyzing:{doing:'Analyzing files',waiting:'Waiting to analyze files',done:'Files analyzed'},
 publishing:{doing:'Saving originals',waiting:'Waiting to save originals',done:'Originals saved'},
 metadata_resolution:{doing:'Looking up names and covers',waiting:'Waiting to look up names and covers',done:'Names and covers looked up'},
 accuraterip_check:{doing:'Checking CD audio with AccurateRip',waiting:'Waiting to check CD audio with AccurateRip',done:'CD audio checked with AccurateRip'},
 music_derivative:{doing:'Making the extra format',waiting:'Waiting to make the extra format',done:'Extra format made'},
 music_derivative_batch:{doing:'Making the extra format',waiting:'Waiting to make the extra format',done:'Extra format made'},
 game_identification:{doing:'Identifying the game',waiting:'Waiting to identify the game',done:'Game identified'},
 integrity_verification:{doing:'Checking file integrity',waiting:'Waiting to check file integrity',done:'File integrity checked'},
 // The steps an import's detail lists that are not a phase or one task.
 identification:{doing:'Identifying files',waiting:'Waiting to identify files',done:'Files identified'},
 metadata:{doing:'Looking up names',waiting:'Waiting to look up names',done:'Names looked up'},
 artwork:{doing:'Looking up covers',waiting:'Waiting to look up covers',done:'Covers looked up'},
 preparation:{doing:'Making extra formats',waiting:'Waiting to make extra formats',done:'Extra formats made'},
 workflow:{doing:'Importing',waiting:'Waiting to import',done:'Imported'},
};
export function stepLabel(key:string):{doing:string;waiting:string;done:string}|undefined{return steps[key];}

const labels:Record<string,string>={
 game_identification:'Identify game',game_catalog_scan:'Identify existing games',identifying_existing_games:'Getting ready to identify existing games',identifying_game:'Matching game catalogs',waiting_games:'Waiting for game identification',provisional:'Provisional',recognized:'Recognized',unrecognized:'Unrecognized',malformed:'Malformed',unsupported:'Unsupported',ambiguous:'Ambiguous',
 preparing_audio:'Encoding and checking audio',validating_source:'Checking original files',checking_accuraterip:'Checking with AccurateRip',processing_files:'Checking files',rechecking_source:'Rechecking original files',recording_check:'Saving check result',
 waiting_provider:'Waiting for download',waiting_shared_provider:'Waiting for shared download',downloaded:'Downloaded',unchanged:'Unchanged',shared:'Shared download',awaiting_source:'Waiting for original files',staging_inbox:steps.staging_inbox.doing,validating_retained_original:'Checking saved originals',verifying_integrity:'Checking file integrity',metadata_existing:'Look up names and covers again',processing_observation:'File check',processing_occurrence:'Repeated file check',starting:'Starting',preservation:'Save originals',selected:'Selected match',confirmed:'Confirmed match',automatic:'Automatic',manual:'Manual',downloading_provider_response:'Downloading response',parsing_catalog:'Reading catalog',admitting_tracks:'Starting',queued:'Queued',running:'In progress',cancel_requested:'Cancelling',cancelling:'Cancelling',completed:'Completed',cancelled:'Cancelled',failed:'Failed',pending:'Waiting',active:'In progress',needs_input:'Needs you',succeeded:'Completed',skipped:'Skipped',ready:'Ready',excluded:'Excluded',review:'Needs you',preview:'Preview',accepted:'Started',draft:'Draft',ineligible:'Can’t be made',
 staging:steps.staging.doing,analyzing:steps.analyzing.doing,awaiting_review:'Needs you',publishing:steps.publishing.doing,analysis_needed:'Files received · choose Check import',published:steps.publishing.done,preserved:steps.publishing.done,upload_stopped:'Waiting for files',upload_files:'Upload files',settled:'Completed',
 inbox_cleanup:'Remove server folder files',removing_inbox_files:'Removing matching server folder files',checking_inbox_copies:'Comparing server folder files with saved originals',
 accuraterip:'AccurateRip audio check',accuraterip_check:'Check CD audio with AccurateRip',import_staging:'Copy original files',import_analysis:'Analyze files',import_publication:'Save originals',preservation_import:'Import originals',integrity_verification:'Check file integrity',integrity:'File integrity',processing_operation:'Check files',catalog_acquisition:'Import catalog',metadata_resolution:'Look up names and covers',music_derivative:'Make extra format',music_derivative_batch:'Make album extra formats',bulk_library:'Process selected albums',bulk_intake:'Import selected files',intake_admission:'Start imports',
 structure_inspection:'Inspect structure',workflow:'Import',analysis:'Analyze files',publication:'Save originals',metadata:'Look up names',artwork:'Look up covers',preparation:'Make extra formats',identification:'Identify files',
 revision_committed:'Files saved',batch_cancelled:'Cancelled',admitting:'Starting',encoding:'Encoding audio',validating:'Checking files',hashing:'Computing checksums',copying:'Copying files',acquiring:'Looking up data',downloading:'Downloading',finalizing:'Finishing',
 verified:'Verified',incomplete_search:'Inconclusive — search incomplete',mismatched:'Does not match',no_data:'No database data',ambiguous_offsets:'Inconclusive — multiple offsets match',unavailable:'Unavailable',
 unidentified:'Unidentified',tentative:'Suggested match',identified:'Identified',partial_identification:'Partial identification',unique_complete_match:'Complete catalog match',ambiguous_complete_matches:'Multiple complete catalog matches',no_match:'No match',inconclusive:'Inconclusive',
 missing_name:'Missing name',missing_artwork:'Missing cover',album_ambiguity:'Multiple album matches',incomplete_provider_information:'Match is missing details',lookup_failed:'Lookup failed',manual_conflict:'Differs from the name you typed',grouping_proposal:'Possible album grouping',
 disc_layout:'Matches the disc layout',identifier:'Matches the recorded identifier',name:'Text match',preservation_master:'Original files',lossless_derivative:'Lossless extra format',lossy_derivative:'Opus extra format',
};
export function presentationLabel(value:string,fallback='Details unavailable'):string{return labels[value]??fallback;}

// A purchase's status, as the receipt or the person recorded it.
const purchaseStatuses:Record<string,string>={preordered:'Preordered',ordered:'Ordered',purchased:'Purchased',shipped:'Shipped',out_for_delivery:'Out for delivery',delivered:'Delivered',cancelled:'Cancelled',refunded:'Refunded',unknown:'Status unknown'};
export function purchaseStatusLabel(value:string):string{return purchaseStatuses[value]??value.replaceAll('_',' ');}
