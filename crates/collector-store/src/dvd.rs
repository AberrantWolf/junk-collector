//! Bounded libdvdread/lsdvd adapter. The worker owns validation and publication.
use crate::*;
use collector_app::ProcessingPort;
use collector_app::{DvdChapter, DvdInspection, DvdReadMap, DvdSource, DvdTitle, DvdTrack};
use std::io::{Read, Write};
use std::process::Command;

pub(crate) struct MediaView {
    pub(crate) _view: tempfile::TempDir,
    pub(crate) path: PathBuf,
}

impl collector_app::DvdMediaView for MediaView {
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[derive(Deserialize)]
struct Disc {
    #[serde(rename = "track", default)]
    tracks: Vec<Track>,
}
#[derive(Deserialize)]
struct Track {
    ix: u16,
    length: f64,
    vts: u16,
    ttn: u16,
    angles: Option<u8>,
    #[serde(rename = "chapter", default)]
    chapters: Vec<Chapter>,
    #[serde(rename = "audio", default)]
    audio: Vec<Audio>,
    #[serde(rename = "subp", default)]
    subtitles: Vec<Audio>,
}
#[derive(Deserialize)]
struct Chapter {
    ix: u16,
    length: f64,
    startcell: u16,
}
#[derive(Deserialize)]
struct Audio {
    ix: u16,
    langcode: Option<String>,
    format: Option<String>,
    channels: Option<u8>,
}
fn track(value: Audio) -> DvdTrack {
    DvdTrack {
        number: value.ix,
        language: value
            .langcode
            .filter(|code| code != "xx" && code.len() == 2),
        format: value.format,
        channels: value.channels,
    }
}

pub(crate) fn parse_disc(mut xml: &[u8]) -> Result<DvdInspection> {
    // Older lsdvd versions leave libdvdread's startup diagnostics on stdout.
    while xml.starts_with(b"libdvdread:") || xml.starts_with(b"\n") {
        let Some(end) = xml.iter().position(|&byte| byte == b'\n') else {
            break;
        };
        xml = &xml[end + 1..];
    }
    let disc: Disc = quick_xml::de::from_reader(xml)
        .map_err(|_| Error::Invalid("DVD reader returned an invalid title table".into()))?;
    Ok(inspection(disc))
}

fn inspection(disc: Disc) -> DvdInspection {
    DvdInspection {
        inspection_error: None,
        reader_unavailable: false,
        reader: "lsdvd/libdvdread".into(),
        titles: disc
            .tracks
            .into_iter()
            .map(|value| DvdTitle {
                number: value.ix,
                seconds: value.length,
                angles: value.angles,
                title_set: value.vts,
                title_in_set: value.ttn,
                chapters: value
                    .chapters
                    .into_iter()
                    .map(|chapter| DvdChapter {
                        number: chapter.ix,
                        seconds: chapter.length,
                        first_cell: chapter.startcell,
                    })
                    .collect(),
                audio: value.audio.into_iter().map(track).collect(),
                subtitles: value.subtitles.into_iter().map(track).collect(),
            })
            .collect(),
        capture_maps: vec![],
    }
}

pub(crate) fn inspect(
    store: &Store,
    collection: CollectionId,
    source: PackageScope,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<DvdInspection> {
    let inventory = store.package_inventory(collection, source)?;
    let names: Vec<_> = inventory
        .files
        .iter()
        .map(|file| file.display_name.clone())
        .collect();
    let input = collector_app::dvd_source(&names)
        .ok_or_else(|| Error::Invalid("Choose one ISO or DVD folder".into()))?;
    let temporary = store.processing_spool(&format!("dvd.{}.", TransactionId::new()))?;
    let mut maps = Vec::new();
    let image_bytes = match &input {
        DvdSource::Image(index) => Some(inventory.files[*index].bytes.0),
        _ => None,
    };
    // Give the native reader controlled relative names. Folder inspections
    // need only control files. Archive paths and original bytes stay intact.
    let reader_path = match &input {
        DvdSource::Image(_) => "image.iso",
        DvdSource::Directory(_) => "VIDEO_TS",
    };
    let mut buffer = vec![0u8; 1024 * 1024];
    for (index, file) in inventory.files.iter().enumerate() {
        checkpoint()?;
        let name = file.display_name.as_str();
        let is_map = name.to_ascii_lowercase().ends_with(".map");
        let staged_name = match &input {
            DvdSource::Image(selected) if index == *selected => Some(reader_path.to_owned()),
            DvdSource::Directory(dir) => name.rsplit_once('/').and_then(|(parent, basename)| {
                let basename = basename.to_ascii_uppercase();
                (parent == dir && (basename.ends_with(".IFO") || basename.ends_with(".BUP")))
                    .then(|| format!("{reader_path}/{basename}"))
            }),
            _ => None,
        };
        if staged_name.is_none() && !is_map {
            continue;
        }
        let mut reader = store.package_file(collection, source, file.id)?;
        if is_map {
            if file.bytes.0 <= 1024 * 1024 {
                let mut bytes = Vec::new();
                reader
                    .take(1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(storage)?;
                if let Some(map) = junk_libs_dvd::read_map(&bytes, index, image_bytes) {
                    maps.push(DvdReadMap {
                        file_index: map.file_index,
                        reported_finished_bytes: map.reported_finished_bytes,
                        reported_unreadable_bytes: map.reported_unreadable_bytes,
                        reported_unresolved_bytes: map.reported_unresolved_bytes,
                        covers_image: map.covers_image,
                    });
                }
            }
            continue;
        }
        let path = temporary.path().join(staged_name.ok_or(Error::Conflict)?);
        fs::create_dir_all(path.parent().ok_or(Error::Conflict)?).map_err(storage)?;
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(storage)?;
        let mut copied = 0u64;
        loop {
            checkpoint()?;
            let length = reader.read(&mut buffer).map_err(storage)?;
            if length == 0 {
                break;
            }
            copied = copied.checked_add(length as u64).ok_or(Error::Conflict)?;
            if copied > file.bytes.0 {
                return Err(Error::Conflict);
            }
            writer.write_all(&buffer[..length]).map_err(storage)?;
        }
        if copied != file.bytes.0 {
            return Err(Error::Conflict);
        }
    }
    let mut cancelled = None;
    let result = junk_libs_process::run(
        Command::new("lsdvd").current_dir(temporary.path()).args([
            "-Ox",
            "-a",
            "-c",
            "-s",
            "-n",
            "-v",
            reader_path,
        ]),
        std::time::Duration::from_secs(120),
        1024 * 1024,
        16 * 1024,
        &mut || {
            checkpoint().map_err(|error| {
                cancelled = Some(error);
                std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "DVD inspection interrupted",
                )
            })
        },
    );
    if let Some(error) = cancelled {
        return Err(error);
    }
    let limitation = |message: &str, reader_unavailable| DvdInspection {
        inspection_error: Some(message.into()),
        reader_unavailable,
        reader: "lsdvd/libdvdread".into(),
        titles: vec![],
        capture_maps: maps.clone(),
    };
    let mut result = match result {
        Ok(output) if output.status.success() => match parse_disc(&output.stdout) {
            Ok(result) if !result.titles.is_empty() => result,
            // lsdvd 0.21 can exit successfully with empty XML on macOS.
            _ if output.stdout.iter().all(u8::is_ascii_whitespace) => {
                let alternate = junk_libs_process::run(
                    Command::new("lsdvd").current_dir(temporary.path()).args([
                        "-Oj",
                        "-a",
                        "-c",
                        "-s",
                        "-n",
                        "-v",
                        reader_path,
                    ]),
                    std::time::Duration::from_secs(120),
                    1024 * 1024,
                    16 * 1024,
                    &mut || {
                        checkpoint()
                            .map_err(|_| std::io::Error::other("DVD inspection interrupted"))
                    },
                );
                checkpoint()?;
                alternate
                    .ok()
                    .filter(|value| value.status.success())
                    .and_then(|value| serde_json::from_slice::<Disc>(&value.stdout).ok())
                    .map(inspection)
                    .filter(|value| !value.titles.is_empty())
                    .unwrap_or_else(|| {
                        limitation("The DVD reader did not return a usable title table.", false)
                    })
            }
            _ => {
                return Ok(limitation(
                    "The DVD reader did not return a usable title table.",
                    false,
                ));
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(limitation(
                "DVD inspection needs lsdvd on the server.",
                true,
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
            return Ok(limitation("DVD structure inspection timed out.", false));
        }
        _ => {
            return Ok(limitation(
                "The DVD reader could not read this control structure.",
                false,
            ));
        }
    };
    result.capture_maps = maps;
    if let Ok(version) = junk_libs_process::run(
        Command::new("lsdvd").arg("-V"),
        std::time::Duration::from_secs(5),
        4096,
        4096,
        &mut || Ok(()),
    ) {
        let version = String::from_utf8_lossy(&version.stdout);
        result.reader = version
            .lines()
            .next()
            .unwrap_or("lsdvd/libdvdread")
            .chars()
            .filter(|value| !value.is_control())
            .take(200)
            .collect();
    }
    checkpoint()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lsdvd_control_table_preserves_title_chapter_and_language_coordinates() {
        let output=br#"libdvdread: Encrypted DVD support unavailable.
libdvdread: Library startup message.
<?xml version="1.0"?><lsdvd><track><ix>2</ix><length>24.0</length><vts>3</vts><ttn>1</ttn><angles>1</angles><audio><ix>2</ix><langcode>ja</langcode><format>ac3</format><channels>2</channels></audio><chapter><ix>1</ix><length>9.0</length><startcell>1</startcell></chapter><chapter><ix>2</ix><length>15.0</length><startcell>4</startcell></chapter></track></lsdvd>"#;
        let result = parse_disc(output).unwrap();
        let title = &result.titles[0];
        assert_eq!(
            (title.number, title.title_set, title.title_in_set),
            (2, 3, 1)
        );
        assert_eq!(title.chapters[1].first_cell, 4);
        assert_eq!(title.audio[0].language.as_deref(), Some("ja"));
        assert_eq!(title.audio[0].number, 2);
        assert_eq!(title.chapters.iter().map(|c| c.seconds).sum::<f64>(), 24.0);
        assert!(parse_disc(b"<lsdvd><track>").is_err());
    }
}
