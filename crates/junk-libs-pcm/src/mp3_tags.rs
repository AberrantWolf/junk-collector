//! Bounded metadata-only MP3 (ID3v2.3) export; MPEG audio frames remain unchanged.
use crate::{
    flac::{ExportMetadata, ExportResult},
    invalid,
    metadata::read_bounded,
};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

const MAX_OUTPUT_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_ID3_BYTES: usize = 32 * 1024 * 1024;

struct HashedRead<'a> {
    reader: &'a mut dyn Read,
    hash: Sha256,
}

impl Read for HashedRead<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(b)?;
        self.hash.update(&b[..n]);
        Ok(n)
    }
}

struct HashedWrite<'a> {
    writer: &'a mut dyn Write,
    hash: Sha256,
    bytes: u64,
}

impl Write for HashedWrite<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if self.bytes.saturating_add(b.len() as u64) > MAX_OUTPUT_BYTES {
            return Err(invalid("MP3 export exceeds 8 GiB"));
        }
        let n = self.writer.write(b)?;
        self.hash.update(&b[..n]);
        self.bytes += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

fn encode_synchsafe(value: u32) -> io::Result<[u8; 4]> {
    if value >= (1 << 28) {
        return Err(invalid("ID3v2 tag exceeds 256 MiB"));
    }
    Ok([
        ((value >> 21) & 0x7f) as u8,
        ((value >> 14) & 0x7f) as u8,
        ((value >> 7) & 0x7f) as u8,
        (value & 0x7f) as u8,
    ])
}

fn push_id3v23_frame(out: &mut Vec<u8>, id: &[u8; 4], payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| invalid("ID3v2 frame overflow"))?;
    out.extend_from_slice(id);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(payload);
    Ok(())
}

fn encode_utf16le_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.extend_from_slice(&[0xff, 0xfe]);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn push_text_frame(out: &mut Vec<u8>, id: &[u8; 4], value: &str) -> io::Result<()> {
    if value.len() > 4096 {
        return Err(invalid("MP3 export tag exceeds length limit"));
    }
    let mut payload = Vec::with_capacity(3 + value.len() * 2);
    payload.push(0x01); // UTF-16 with BOM (ID3v2.3)
    payload.extend_from_slice(&encode_utf16le_with_bom(value));
    push_id3v23_frame(out, id, &payload)
}

fn push_txxx_frame(out: &mut Vec<u8>, description: &str, value: &str) -> io::Result<()> {
    if value.len() > 4096 {
        return Err(invalid("MP3 export tag exceeds length limit"));
    }
    let mut payload = Vec::with_capacity(7 + (description.len() + value.len()) * 2);
    payload.push(0x01); // UTF-16 with BOM
    payload.extend_from_slice(&encode_utf16le_with_bom(description));
    payload.extend_from_slice(&[0, 0]);
    payload.extend_from_slice(&encode_utf16le_with_bom(value));
    push_id3v23_frame(out, b"TXXX", &payload)
}

fn build_id3v23_tag(metadata: &ExportMetadata) -> io::Result<Vec<u8>> {
    if metadata.tags.len() > 256 {
        return Err(invalid("too many MP3 export tags"));
    }
    let mut body = Vec::new();
    for (key, frame_id) in [
        ("TITLE", b"TIT2"),
        ("ALBUM", b"TALB"),
        ("ARTIST", b"TPE1"),
        ("ALBUMARTIST", b"TPE2"),
        ("TRACKNUMBER", b"TRCK"),
        ("DISCNUMBER", b"TPOS"),
    ] {
        if let Some(value) = metadata.tags.get(key)
            && !value.is_empty()
        {
            push_text_frame(&mut body, frame_id, value)?;
        }
    }
    if let Some(mb_id) = metadata.tags.get("MUSICBRAINZ_ALBUMID")
        && !mb_id.is_empty()
    {
        push_txxx_frame(&mut body, "MusicBrainz Album Id", mb_id)?;
    }
    if let Some((mime, bytes)) = &metadata.picture {
        if mime.len() > 128
            || !mime.is_ascii()
            || mime.chars().any(char::is_control)
            || bytes.len() > 15 * 1024 * 1024
        {
            return Err(invalid("MP3 export artwork exceeds block limits"));
        }
        let mut apic = Vec::with_capacity(4 + mime.len() + bytes.len());
        apic.push(0x00); // ISO-8859-1 description
        apic.extend_from_slice(mime.as_bytes());
        apic.push(0x00); // NUL-terminated MIME
        apic.push(0x03); // Front Cover
        apic.push(0x00); // empty NUL-terminated description
        apic.extend_from_slice(bytes);
        push_id3v23_frame(&mut body, b"APIC", &apic)?;
    }

    let size = u32::try_from(body.len()).map_err(|_| invalid("ID3v2 tag overflow"))?;
    let mut tag = Vec::with_capacity(10 + body.len());
    tag.extend_from_slice(b"ID3");
    tag.extend_from_slice(&[3, 0, 0]); // ID3v2.3.0, no flags
    tag.extend_from_slice(&encode_synchsafe(size)?);
    tag.extend_from_slice(&body);
    Ok(tag)
}

/// Repack an MP3 stream with a replacement ID3v2.3 tag and optional cover art.
/// Any leading ID3v2 tags are stripped (while still hashed into `input_digest`)
/// and all MPEG audio frames are copied untouched.
pub fn repack(
    reader: &mut dyn Read,
    output: &mut dyn Write,
    metadata: &ExportMetadata,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<ExportResult> {
    checkpoint()?;
    let new_tag = build_id3v23_tag(metadata)?;

    let mut source = HashedRead {
        reader,
        hash: Sha256::new(),
    };
    let mut output = HashedWrite {
        writer: output,
        hash: Sha256::new(),
        bytes: 0,
    };

    // Skip up to 4 valid leading ID3v2 tags while keeping any trailing bytes that
    // aren't an ID3v2 header so audio bytes are preserved verbatim.
    let mut prefix = [0u8; 10];
    let mut prefix_len = 0usize;
    let mut id3_skipped = 0usize;
    let mut id3_bytes = 0usize;
    loop {
        checkpoint()?;
        while prefix_len < 10 {
            let n = source.read(&mut prefix[prefix_len..])?;
            if n == 0 {
                break;
            }
            prefix_len += n;
        }
        if prefix_len == 10
            && &prefix[..3] == b"ID3"
            && prefix[3] != 0xff
            && prefix[4] != 0xff
            && prefix[6..10].iter().all(|&b| b < 0x80)
        {
            id3_skipped += 1;
            if id3_skipped > 4 {
                return Err(invalid("too many leading ID3v2 tags in MP3 stream"));
            }
            let body_size = (usize::from(prefix[6]) << 21)
                | (usize::from(prefix[7]) << 14)
                | (usize::from(prefix[8]) << 7)
                | usize::from(prefix[9]);
            let footer = if prefix[5] & 0x10 != 0 { 10 } else { 0 };
            let skip = body_size
                .checked_add(footer)
                .ok_or_else(|| invalid("ID3v2 size overflow in MP3 stream"))?;
            id3_bytes = id3_bytes
                .checked_add(10 + skip)
                .ok_or_else(|| invalid("ID3v2 size overflow in MP3 stream"))?;
            if id3_bytes > MAX_ID3_BYTES {
                return Err(invalid("ID3v2 header in MP3 stream exceeds 32 MiB"));
            }
            let mut remaining = skip;
            let mut discard = [0u8; 65536];
            while remaining > 0 {
                checkpoint()?;
                let want = remaining.min(discard.len());
                read_bounded(&mut source, &mut discard[..want], checkpoint)?;
                remaining -= want;
            }
            prefix_len = 0;
        } else {
            break;
        }
    }

    for chunk in new_tag.chunks(65536) {
        checkpoint()?;
        output.write_all(chunk)?;
    }

    let mut audio_bytes = 0u64;
    if prefix_len > 0 {
        output.write_all(&prefix[..prefix_len])?;
        audio_bytes += prefix_len as u64;
    }
    let mut buf = [0u8; 65536];
    loop {
        checkpoint()?;
        let n = source.read(&mut buf)?;
        if n == 0 {
            break;
        }
        audio_bytes += n as u64;
        output.write_all(&buf[..n])?;
    }
    if audio_bytes == 0 {
        return Err(invalid("MP3 stream has no audio frames"));
    }
    output.flush()?;
    checkpoint()?;
    Ok(ExportResult {
        input_digest: source.hash.finalize().into(),
        output_digest: output.hash.finalize().into(),
        bytes: output.bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn mp3_repack_replaces_id3v2_and_preserves_audio_and_exact_input_digest() {
        let mut original = Vec::new();
        // Existing 10-byte ID3v2.3 header with 8-byte dummy body
        original.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x08");
        original.extend_from_slice(&[0u8; 8]);
        let audio = [0xffu8, 0xfb, 0x90, 0x64, 0x11, 0x22, 0x33, 0x44];
        original.extend_from_slice(&audio);

        let metadata = ExportMetadata {
            tags: BTreeMap::from([
                ("TITLE".into(), "日本語タイトル".into()),
                ("ALBUM".into(), "Night Album".into()),
                ("ARTIST".into(), "Artist".into()),
                ("ALBUMARTIST".into(), "Album Artist".into()),
                ("TRACKNUMBER".into(), "3".into()),
                ("DISCNUMBER".into(), "2".into()),
            ]),
            picture: Some(("image/png".into(), vec![0x89, b'P', b'N', b'G'])),
        };
        let mut repacked = Vec::new();
        let result = repack(&mut &original[..], &mut repacked, &metadata, &mut || Ok(())).unwrap();
        assert_eq!(
            result.input_digest.as_slice(),
            Sha256::digest(&original).as_slice()
        );
        assert_eq!(
            result.output_digest.as_slice(),
            Sha256::digest(&repacked).as_slice()
        );
        assert_eq!(&repacked[..6], b"ID3\x03\x00\x00");
        assert!(repacked.ends_with(&audio));

        let mut parsed = junk_libs_audio::FileAudioInfo::default();
        let tag_size = ((usize::from(repacked[6]) << 21)
            | (usize::from(repacked[7]) << 14)
            | (usize::from(repacked[8]) << 7)
            | usize::from(repacked[9]))
            + 10;
        crate::metadata::read_id3(repacked[..tag_size].to_vec(), &mut parsed, &mut || Ok(()))
            .unwrap();
        assert_eq!(parsed.tag("title"), Some("日本語タイトル"));
        assert_eq!(parsed.tag("album"), Some("Night Album"));
        assert_eq!(parsed.tag("artist"), Some("Artist"));
        assert_eq!(parsed.tag("album_artist"), Some("Album Artist"));
        assert_eq!(parsed.tag("track_number"), Some("3"));
        assert_eq!(parsed.tag("disc_number"), Some("2"));
        assert_eq!(parsed.pictures.len(), 1);
    }
}
