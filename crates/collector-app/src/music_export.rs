//! Authorized metadata-aware downloads over immutable audio and temporary scratch.
use crate::*;
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Seek, SeekFrom, Write},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

struct ExportReader(Box<dyn ConversionScratch>);
impl Read for ExportReader {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}
impl Seek for ExportReader {
    fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(p)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrackExportMode {
    OriginalBytes,
    RepackFlac,
    RepackOpus,
}

struct PlannedAlbumTrack {
    entry_path: String,
    representation_id: RepresentationId,
    file_index: usize,
    mode: TrackExportMode,
    large_file: bool,
    tags: BTreeMap<String, String>,
}

/// Authorized, pre-validated plan for streaming a whole album as a ZIP archive
/// without writing any temporary archive to disk.
pub struct AlbumZipPlan {
    item_id: ItemId,
    generation: u64,
    revision: Revision,
    title: String,
    subtitle: String,
    primary_artwork: Option<AssetId>,
    cover_entry: Option<(String, String, Vec<u8>)>,
    tracks: Vec<PlannedAlbumTrack>,
    pub download_name: String,
}

fn sanitize_path_segment(value: &str, max_bytes: usize, fallback: &str) -> String {
    let cleaned = value
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '"' | '<' | '>' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .scan(0usize, |bytes, c| {
            *bytes += c.len_utf8();
            Some((*bytes, c))
        })
        .take_while(|(bytes, _)| *bytes <= max_bytes)
        .map(|(_, c)| c)
        .collect::<String>();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn vorbis_key_to_audio_tag(key: &str) -> Option<&'static str> {
    match key {
        "TITLE" => Some("title"),
        "ALBUM" => Some("album"),
        "ARTIST" => Some("artist"),
        "ALBUMARTIST" => Some("album_artist"),
        "TRACKNUMBER" => Some("track_number"),
        "DISCNUMBER" => Some("disc_number"),
        "MUSICBRAINZ_ALBUMID" => Some("musicbrainz_release_id"),
        _ => None,
    }
}

/// Reuse an original FLAC byte-for-byte only when its recorded tags already
/// contain the identifying album fields, agree with the effective planned tags,
/// and there is no cover artwork to embed.
fn original_matches_export(
    audio: Option<&junk_libs_audio::FileAudioInfo>,
    planned_tags: &BTreeMap<String, String>,
    has_cover: bool,
) -> bool {
    if has_cover {
        return false;
    }
    let Some(audio) = audio else {
        return false;
    };
    let non_empty = |key| audio.tag(key).is_some_and(|v| !v.trim().is_empty());
    if !(non_empty("title")
        && non_empty("album")
        && (non_empty("artist") || non_empty("album_artist"))
        && non_empty("track_number"))
    {
        return false;
    }
    planned_tags.iter().all(|(key, expected)| {
        vorbis_key_to_audio_tag(key)
            .and_then(|mapped| audio.tag(mapped))
            .is_some_and(|actual| actual.trim() == expected.trim())
    })
}

fn cover_extension(media_type: &str) -> &'static str {
    match media_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    }
}

fn deduplicate_entry_path(used: &mut BTreeSet<String>, base: &str, ext: &str) -> String {
    let candidate = format!("{base}.{ext}");
    if used.insert(candidate.to_lowercase()) {
        return candidate;
    }
    for n in 2usize.. {
        let next = format!("{base} ({n}).{ext}");
        if used.insert(next.to_lowercase()) {
            return next;
        }
    }
    unreachable!()
}

fn copy_verified_stream(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    expected_digest: &Digest,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    if expected_digest.algorithm != HashAlgorithm::Sha256 {
        return Err(Error::PreparedMediaInvalid);
    }
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        checkpoint()?;
        let n = reader
            .read(&mut buf)
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        writer
            .write_all(&buf[..n])
            .map_err(|e| Error::Unavailable(e.to_string()))?;
    }
    if hex::encode(hasher.finalize()) != expected_digest.hex {
        return Err(Error::PreparedMediaInvalid);
    }
    Ok(())
}

impl CollectionService {
    /// Whether a FLAC download of this entry's tracks gets the album's
    /// names and cover written in. Entries of other types, or whose module
    /// this server can't read, download the plain file.
    pub(crate) fn album_downloads(&self, item: &Item) -> bool {
        item.domain.module.0 == "org.junk.music"
            && self.modules.has_module(&item.domain.module)
            && self.modules.inspect(&item.domain).is_ok()
    }

    /// Server-side eligibility for whole-album ZIP downloads: lists every
    /// conversion profile ready across all tracks of the canonical album
    /// selection for this actor. Never reads file payloads.
    pub(crate) fn available_album_export_profiles(
        &self,
        actor: &Principal,
        item: &Item,
    ) -> Result<Vec<ConversionProfile>> {
        if !self.album_downloads(item) {
            return Ok(Vec::new());
        }
        let targets = match self.resolve_music_targets(actor, item, None, None, true) {
            Ok(targets) if !targets.is_empty() => targets,
            Ok(_)
            | Err(
                Error::Invalid(_)
                | Error::Conflict
                | Error::NotFound
                | Error::Unavailable(_)
                | Error::Forbidden,
            ) => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        let rows = self.music_track_availability_recorded(actor.user_id, item)?;
        let mut track_groups = Vec::with_capacity(targets.len());
        for target in targets {
            let ListTarget::MusicTrack {
                source_representation_id,
                track_position,
                ..
            } = target
            else {
                return Ok(Vec::new());
            };
            let group: Vec<&MusicTrackAvailability> = rows
                .iter()
                .filter(|r| {
                    r.source_representation_id == source_representation_id
                        && r.track_position == track_position
                })
                .collect();
            if group.is_empty() {
                return Ok(Vec::new());
            }
            track_groups.push(group);
        }

        let mut profiles = Vec::new();
        let flac_ready = track_groups.iter().all(|group| {
            group.iter().any(|r| {
                matches!(
                    &r.state,
                    MusicTrackAvailabilityState::Available { media_type, .. }
                        if media_type == "audio/flac"
                ) && (r.profile.is_none() || r.profile == Some(ConversionProfile::Flac))
            })
        });
        if flac_ready {
            profiles.push(ConversionProfile::Flac);
        }

        let mut opus_bitrates = BTreeSet::new();
        for row in &track_groups[0] {
            if let Some(ConversionProfile::Opus { bitrate_kbps }) = row.profile
                && matches!(
                    &row.state,
                    MusicTrackAvailabilityState::Available { media_type, .. }
                        if media_type == "audio/ogg; codecs=opus"
                )
            {
                opus_bitrates.insert(bitrate_kbps);
            }
        }
        for bitrate_kbps in opus_bitrates {
            let ready = track_groups.iter().all(|group| {
                group.iter().any(|r| {
                    r.profile == Some(ConversionProfile::Opus { bitrate_kbps })
                        && matches!(
                            &r.state,
                            MusicTrackAvailabilityState::Available { media_type, .. }
                                if media_type == "audio/ogg; codecs=opus"
                        )
                })
            });
            if ready {
                profiles.push(ConversionProfile::Opus { bitrate_kbps });
            }
        }
        Ok(profiles)
    }

    fn read_export_cover(
        &self,
        actor: &Principal,
        item: &PresentedItem,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let Some(asset) = item.primary_artwork else {
            return Ok(None);
        };
        let mut cover = self.asset_resource(actor, item.collection_id, asset, true, None)?;
        if cover.length > 1024 * 1024 {
            return Err(Error::Invalid("Export cover preview exceeds 1 MiB".into()));
        }
        let mut bytes = Vec::new();
        let mut block = [0; 65536];
        loop {
            checkpoint()?;
            let n = cover
                .reader
                .read(&mut block)
                .map_err(|e| Error::Unavailable(e.to_string()))?;
            if n == 0 {
                break;
            }
            if bytes.len() + n > 1024 * 1024 {
                return Err(Error::Invalid("Export artwork exceeded its bound".into()));
            }
            bytes.extend(&block[..n]);
        }
        if bytes.len() as u64 != cover.length || Digest::sha256(&bytes) != cover.digest {
            return Err(Error::Conflict);
        }
        Ok(Some((cover.media_type, bytes)))
    }

    fn build_track_tags(
        item: &PresentedItem,
        row: &MusicTrackAvailability,
        artist_override: Option<&str>,
        source_audio: Option<&junk_libs_audio::FileAudioInfo>,
        release_id: Option<&str>,
    ) -> BTreeMap<String, String> {
        let mut tags = BTreeMap::new();
        tags.insert("TITLE".into(), row.title.clone());
        tags.insert("ALBUM".into(), item.title.clone());
        let artist = artist_override
            .or_else(|| row.artist.as_deref().filter(|v| !v.trim().is_empty()))
            .or_else(|| source_audio.and_then(|a| a.tag("artist")))
            .unwrap_or(&item.subtitle);
        if !artist.is_empty() {
            tags.insert("ARTIST".into(), artist.into());
        }
        let album_artist = artist_override.unwrap_or(&item.subtitle);
        if !album_artist.is_empty() {
            tags.insert("ALBUMARTIST".into(), album_artist.into());
        }
        if let Some(release_id) = release_id {
            tags.insert("MUSICBRAINZ_ALBUMID".into(), release_id.into());
        }
        tags.insert(
            "TRACKNUMBER".into(),
            row.display_position
                .unwrap_or(row.track_position)
                .to_string(),
        );
        if let Some(disc) = row.disc_position {
            tags.insert("DISCNUMBER".into(), disc.to_string());
        }
        tags
    }

    pub fn export_music_flac(
        &self,
        actor: &Principal,
        item_id: ItemId,
        source: RepresentationId,
        position: u16,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<MediaResource> {
        checkpoint()?;
        let item = self.item_presented(actor, item_id)?;
        let row = self
            .music_track_availability(actor, item_id)?
            .into_iter()
            .find(|r| {
                r.source_representation_id == source
                    && r.track_position == position
                    && r.profile == Some(ConversionProfile::Flac)
            })
            .ok_or(Error::NotFound)?;
        let MusicTrackAvailabilityState::Available {
            representation_id,
            file_index,
            ref media_type,
            ..
        } = row.state
        else {
            return Err(Error::Unavailable(
                "Make a FLAC extra format before downloading an album file".into(),
            ));
        };
        if media_type != "audio/flac" {
            return Err(Error::Invalid("This track is not FLAC".into()));
        }
        let mut original = self.representation(actor, item_id, representation_id, file_index)?;
        // Historical media remains readable without executable module/schema support.
        let core_item = self.reader.item(item_id)?;
        if !self.album_downloads(&core_item) {
            return Ok(original);
        }
        let manual = self
            .processing
            .metadata_authority(item.collection_id, item_id)?;
        let artist_override = manual
            .as_ref()
            .map(|record| crate::music_search::music_search_artist_override(&core_item, record))
            .transpose()?
            .flatten();
        let manifest = self.recorded_file_tracks(item.collection_id, source)?;
        let source_audio = manifest
            .as_ref()
            .and_then(|m| m.tracks.iter().find(|t| t.position == position))
            .map(|t| &t.audio);
        let release_id = self
            .effective_music_release(&core_item)?
            .map(|release| release.release_id);
        let tags = Self::build_track_tags(
            &item,
            &row,
            artist_override.as_deref(),
            source_audio,
            release_id.as_deref(),
        );
        let picture = self.read_export_cover(actor, &item, checkpoint)?;
        let mut scratch = self.processing.conversion_scratch()?;
        let result = junk_libs_pcm::flac::repack(
            original.reader.as_mut(),
            scratch.as_mut(),
            &junk_libs_pcm::flac::ExportMetadata { tags, picture },
            &mut || checkpoint().map_err(std::io::Error::other),
        )
        .map_err(|e| Error::Unavailable(e.to_string()))?;
        checkpoint()?;
        if original.digest.algorithm != HashAlgorithm::Sha256
            || hex::encode(result.input_digest) != original.digest.hex
        {
            return Err(Error::PreparedMediaInvalid);
        }
        // Freeze one accepted metadata/artwork snapshot; a changed grant or item must be retried.
        let current = self.item_presented(actor, item_id)?;
        let current_core = self.reader.item(item_id)?;
        if current_core.lifecycle.generation != core_item.lifecycle.generation {
            return Err(Error::Conflict);
        }
        let _authorized_again =
            self.representation(actor, item_id, representation_id, file_index)?;
        if current.revision != item.revision
            || current.primary_artwork != item.primary_artwork
            || current.title != item.title
            || current.subtitle != item.subtitle
        {
            return Err(Error::Conflict);
        }
        scratch
            .seek(SeekFrom::Start(0))
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        let coordinate = match row.disc_position {
            Some(disc) => format!(
                "{disc:02}-{:02}",
                row.display_position.unwrap_or(row.track_position)
            ),
            None => format!("{:02}", row.display_position.unwrap_or(row.track_position)),
        };
        let name = format!("{} - {} - {}", coordinate, item.title, row.title);
        let safe = name
            .chars()
            .map(|c| {
                if c.is_control()
                    || matches!(c, '/' | '\\' | ':' | '"' | '<' | '>' | '|' | '?' | '*')
                {
                    '_'
                } else {
                    c
                }
            })
            .scan(0usize, |bytes, c| {
                *bytes += c.len_utf8();
                Some((*bytes, c))
            })
            .take_while(|(bytes, _)| *bytes <= 180)
            .map(|(_, c)| c)
            .collect::<String>();
        let safe = format!("{safe}.flac");
        Ok(MediaResource {
            visibility: original.visibility,
            reader: Box::new(ExportReader(scratch)),
            length: result.bytes,
            media_type: "audio/flac".into(),
            digest: Digest {
                algorithm: HashAlgorithm::Sha256,
                hex: hex::encode(result.output_digest),
            },
            download_name: safe,
        })
    }

    /// Pre-validate authorization, album selection, track availability, and cover art
    /// before streaming an album ZIP response. Writes nothing to disk.
    pub fn prepare_music_album_zip(
        &self,
        actor: &Principal,
        item_id: ItemId,
        profile: ConversionProfile,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<AlbumZipPlan> {
        checkpoint()?;
        let item = self.item_presented(actor, item_id)?;
        let core_item = self.reader.item(item_id)?;
        if !self.album_downloads(&core_item) {
            return Err(Error::Invalid(
                "Album downloads are only available for music albums".into(),
            ));
        }
        let targets = self.list_music_targets(actor, &core_item, None, None)?;
        if targets.is_empty() {
            return Err(Error::Unavailable(
                "No album tracks are ready to download".into(),
            ));
        }
        let rows = self.music_track_availability(actor, item_id)?;
        let manual = self
            .processing
            .metadata_authority(item.collection_id, item_id)?;
        let artist_override = manual
            .as_ref()
            .map(|record| crate::music_search::music_search_artist_override(&core_item, record))
            .transpose()?
            .flatten();
        let release_id = self
            .effective_music_release(&core_item)?
            .map(|release| release.release_id);
        let has_cover = item.primary_artwork.is_some();

        let mut manifests: BTreeMap<RepresentationId, Option<FileTrackManifest>> = BTreeMap::new();
        let mut selected = Vec::with_capacity(targets.len());
        let mut distinct_discs = BTreeSet::new();

        for target in targets {
            checkpoint()?;
            let ListTarget::MusicTrack {
                source_representation_id,
                track_position,
                ..
            } = target
            else {
                return Err(Error::Invalid(
                    "Album download requires music tracks".into(),
                ));
            };
            let candidates: Vec<&MusicTrackAvailability> = rows
                .iter()
                .filter(|r| {
                    r.source_representation_id == source_representation_id
                        && r.track_position == track_position
                })
                .collect();

            if let std::collections::btree_map::Entry::Vacant(entry) =
                manifests.entry(source_representation_id)
            {
                entry.insert(
                    self.recorded_file_tracks(item.collection_id, source_representation_id)?,
                );
            }
            let source_audio = manifests
                .get(&source_representation_id)
                .and_then(Option::as_ref)
                .and_then(|m| m.tracks.iter().find(|t| t.position == track_position))
                .map(|t| &t.audio);

            let (chosen, ext, is_original_flac) = match profile {
                ConversionProfile::Flac => {
                    let flac_row = candidates
                        .iter()
                        .copied()
                        .find(|r| {
                            r.profile == Some(ConversionProfile::Flac)
                                && matches!(
                                    &r.state,
                                    MusicTrackAvailabilityState::Available { media_type, .. }
                                        if media_type == "audio/flac"
                                )
                        })
                        .or_else(|| {
                            candidates.iter().copied().find(|r| {
                                r.profile.is_none()
                                    && matches!(
                                        &r.state,
                                        MusicTrackAvailabilityState::Available { media_type, .. }
                                            if media_type == "audio/flac"
                                    )
                            })
                        });
                    let Some(row) = flac_row else {
                        return Err(Error::Unavailable(
                            "Not all tracks have FLAC ready for album download".into(),
                        ));
                    };
                    let is_original = matches!(
                        row.state,
                        MusicTrackAvailabilityState::Available {
                            representation_id, ..
                        } if representation_id == row.source_representation_id
                    );
                    (row, "flac", is_original)
                }
                ConversionProfile::Opus { bitrate_kbps } => {
                    let Some(row) = candidates.iter().copied().find(|r| {
                        r.profile == Some(ConversionProfile::Opus { bitrate_kbps })
                            && matches!(
                                &r.state,
                                MusicTrackAvailabilityState::Available { media_type, .. }
                                    if media_type == "audio/ogg; codecs=opus"
                            )
                    }) else {
                        return Err(Error::Unavailable(format!(
                            "Not all tracks have Opus {bitrate_kbps} kbps ready for album download"
                        )));
                    };
                    (row, "opus", false)
                }
            };

            let MusicTrackAvailabilityState::Available {
                representation_id,
                file_index,
                length,
                ..
            } = chosen.state
            else {
                return Err(Error::Conflict);
            };
            // Verify each track's stored media is authorized and openable before HTTP 200.
            let _check_open = self.representation(actor, item_id, representation_id, file_index)?;
            distinct_discs.insert(chosen.disc_position.unwrap_or(1));
            let tags = Self::build_track_tags(
                &item,
                chosen,
                artist_override.as_deref(),
                source_audio,
                release_id.as_deref(),
            );
            let mode = match profile {
                ConversionProfile::Flac => {
                    if is_original_flac && original_matches_export(source_audio, &tags, has_cover) {
                        TrackExportMode::OriginalBytes
                    } else {
                        TrackExportMode::RepackFlac
                    }
                }
                ConversionProfile::Opus { .. } => TrackExportMode::RepackOpus,
            };
            // Enable ZIP64 entry headers when the repacked track could approach or exceed 4 GiB.
            let large_file = length.0.saturating_add(2 * 1024 * 1024) >= u64::from(u32::MAX);
            selected.push((
                chosen,
                representation_id,
                file_index,
                mode,
                large_file,
                ext,
                tags,
            ));
        }

        let album_dir = sanitize_path_segment(&item.title, 120, "Album");
        let multi_disc = distinct_discs.len() > 1;
        let mut used_paths = BTreeSet::new();

        let cover_entry = match self.read_export_cover(actor, &item, checkpoint)? {
            Some((media_type, bytes)) => {
                let ext = cover_extension(&media_type);
                let path = format!("{album_dir}/cover.{ext}");
                used_paths.insert(path.to_lowercase());
                Some((path, media_type, bytes))
            }
            None => None,
        };

        let mut tracks = Vec::with_capacity(selected.len());
        for (row, representation_id, file_index, mode, large_file, ext, tags) in selected {
            let track_num = row.display_position.unwrap_or(row.track_position);
            let title_part =
                sanitize_path_segment(&row.title, 140, &format!("Track {track_num:02}"));
            let base = if multi_disc {
                let disc = row.disc_position.unwrap_or(1);
                format!("{album_dir}/Disc {disc:02}/{track_num:02} - {title_part}")
            } else {
                format!("{album_dir}/{track_num:02} - {title_part}")
            };
            let entry_path = deduplicate_entry_path(&mut used_paths, &base, ext);
            tracks.push(PlannedAlbumTrack {
                entry_path,
                representation_id,
                file_index,
                mode,
                large_file,
                tags,
            });
        }

        let download_name = match profile {
            ConversionProfile::Flac => format!("{album_dir}.zip"),
            ConversionProfile::Opus { bitrate_kbps } => {
                format!("{album_dir} (Opus {bitrate_kbps}k).zip")
            }
        };

        Ok(AlbumZipPlan {
            item_id,
            generation: core_item.lifecycle.generation,
            revision: item.revision,
            title: item.title,
            subtitle: item.subtitle,
            primary_artwork: item.primary_artwork,
            cover_entry,
            tracks,
            download_name,
        })
    }

    /// Stream an authorized album ZIP directly into `output` with zero disk caching.
    pub fn stream_music_album_zip<W: Write>(
        &self,
        actor: &Principal,
        plan: AlbumZipPlan,
        output: W,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        struct AbortableWriter<W> {
            inner: W,
            aborted: Arc<AtomicBool>,
        }
        impl<W: Write> Write for AbortableWriter<W> {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if self.aborted.load(Ordering::SeqCst) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "album export aborted",
                    ));
                }
                self.inner.write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                if self.aborted.load(Ordering::SeqCst) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "album export aborted",
                    ));
                }
                self.inner.flush()
            }
        }

        let aborted = Arc::new(AtomicBool::new(false));
        let mut zip = ZipWriter::new_stream(AbortableWriter {
            inner: output,
            aborted: aborted.clone(),
        });
        let base_options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .unix_permissions(0o644);

        let write_result = (|| -> Result<()> {
            if let Some((ref cover_path, _, ref bytes)) = plan.cover_entry {
                checkpoint()?;
                zip.start_file(cover_path, base_options)
                    .map_err(|e| Error::Unavailable(e.to_string()))?;
                for chunk in bytes.chunks(65536) {
                    checkpoint()?;
                    zip.write_all(chunk)
                        .map_err(|e| Error::Unavailable(e.to_string()))?;
                }
            }

            let picture = plan
                .cover_entry
                .as_ref()
                .map(|(_, mime, bytes)| (mime.clone(), bytes.clone()));

            for track in &plan.tracks {
                checkpoint()?;
                let mut original = self.representation(
                    actor,
                    plan.item_id,
                    track.representation_id,
                    track.file_index,
                )?;
                let options = base_options.large_file(track.large_file);
                zip.start_file(&track.entry_path, options)
                    .map_err(|e| Error::Unavailable(e.to_string()))?;
                match track.mode {
                    TrackExportMode::OriginalBytes => copy_verified_stream(
                        original.reader.as_mut(),
                        &mut zip,
                        &original.digest,
                        checkpoint,
                    )?,
                    TrackExportMode::RepackFlac => {
                        let result = junk_libs_pcm::flac::repack(
                            original.reader.as_mut(),
                            &mut zip,
                            &junk_libs_pcm::flac::ExportMetadata {
                                tags: track.tags.clone(),
                                picture: picture.clone(),
                            },
                            &mut || checkpoint().map_err(std::io::Error::other),
                        )
                        .map_err(|e| Error::Unavailable(e.to_string()))?;
                        if original.digest.algorithm != HashAlgorithm::Sha256
                            || hex::encode(result.input_digest) != original.digest.hex
                        {
                            return Err(Error::PreparedMediaInvalid);
                        }
                    }
                    TrackExportMode::RepackOpus => {
                        let result = junk_libs_pcm::opus_tags::repack(
                            original.reader.as_mut(),
                            &mut zip,
                            &junk_libs_pcm::flac::ExportMetadata {
                                tags: track.tags.clone(),
                                picture: picture.clone(),
                            },
                            &mut || checkpoint().map_err(std::io::Error::other),
                        )
                        .map_err(|e| Error::Unavailable(e.to_string()))?;
                        if original.digest.algorithm != HashAlgorithm::Sha256
                            || hex::encode(result.input_digest) != original.digest.hex
                        {
                            return Err(Error::PreparedMediaInvalid);
                        }
                    }
                }
            }

            checkpoint()?;
            let current = self.item_presented(actor, plan.item_id)?;
            let current_core = self.reader.item(plan.item_id)?;
            if current_core.lifecycle.generation != plan.generation
                || current.revision != plan.revision
                || current.primary_artwork != plan.primary_artwork
                || current.title != plan.title
                || current.subtitle != plan.subtitle
            {
                return Err(Error::Conflict);
            }
            Ok(())
        })();

        if let Err(error) = write_result {
            // Suppress ZipWriter's Drop finalizer so a failed export never writes
            // a valid central directory footer over corrupt or partial data.
            aborted.store(true, Ordering::SeqCst);
            drop(zip);
            return Err(error);
        }

        let mut writer = zip
            .finish()
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        writer
            .flush()
            .map_err(|e| Error::Unavailable(e.to_string()))?;
        Ok(())
    }
}
