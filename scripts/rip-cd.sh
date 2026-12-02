#!/usr/bin/env bash
# Preserve a raw redumper CD or DVD package without generating playback copies.
set -euo pipefail
# Bash reads a script while running it, so editing or updating this file during
# a long rip could make the running copy execute mismatched pieces. The braces
# make bash read the whole script before starting; `exit` stops it reading on.
{

SECONDS=0

use_color() {
    local fd=$1
    [[ -n ${NO_COLOR:-} ]] && return 1
    [[ -n ${FORCE_COLOR:-} ]] && return 0
    [[ ${TERM:-} != dumb && -t $fd ]]
}

# Print formatted text with an ANSI SGR sequence when the target stream supports color.
cecho() {
    local fd=$1 sgr=$2
    shift 2
    if use_color "$fd"; then
        printf '\033[%sm%s\033[0m\n' "$sgr" "$*" >&"$fd"
    else
        printf '%s\n' "$*" >&"$fd"
    fi
}

format_duration() {
    local total=$1
    if (( total < 60 )); then
        printf '%ds' "$total"
    elif (( total < 3600 )); then
        printf '%dm %02ds' "$((total / 60))" "$((total % 60))"
    else
        printf '%dh %02dm %02ds' "$((total / 3600))" "$(((total % 3600) / 60))" "$((total % 60))"
    fi
}

usage() {
    cat <<'EOF'
Usage: rip-cd.sh DESTINATION [DRIVE] NAME
       rip-cd.sh DESTINATION [DRIVE] --auto

NAME comes last so you can recall the previous command and change only the name.
Detects CD and DVD discs automatically from redumper's drive profile.

NAME creates DESTINATION/NAME without a metadata lookup.
Example: rip-cd.sh /Volumes/Archive/incoming disk7 "Album - Disc 1"

--auto captures into a unique generated folder:
  - CDs start as cd-<timestamp>-<suffix>, then use a catalog number only when
    MusicBrainz returns one exact release, matching disc and usable number.
    Naming waits at most 15 seconds after capture, never retries, and otherwise
    keeps the generated name. Multi-disc releases include a Disc N suffix;
    collisions keep the generated name.
  - DVDs are saved as dvd-<timestamp>-<suffix> (CD MusicBrainz lookup is skipped).
Example: rip-cd.sh /Volumes/Archive/incoming disk7 --auto

DRIVE is optional; redumper otherwise selects the first drive with a disc.
The selected drive is reused explicitly for subsequent stages.
On Linux use /dev/sgN; on macOS use diskN (see diskutil list).
Environment:
  REDUMPER=/path/to/redumper
  RETRIES=100 (default)
  SPEED=<multiplier> (optional drive read speed, e.g. 8)
  MAC_DISK_WAIT=30 (default seconds to wait for macOS disk reappearance)
  NO_COLOR=1 / FORCE_COLOR=1 (override ANSI color detection)

Automatic CD lookup uses Python 3 and collector-cd-identity from PATH or this
repo's target/release directory. Build once:
  cargo build --release --locked -p collector-cd-identity
COLLECTOR_CD_IDENTITY=/path/to/collector-cd-identity overrides that executable.
Missing naming tools keep the generated folder; ripping still works.

Capture stages:
  - CD:  dump, then dump::extra. Keeps SCRAM, STATE, SUBCODE, TOC and all
         sidecars/logs. Does not generate BIN/CUE, skeletons or FLAC.
  - DVD: dump, then dvdkey (CSS key extraction/recovery). Keeps disc.iso,
         disc.log and all redumper sidecars for Collector's Video collection.

Never refines. If the dump reports SCSI/C2 (CD) or SCSI/EDC (DVD) errors, the
final banner flags the disc and prints a manual redumper refine command.
CD Q-subchannel errors are not flagged; see disc.log.

After successful capture and naming, ejects the selected drive using diskutil on
macOS and redumper on other platforms. macOS hides the disk while redumper holds
it, so subsequent stages and eject wait up to MAC_DISK_WAIT seconds.
Failed captures leave the disc inserted; empty folders are cleaned up, while
partial captures are kept for recovery. Eject failures are reported separately.
Completion means the commands finished and required files exist, not that the
disc is error-free or catalog-verified. Review disc.log and verify in Collector.
EOF
}

die() {
    cecho 2 '1;31' "❌ Error: $*"
    exit 1
}

if [[ ${1:-} == --help || ${1:-} == -h ]]; then
    usage
    exit 0
fi
if (( $# < 2 || $# > 3 )); then
    usage >&2
    exit 2
fi

automatic=0
destination=$1
drive=
(( $# == 3 )) && drive=$2
name=${!#}
if [[ $name == --auto ]]; then
    automatic=1
fi
redumper=${REDUMPER:-redumper}
retries=${RETRIES:-100}
speed=${SPEED:-}
mac_disk_wait=${MAC_DISK_WAIT:-30}
# The argument order changed (NAME used to come first). These checks turn an
# old-style command into a clear error instead of folders in the wrong place.
order_hint='Arguments are DESTINATION [DRIVE] NAME (or --auto last); see --help.'
case "$name" in
    ''|.|..|*/*|*$'\n'*|*$'\r'*) die "NAME must be a single nonempty folder name. $order_hint" ;;
esac
# A forgotten NAME would otherwise rip from the first drive into a folder
# named after the drive.
if (( $# == 2 )) && [[ $name =~ ^(/dev/.+|r?disk[0-9]+)$ ]]; then
    die "NAME looks like a drive: $name. Put NAME (or --auto) after DRIVE. $order_hint"
fi
[[ -n $destination ]] || die 'DESTINATION must not be empty.'
[[ $destination == -* ]] && die "DESTINATION must not start with '-'. $order_hint"
if [[ -n $drive && ! $drive =~ ^(/dev/.+|r?disk[0-9]+)$ ]]; then
    die "DRIVE must be diskN on macOS or /dev/... on Linux, not: $drive. $order_hint"
fi
[[ $retries =~ ^[0-9]+$ ]] || die 'RETRIES must be a nonnegative integer.'
if [[ -n $speed && ! $speed =~ ^[0-9]+(\.[0-9]+)?$ ]]; then
    die 'SPEED must be a positive number.'
fi
[[ $mac_disk_wait =~ ^[0-9]+$ ]] || die 'MAC_DISK_WAIT must be a nonnegative integer.'
command -v "$redumper" >/dev/null 2>&1 || die "redumper executable not found: $redumper"

# Prefix relative paths so names starting with '-' cannot become mkdir options.
case "$destination" in /*) ;; *) destination="./$destination" ;; esac
mkdir -p "$destination"
destination=$(cd "$destination" && pwd -P)
if (( automatic )); then
    output=$(mktemp -d "$destination/cd-$(date -u +%Y%m%dT%H%M%SZ)-XXXXXXXX")
    # Match normal mkdir permissions so a shared inbox can read automatic dumps.
    chmod "$(printf '%03o' "$((0777 & ~$(umask)))")" "$output"
else
    output="$destination/$name"
    mkdir "$output" || die "Cannot create a fresh folder: $output"
fi

divider='════════════════════════════════════════════════════════════'

report_failure() {
    result=$?
    if (( result != 0 )); then
        local elapsed
        elapsed=$(format_duration "$SECONDS")
        printf '\n' >&2
        cecho 2 '1;31' "$divider"
        cecho 2 '1;31' "❌ RIP FAILED at ${stage:-setup} (exit $result)"
        cecho 2 '1;31' "$divider"
        if [[ -n ${output:-} && -d $output ]] && rmdir "$output" 2>/dev/null; then
            printf '  Folder:   removed empty folder (%s)\n' "$output" >&2
        else
            printf 'Capture workflow stopped at %s; files retained at: %s\n' "${stage:-setup}" "$output" >&2
            printf 'Earlier stages may have completed. Review disc.log before recovery/refinement.\n' >&2
        fi
        printf '  Elapsed:  %s\n' "$elapsed" >&2
        printf '  Drive:    disc left inserted\n' >&2
    fi
}
trap report_failure EXIT

is_darwin=0
[[ $(uname -s) == Darwin ]] && is_darwin=1

# Map a macOS drive argument (disk7, /dev/disk7, /dev/rdisk7) to the whole-disk
# name diskutil understands. Prints nothing when it is not a whole disk.
mac_whole_disk() {
    local name=${1#/dev/}
    name=${name#r}
    [[ $name =~ ^disk[0-9]+$ ]] && printf '%s' "$name"
}

# While redumper holds a drive, macOS removes its /dev/diskN node, and only
# recreates it about a second after redumper exits. Commands that run sooner
# (diskutil eject, the next redumper stage) fail with "could not find disk".
# Wait up to MAC_DISK_WAIT seconds (default 30) for the node to come back.
wait_for_mac_disk() {
    local disk=$1 waited=0 limit=$mac_disk_wait
    until diskutil info "/dev/$disk" >/dev/null 2>&1; do
        (( waited >= limit * 2 )) && return 1
        sleep 0.5
        (( ++waited ))
    done
}

options=("--image-path=$output" --image-name=disc "--retries=$retries")
if [[ -n $speed ]]; then
    options+=("--speed=$speed")
fi
if [[ -n $drive ]]; then
    options+=("--drive=$drive")
fi

# Stage 1: primary dump. Separate commands avoid the aggregate `disc` command's
# split/hash/info stages and its automatic refine. Keep every generated sidecar.
stage=dump
printf '\n'
cecho 1 '1;36' "▶ Running redumper $stage → $output"
"$redumper" "$stage" "${options[@]}"

if [[ -z $drive ]]; then
    # Reopening a drive can fail during autodetection after acquisition
    # (observed on macOS). Reuse the actual device from this fresh dump log;
    # never let a later stage silently choose a different inserted disc.
    drive=$(awk '/^drive information/ { in_drive = 1; next }
        in_drive && /^[[:space:]]*$/ { in_drive = 0 }
        in_drive && $1 == "path:" { print $2; exit }' "$output/disc.log")
    [[ -n $drive ]] || die 'Cannot determine the selected drive from disc.log; supply DRIVE explicitly for recovery.'
    options+=("--drive=$drive")
    printf 'Reusing selected drive: %s\n' "$drive"
fi

# Detect media type from redumper's logged MMC profile, falling back to the
# produced files for logs without a profile line.
disc_profile=''
if [[ -r "$output/disc.log" ]]; then
    disc_profile=$(awk '/^drive information/ { in_drive = 1; next }
        in_drive && /^[[:space:]]*$/ { in_drive = 0 }
        in_drive && $1 == "profile:" {
            sub(/^[[:space:]]*profile:[[:space:]]*/, "")
            sub(/[[:space:]]*$/, "")
            print
            exit
        }' "$output/disc.log")
fi

case "$disc_profile" in
    DVD*) disc_kind=dvd; disc_label=DVD ;;
    CD*|DDCD*) disc_kind=cd; disc_label=CD ;;
    '')
        if [[ -e "$output/disc.iso" && ! -e "$output/disc.toc" ]]; then
            disc_kind=dvd; disc_label=DVD
        elif [[ -e "$output/disc.toc" || -e "$output/disc.scram" ]]; then
            disc_kind=cd; disc_label=CD
        else
            disc_kind=unknown; disc_label=UNKNOWN
        fi
        ;;
    *)
        die "Unsupported disc profile: $disc_profile (only CD and DVD are supported)."
        ;;
esac

if [[ $disc_kind == unknown ]]; then
    die 'Cannot determine whether the dumped disc is a CD or DVD from disc.log or output files.'
fi

if [[ -n $disc_profile ]]; then
    printf 'Detected media: %s (%s)\n' "$disc_label" "$disc_profile"
else
    printf 'Detected media: %s\n' "$disc_label"
fi

# Stage 2: media-specific follow-up.
dvdkey_failed=0
dvd_css=0
if [[ $disc_kind == cd ]]; then
    stage=dump::extra
    if (( is_darwin )) && mac_disk=$(mac_whole_disk "$drive"); then
        wait_for_mac_disk "$mac_disk" ||
            die "Drive $drive did not reappear after the previous stage; supply DRIVE explicitly for recovery."
    fi
    printf '\n'
    cecho 1 '1;36' "▶ Running redumper $stage → $output"
    "$redumper" "$stage" "${options[@]}"
else
    stage=dvdkey
    if (( is_darwin )) && mac_disk=$(mac_whole_disk "$drive"); then
        wait_for_mac_disk "$mac_disk" ||
            die "Drive $drive did not reappear after the previous stage; supply DRIVE explicitly for recovery."
    fi
    printf '\n'
    cecho 1 '1;36' "▶ Running redumper $stage → $output"
    if ! "$redumper" "$stage" "${options[@]}"; then
        dvdkey_failed=1
        cecho 2 '1;33' "⚠️  redumper dvdkey failed; disc.iso was already captured and is retained."
    fi
fi

# Otherwise a failure here would be reported as stopping at the last stage.
stage='required-file check'
if [[ $disc_kind == cd ]]; then
    for extension in scram state subcode toc log; do
        [[ -s "$output/disc.$extension" ]] || die "Missing or empty required output: disc.$extension"
    done
else
    for extension in iso log; do
        [[ -s "$output/disc.$extension" ]] || die "Missing or empty required output: disc.$extension"
    done
    if grep -Eq 'protection: CSS/CPPM|protection system type: CSS/CPPM' "$output/disc.log"; then
        dvd_css=1
    fi
fi

# Never refine here. Refining a damaged disc can take hours and can leave the
# drive reading slowly until it is reconnected, so cleaning the disc or refining
# by hand is the owner's call.
# CD logs report "SCSI: N samples" and "C2: N samples" (Q is ignored).
# DVD logs report "SCSI: N" (and optionally "EDC: N" on raw dumps).
if [[ $disc_kind == cd ]]; then
    read_errors=$(awk '
        /^media errors:[[:space:]]*$/ { summaries++; in_summary = 1; next }
        in_summary && /^[[:space:]]*$/ { in_summary = 0 }
        in_summary && ($1 == "SCSI:" || $1 == "C2:") {
            if (NF != 3 || $2 !~ /^[0-9]+$/ || $3 != "samples") invalid = 1
            if ($1 == "SCSI:") { scsi++; scsi_count = $2 + 0 }
            else { c2++; c2_count = $2 + 0 }
        }
        END {
            if (summaries != 1 || scsi != 1 || c2 != 1 || invalid) print "unknown"
            else print scsi_count, c2_count
        }' "$output/disc.log")
else
    read_errors=$(awk '
        /^media errors:[[:space:]]*$/ { summaries++; in_summary = 1; next }
        in_summary && /^[[:space:]]*$/ { in_summary = 0 }
        in_summary && ($1 == "SCSI:" || $1 == "EDC:") {
            if (NF != 2 || $2 !~ /^[0-9]+$/) invalid = 1
            if ($1 == "SCSI:") { scsi++; scsi_count = $2 + 0 }
            else { edc++; edc_count = $2 + 0 }
        }
        END {
            if (summaries != 1 || scsi != 1 || edc > 1 || invalid) print "unknown"
            else print scsi_count, (edc ? edc_count : 0)
        }' "$output/disc.log")
fi

if (( automatic )); then
    if [[ $disc_kind == cd ]]; then
        script_directory=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
        identity_binary=${COLLECTOR_CD_IDENTITY:-collector-cd-identity}
        if [[ -z ${COLLECTOR_CD_IDENTITY:-} ]] && ! command -v "$identity_binary" >/dev/null 2>&1; then
            identity_binary="$script_directory/../target/release/collector-cd-identity"
        fi
        if command -v python3 >/dev/null 2>&1 && command -v "$identity_binary" >/dev/null 2>&1; then
            stage=naming
            if named_output=$(python3 -B "$script_directory/name_cd_capture.py" "$output" "$identity_binary"); then
                output=$named_output
            else
                printf '\nAutomatic naming stopped; capture retained at: %s\n' "$output" >&2
            fi
        elif ! command -v python3 >/dev/null 2>&1; then
            printf '\nPython 3 is unavailable; keeping generated folder. See --help.\n' >&2
        else
            printf '\nIdentity executable unavailable: %s; keeping generated folder. See --help.\n' "$identity_binary" >&2
        fi
    else
        stage=naming
        base_name=$(basename -- "$output")
        if [[ $base_name == cd-* ]]; then
            dvd_output="${output%/*}/dvd-${base_name#cd-}"
            if [[ ! -e $dvd_output ]] && mv -n -- "$output" "$dvd_output" 2>/dev/null && [[ -d $dvd_output && ! -e $output ]]; then
                output=$dvd_output
            fi
        fi
        printf '\nDVD detected; skipping CD MusicBrainz naming.\n'
    fi
fi

if [[ $disc_kind == cd ]]; then
    printf '\nRaw capture saved to: %s\nReview disc.log for unresolved read errors. Import the entire folder into Collector using disc.toc as the analysis anchor.\n' "$output"
else
    printf '\nDVD capture saved to: %s\nReview disc.log for read errors or CSS keys. Import the entire folder (disc.iso and sidecars) into a Video collection in Collector.\n' "$output"
fi

# Eject only the pinned drive, after every capture stage and required-file check.
eject_ok=0
eject_note=''
printf '\n'
cecho 1 '1;36' "▶ Ejecting drive: $drive"
if (( is_darwin )); then
    # diskutil uses the block device even when redumper was given its raw alias.
    if eject_drive=$(mac_whole_disk "$drive"); then
        if ! wait_for_mac_disk "$eject_drive"; then
            eject_note="failed (/dev/$eject_drive did not reappear — eject manually)"
            printf 'Capture saved, but /dev/%s did not reappear after redumper finished; eject it manually.\n' "$eject_drive" >&2
        else
            # The reappeared disc is auto-mounted right away; an eject that
            # lands mid-mount can be refused as busy, so try a few times.
            for attempt in 1 2 3; do
                if eject_output=$(diskutil eject "/dev/$eject_drive" 2>&1); then
                    eject_status=0
                    break
                else
                    eject_status=$?
                fi
                (( attempt < 3 )) && sleep 2
            done
            if (( eject_status == 0 )); then
                eject_ok=1
                eject_note="ejected $drive"
                printf '%s\nEject command completed for %s.\n' "$eject_output" "$drive"
            else
                eject_note="failed (diskutil exit $eject_status — eject $drive manually)"
                printf '%s\nCapture saved, but diskutil eject failed for %s (exit %s).\n' "$eject_output" "$drive" "$eject_status" >&2
            fi
        fi
    else
        eject_note="failed (cannot map macOS drive $drive — eject manually)"
        printf 'Capture saved, but cannot map macOS drive %s to a whole disk for eject.\n' "$drive" >&2
    fi
# Do not pass image options: eject must not open/append the preserved capture log.
# Some redumper versions return zero even when the SCSI eject command fails.
elif eject_output=$("$redumper" eject "--drive=$drive" 2>&1); then
    case "$eject_output" in
        *'failed to eject'*)
            eject_note="failed (drive refused eject — eject $drive manually)"
            printf '%s\nCapture saved, but the drive could not eject the disc.\n' "$eject_output" >&2
            ;;
        *)
            eject_ok=1
            eject_note="ejected $drive"
            printf '%s\nEject command completed for %s.\n' "$eject_output" "$drive"
            ;;
    esac
else
    eject_status=$?
    eject_note="failed (exit $eject_status — eject $drive manually)"
    printf '%s\nCapture saved, but eject failed for %s (exit %s).\n' "$eject_output" "$drive" "$eject_status" >&2
fi

# Print the final status banner last so it is unmistakable at a glance.
elapsed=$(format_duration "$SECONDS")
media_label=$disc_label
if [[ -n $disc_profile ]]; then
    media_label="$media_label ($disc_profile)"
fi

if [[ $read_errors == unknown ]]; then
    printf '\n' >&2
    cecho 2 '1;33' "$divider"
    if [[ $disc_kind == cd ]]; then
        cecho 2 '1;33' "⚠️  CHECK THIS DISC — could not read the SCSI/C2 error summary in disc.log"
    else
        cecho 2 '1;33' "⚠️  CHECK THIS DISC — could not read the SCSI error summary in disc.log"
    fi
    cecho 2 '1;33' "$divider"
    printf '  Disc:     %s\n' "$media_label" >&2
    printf '  Folder:   %s\n' "$output" >&2
    printf '  Eject:    %s\n' "$eject_note" >&2
    printf '  Elapsed:  %s\n' "$elapsed" >&2
    printf 'Review %s/disc.log before trusting this capture.\n' "$output" >&2
elif [[ $read_errors != '0 0' ]]; then
    read -r err_primary err_secondary <<<"$read_errors"
    printf '\n' >&2
    cecho 2 '1;33' "$divider"
    if [[ $disc_kind == cd ]]; then
        cecho 2 '1;33' "⚠️  CHECK THIS DISC — the dump reported $err_primary SCSI and $err_secondary C2 error samples (not refined)"
    elif (( err_secondary > 0 )); then
        cecho 2 '1;33' "⚠️  CHECK THIS DISC — the dump reported $err_primary SCSI and $err_secondary EDC errors (not refined)"
    else
        cecho 2 '1;33' "⚠️  CHECK THIS DISC — the dump reported $err_primary SCSI errors (not refined)"
    fi
    cecho 2 '1;33' "$divider"
    printf '  Disc:     %s\n' "$media_label" >&2
    printf '  Folder:   %s\n' "$output" >&2
    printf '  Eject:    %s\n' "$eject_note" >&2
    printf '  Elapsed:  %s\n' "$elapsed" >&2
    printf 'Clean the disc and rip it again into a new folder, or refine this capture by hand:\n' >&2
    printf '  %q refine --image-path=%q --image-name=disc --retries=%s --drive=%q\n' "$redumper" "$output" "$retries" "$drive" >&2
elif (( dvdkey_failed || ! eject_ok )); then
    printf '\n' >&2
    cecho 2 '1;33' "$divider"
    cecho 2 '1;33' "⚠️  $disc_label RIP SAVED WITH WARNINGS — check details below"
    cecho 2 '1;33' "$divider"
    printf '  Disc:     %s\n' "$media_label" >&2
    printf '  Folder:   %s\n' "$output" >&2
    if [[ $disc_kind == cd ]]; then
        printf '  Errors:   0 SCSI, 0 C2\n' >&2
    else
        printf '  Errors:   0 SCSI\n' >&2
        if (( dvd_css )); then
            printf '  CSS:      CSS/CPPM detected\n' >&2
        fi
    fi
    printf '  Eject:    %s\n' "$eject_note" >&2
    printf '  Elapsed:  %s\n' "$elapsed" >&2
    if (( dvdkey_failed )); then
        printf '  DVD keys: dvdkey failed; recover CSS keys from the ISO offline with:\n' >&2
        printf '            %q dvdisokey --image-path=%q --image-name=disc\n' "$redumper" "$output" >&2
    fi
else
    printf '\n'
    cecho 1 '1;32' "$divider"
    cecho 1 '1;32' "✅ CLEAN $disc_label RIP — safe to swap in the next disc"
    cecho 1 '1;32' "$divider"
    printf '  Disc:     %s\n' "$media_label"
    printf '  Folder:   %s\n' "$output"
    if [[ $disc_kind == cd ]]; then
        printf '  Errors:   0 SCSI, 0 C2 (The dump reported no SCSI/C2 errors.)\n'
    else
        printf '  Errors:   0 SCSI\n'
        if (( dvd_css )); then
            printf '  CSS:      CSS/CPPM detected (keys logged in disc.log)\n'
        fi
    fi
    printf '  Eject:    %s\n' "$eject_note"
    printf '  Elapsed:  %s\n' "$elapsed"
fi
exit 0
}
