//! Authorization and source coordinates for capture playback.
use crate::*;
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub struct VideoSource {
    pub capture: CaptureId,
    pub representation: RepresentationId,
}

#[derive(Clone)]
pub struct DvdAccess {
    pub collection: CollectionId,
    pub source: VideoSource,
    pub revision: Revision,
    pub files: Vec<(usize, String)>,
    pub image: bool,
}

/// A read-only path lease for a native DVD reader. The adapter owns its lifetime.
pub trait DvdMediaView: Send {
    fn path(&self) -> &std::path::Path;
}

#[derive(Clone, Serialize, utoipa::ToSchema)]
pub struct DvdPlaybackCatalog {
    pub revision: Revision,
    pub titles: Vec<DvdTitle>,
    pub selections: Vec<DvdSavedSelection>,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct DvdStreamTrack {
    pub id: u16,
    pub language: Option<String>,
    pub codec: String,
    pub channels: Option<u8>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DvdStreamTracks {
    pub audio: Vec<DvdStreamTrack>,
    pub subtitles: Vec<DvdStreamTrack>,
}

#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveDvdSelection {
    pub expected_revision: Revision,
    pub label: String,
    pub range: DvdRange,
    pub audio: Option<u16>,
    pub subtitle: Option<u16>,
}

impl DvdPlaybackCatalog {
    pub fn validate_range(&self, range: DvdRange, offset_ms: u32) -> Result<()> {
        let title = self
            .titles
            .iter()
            .find(|title| title.number == range.title)
            .ok_or_else(|| Error::Invalid("Choose a DVD title from the list.".into()))?;
        let chapter = title
            .chapters
            .iter()
            .find(|chapter| chapter.number == range.first)
            .ok_or_else(|| Error::Invalid("Choose a start chapter from the list.".into()))?;
        let selected = title
            .chapters
            .iter()
            .filter(|chapter| (range.first..=range.last).contains(&chapter.number));
        let expected = range.first..=range.last;
        if range.first == 0
            || range.first > range.last
            || !selected.clone().map(|chapter| chapter.number).eq(expected)
            || selected
                .into_iter()
                .any(|chapter| !chapter.seconds.is_finite() || chapter.seconds <= 0.0)
            || range.angle == 0
            || range.angle > title.angles.unwrap_or(1).max(1)
            || f64::from(offset_ms) >= chapter.seconds * 1000.0
        {
            return Err(Error::Invalid(
                "Choose a valid chapter range, position and angle.".into(),
            ));
        }
        Ok(())
    }
}

impl DvdStreamTracks {
    pub fn validate(&self, audio: Option<u16>, subtitle: Option<u16>) -> Result<()> {
        if audio.is_some_and(|id| !self.audio.iter().any(|track| track.id == id))
            || subtitle.is_some_and(|id| !self.subtitles.iter().any(|track| track.id == id))
        {
            return Err(Error::Invalid(
                "The selected track is unavailable in this range.".into(),
            ));
        }
        Ok(())
    }
}

fn dvd_member(name: &str) -> bool {
    if matches!(name, "VIDEO_TS.IFO" | "VIDEO_TS.BUP" | "VIDEO_TS.VOB") {
        return true;
    }
    let bytes = name.as_bytes();
    bytes.len() == 12
        && bytes.starts_with(b"VTS_")
        && bytes[4..6].iter().all(u8::is_ascii_digit)
        && bytes[6] == b'_'
        && bytes[7].is_ascii_digit()
        && matches!(&bytes[8..], b".IFO" | b".BUP" | b".VOB")
}

impl CollectionService {
    pub fn dvd_access(&self, actor: &Principal, source: VideoSource) -> Result<DvdAccess> {
        let capture = self.reader.capture(source.capture)?;
        let role = self.capture_read_role(actor, &capture, true)?;
        if !self.is_video_collection(capture.collection_id)? {
            return Err(Error::NotFound);
        }
        let rep = capture
            .representations
            .iter()
            .find(|r| r.id == source.representation)
            .ok_or(Error::NotFound)?;
        let names = rep
            .files
            .iter()
            .map(|file| PackageFileName::new(file.name.clone()))
            .collect::<Result<Vec<_>>>()?;
        let input = dvd_source(&names)
            .ok_or_else(|| Error::Invalid("Choose a DVD image or VIDEO_TS folder".into()))?;
        let image = matches!(input, DvdSource::Image(_));
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        for (index, name) in names.iter().enumerate() {
            let basename = match &input {
                DvdSource::Image(selected) if index == *selected => "disc.iso".into(),
                DvdSource::Directory(dir) => {
                    let Some((parent, basename)) = name.as_str().rsplit_once('/') else {
                        continue;
                    };
                    let basename = basename.to_ascii_uppercase();
                    if parent != dir || !dvd_member(&basename) {
                        continue;
                    }
                    basename
                }
                _ => continue,
            };
            if !seen.insert(basename.clone()) {
                return Err(Error::Invalid("DVD file names collide".into()));
            }
            if role == Role::Viewer && rep.files[index].visibility != Visibility::Shared {
                return Err(Error::Forbidden);
            }
            files.push((index, basename));
        }
        Ok(DvdAccess {
            collection: capture.collection_id,
            source,
            revision: capture.revision,
            files,
            image,
        })
    }

    pub fn dvd_playback_catalog(
        &self,
        actor: &Principal,
        source: VideoSource,
    ) -> Result<DvdPlaybackCatalog> {
        let access = self.dvd_access(actor, source)?;
        let scope = PackageScope::Representation(source.representation);
        let source_fingerprint = self.processing.recorded_source(access.collection, scope)?;
        let result = self
            .processing
            .observations(&ProcessingQuery {
                collection_id: access.collection,
                source: scope,
                source_fingerprint: source_fingerprint.clone(),
                operation: Some(OperationId::new(collector_modules::video::INSPECT)?),
                after: None,
                limit: 1,
            })?
            .items
            .into_iter()
            .next()
            .filter(|record| record.source_fingerprint == source_fingerprint);
        let Some(result) = result else {
            return Err(Error::Unavailable(
                "Inspect this DVD in Imports before choosing a title.".into(),
            ));
        };
        let inspection: DvdInspection = serde_json::from_str(result.typed_result.payload.get())
            .map_err(|_| {
                Error::Unavailable("The recorded DVD inspection cannot be read.".into())
            })?;
        if inspection.titles.is_empty() {
            return Err(Error::Unavailable(
                inspection
                    .inspection_error
                    .unwrap_or_else(|| "No DVD titles were found.".into()),
            ));
        }
        let capture = self.reader.capture(source.capture)?;
        if capture.revision != access.revision {
            return Err(Error::Conflict);
        }
        let selections = capture
            .dvd_selections
            .into_iter()
            .filter(|selection| selection.representation == source.representation)
            .collect();
        Ok(DvdPlaybackCatalog {
            revision: access.revision,
            titles: inspection.titles,
            selections,
        })
    }

    pub fn save_dvd_selection(
        &self,
        actor: &Principal,
        source: VideoSource,
        command: SaveDvdSelection,
        context: &CommandContext,
        probe: impl FnOnce(&DvdAccess, DvdRange) -> Result<DvdStreamTracks>,
    ) -> Result<Capture> {
        let access = self.dvd_access(actor, source)?;
        self.content_write_eligibility(actor, access.collection)?;
        let request = (source.capture, source.representation, command.clone());
        self.execute_command(
            actor,
            context,
            "video.selection.save",
            &request,
            |effects| {
                let catalog = self.dvd_playback_catalog(actor, source)?;
                if catalog.revision != command.expected_revision
                    || access.revision != catalog.revision
                {
                    return Err(Error::Conflict);
                }
                let mut capture = self.reader.capture(source.capture)?;
                let selection = DvdSavedSelection {
                    id: DvdSelectionId::new(),
                    representation: source.representation,
                    label: command.label.trim().to_owned(),
                    range: command.range,
                    audio: command.audio,
                    subtitle: command.subtitle,
                };
                capture.dvd_selections.push(selection);
                capture.validate()?;
                catalog.validate_range(command.range, 0)?;
                let tracks = probe(&access, command.range)?;
                tracks.validate(command.audio, command.subtitle)?;
                effects.save_capture(capture, command.expected_revision)
            },
        )
    }

    pub fn dvd_media_view(&self, access: &DvdAccess) -> Result<Box<dyn DvdMediaView>> {
        self.processing.dvd_media_view(access)
    }

    pub fn saved_video(
        &self,
        actor: &Principal,
        source: VideoSource,
        index: usize,
    ) -> Result<MediaResource> {
        let capture = self.reader.capture(source.capture)?;
        self.capture_read_role(actor, &capture, true)?;
        if !self.is_video_collection(capture.collection_id)? {
            return Err(Error::NotFound);
        }
        let file = capture
            .representations
            .iter()
            .find(|rep| rep.id == source.representation)
            .and_then(|rep| rep.files.get(index))
            .ok_or(Error::NotFound)?;
        let name = file.name.to_ascii_lowercase();
        let media_type = if name.ends_with(".mp4") {
            "video/mp4"
        } else if name.ends_with(".webm") {
            "video/webm"
        } else {
            return Err(Error::Invalid(
                "Choose an MP4 or WebM playable copy.".into(),
            ));
        };
        let mut resource =
            self.capture_file(actor, source.capture, source.representation, index)?;
        resource.media_type = media_type.into();
        Ok(resource)
    }
}
