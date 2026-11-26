//! Native DVD title reads and browser-compatible fragmented MP4.
use crate::LiveEncoder;
use collector_app::{DvdStreamTrack, DvdStreamTracks};
use collector_core::{DvdRange, Error, Result};
use serde::Deserialize;
use std::{collections::HashSet, path::Path, process::Stdio, time::Duration};

fn input_args(range: DvdRange) -> [String; 18] {
    [
        "-f".into(),
        "dvdvideo".into(),
        "-title".into(),
        range.title.to_string(),
        "-chapter_start".into(),
        range.first.to_string(),
        "-chapter_end".into(),
        range.last.to_string(),
        "-angle".into(),
        range.angle.to_string(),
        "-trim".into(),
        "0".into(),
        "-probesize".into(),
        "1048576".into(),
        "-analyzeduration".into(),
        "1000000".into(),
        "-protocol_whitelist".into(),
        "file,pipe".into(),
    ]
}

#[derive(Deserialize)]
struct Probe {
    streams: Vec<ProbeStream>,
}
#[derive(Deserialize)]
struct ProbeStream {
    codec_type: String,
    codec_name: Option<String>,
    id: Option<String>,
    channels: Option<u8>,
    tags: Option<ProbeTags>,
}
#[derive(Deserialize)]
struct ProbeTags {
    language: Option<String>,
}

pub fn probe_dvd(
    program: &Path,
    source: &Path,
    range: DvdRange,
    checkpoint: &mut dyn FnMut() -> std::io::Result<()>,
) -> Result<DvdStreamTracks> {
    let output = junk_libs_process::run(
        std::process::Command::new(program)
            .env_clear()
            .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
            .args(["-v", "error"])
            .args(input_args(range))
            .args([
                "-show_entries",
                "stream=codec_type,codec_name,id,channels:stream_tags=language",
                "-of",
                "json",
                "-i",
            ])
            .arg(source),
        Duration::from_secs(10),
        256 * 1024,
        16 * 1024,
        checkpoint,
    )
    .map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::Unavailable(
                "DVD playback needs an FFmpeg build with dvdvideo on the server.".into(),
            )
        } else {
            Error::Unavailable("The DVD decoder could not inspect this title.".into())
        }
    })?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        let message = if reason.contains("Unknown input format") {
            "This server's FFmpeg build does not include the DVD decoder."
        } else {
            "The DVD decoder could not open this title and chapter range."
        };
        return Err(Error::Unavailable(message.into()));
    }
    let probe: Probe = serde_json::from_slice(&output.stdout).map_err(|_| {
        Error::Unavailable("The DVD decoder returned an invalid track list.".into())
    })?;
    if !probe
        .streams
        .iter()
        .any(|stream| stream.codec_type == "video")
    {
        return Err(Error::Unavailable(
            "This DVD selection has no readable video stream.".into(),
        ));
    }
    let mut result = DvdStreamTracks {
        audio: vec![],
        subtitles: vec![],
    };
    let mut ids = HashSet::new();
    for stream in probe.streams {
        let target = match (stream.codec_type.as_str(), stream.codec_name.as_deref()) {
            ("audio", Some("ac3" | "mp1" | "mp2" | "pcm_dvd" | "dts")) => &mut result.audio,
            ("subtitle", Some("dvd_subtitle")) => &mut result.subtitles,
            _ => continue,
        };
        let Some(id) = stream
            .id
            .as_deref()
            .and_then(|id| id.strip_prefix("0x"))
            .and_then(|id| u16::from_str_radix(id, 16).ok())
        else {
            continue;
        };
        if !ids.insert(id) {
            return Err(Error::Unavailable(
                "The DVD contains ambiguous stream IDs in this range.".into(),
            ));
        }
        target.push(DvdStreamTrack {
            id,
            language: stream
                .tags
                .and_then(|tags| tags.language)
                .filter(|lang| lang != "und"),
            codec: stream.codec_name.expect("matched codec"),
            channels: stream.channels,
        });
    }
    Ok(result)
}

pub struct DvdEncode {
    pub range: DvdRange,
    pub audio: Option<u16>,
    pub subtitle: Option<u16>,
    pub offset_ms: u32,
    pub preview_ms: Option<u16>,
}

pub fn stream_dvd(program: &Path, source: &Path, choice: DvdEncode) -> Result<LiveEncoder> {
    let mut command = tokio::process::Command::new(program);
    #[cfg(unix)]
    command.process_group(0);
    command
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)));
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-xerror",
        "-abort_on",
        "empty_output_stream",
        "-max_alloc",
        "67108864",
        "-filter_threads",
        "1",
        "-filter_complex_threads",
        "1",
        "-threads",
        "1",
    ]);
    command.args(input_args(choice.range)).arg("-i").arg(source);
    if choice.offset_ms > 0 {
        // Decode up to the offset within the selected chapter. Native DVD
        // time search can land in a different cell on authored discs.
        command.args([
            "-ss",
            &format!("{}.{:03}", choice.offset_ms / 1000, choice.offset_ms % 1000),
        ]);
    }
    if let Some(milliseconds) = choice.preview_ms {
        command.args([
            "-t",
            &format!("{}.{:03}", milliseconds / 1000, milliseconds % 1000),
        ]);
    }
    if let Some(id) = choice.subtitle {
        command.args([
            "-filter_complex",
            &format!("[0:v:0]yadif=deint=interlaced[base];[base][0:i:0x{id:x}]overlay,format=yuv420p[picture]"),
            "-map", "[picture]",
        ]);
    } else {
        command.args([
            "-map",
            "0:v:0",
            "-vf",
            "yadif=deint=interlaced,format=yuv420p",
        ]);
    }
    if let Some(id) = choice.audio {
        command.args(["-map", &format!("0:i:0x{id:x}"), "-c:a", "aac", "-ac", "2"]);
    }
    let child = command
        .args([
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-threads",
            "2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-profile:v",
            "baseline",
            "-level:v",
            "3.0",
            "-force_key_frames",
            "expr:gte(t,n_forced*1)",
            "-sc_threshold",
            "0",
            "-maxrate",
            "4M",
            "-bufsize",
            "4M",
            "-movflags",
            "empty_moov+default_base_moof+frag_keyframe",
            "-f",
            "mp4",
            "-flush_packets",
            "1",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| Error::Unavailable("DVD playback needs FFmpeg on the server.".into()))?;
    Ok(LiveEncoder::from_output(child))
}
