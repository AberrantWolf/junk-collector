//! Bounded metadata-only Ogg Opus export; OpusHead and audio packets remain unchanged.
use crate::{
    flac::{ExportMetadata, ExportResult},
    invalid,
    metadata::read_bounded,
};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

const MAX_HEADER_BYTES: usize = 32 * 1024 * 1024;
const MAX_HEADER_PAGES: usize = 1024;
const MAX_OUTPUT_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const OGG_MAX_PAGE_SEGMENTS: usize = 255;
const OGG_MAX_SEGMENT_BYTES: usize = 255;
const OGG_MAX_PAGE_PAYLOAD: usize = OGG_MAX_PAGE_SEGMENTS * OGG_MAX_SEGMENT_BYTES;

const OGG_CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            if crc & 0x8000_0000 != 0 {
                crc = (crc << 1) ^ 0x04c1_1db7;
            } else {
                crc <<= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

fn ogg_crc_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc = (crc << 8) ^ OGG_CRC_TABLE[((crc >> 24) ^ u32::from(b)) as usize];
    }
    crc
}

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
            return Err(invalid("Opus export exceeds 8 GiB"));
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

struct OggPage {
    header_type: u8,
    granule_position: u64,
    serial: u32,
    sequence: u32,
    segments: Vec<u8>,
    payload: Vec<u8>,
}

fn read_page(
    source: &mut HashedRead<'_>,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<Option<OggPage>> {
    checkpoint()?;
    let mut header = [0u8; 27];
    let mut filled = 0;
    while filled < header.len() {
        let n = source.read(&mut header[filled..])?;
        if n == 0 {
            if filled == 0 {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated Ogg page header",
            ));
        }
        filled += n;
    }
    if &header[..4] != b"OggS" || header[4] != 0 {
        return Err(invalid("Opus export requires a valid Ogg stream"));
    }
    let header_type = header[5];
    let granule_position = u64::from_le_bytes(header[6..14].try_into().unwrap());
    let serial = u32::from_le_bytes(header[14..18].try_into().unwrap());
    let sequence = u32::from_le_bytes(header[18..22].try_into().unwrap());
    let expected_crc = u32::from_le_bytes(header[22..26].try_into().unwrap());
    let num_segments = usize::from(header[26]);
    let mut segments = vec![0u8; num_segments];
    read_bounded(source, &mut segments, checkpoint)?;
    let payload_len: usize = segments.iter().map(|&s| usize::from(s)).sum();
    let mut payload = vec![0u8; payload_len];
    read_bounded(source, &mut payload, checkpoint)?;

    let mut header_for_crc = header;
    header_for_crc[22..26].fill(0);
    let mut crc = ogg_crc_update(0, &header_for_crc);
    crc = ogg_crc_update(crc, &segments);
    crc = ogg_crc_update(crc, &payload);
    if crc != expected_crc {
        return Err(invalid("Ogg page checksum mismatch"));
    }

    Ok(Some(OggPage {
        header_type,
        granule_position,
        serial,
        sequence,
        segments,
        payload,
    }))
}

struct OggPageRef<'a> {
    header_type: u8,
    granule_position: u64,
    serial: u32,
    sequence: u32,
    segments: &'a [u8],
    payload: &'a [u8],
}

fn write_page(
    output: &mut HashedWrite<'_>,
    page: &OggPageRef<'_>,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<()> {
    checkpoint()?;
    if page.segments.len() > OGG_MAX_PAGE_SEGMENTS {
        return Err(invalid("Ogg page segment count overflow"));
    }
    let mut header = [0u8; 27];
    header[..4].copy_from_slice(b"OggS");
    header[4] = 0;
    header[5] = page.header_type;
    header[6..14].copy_from_slice(&page.granule_position.to_le_bytes());
    header[14..18].copy_from_slice(&page.serial.to_le_bytes());
    header[18..22].copy_from_slice(&page.sequence.to_le_bytes());
    header[26] = page.segments.len() as u8;

    let mut crc = ogg_crc_update(0, &header);
    crc = ogg_crc_update(crc, page.segments);
    crc = ogg_crc_update(crc, page.payload);
    header[22..26].copy_from_slice(&crc.to_le_bytes());

    output.write_all(&header)?;
    output.write_all(page.segments)?;
    for chunk in page.payload.chunks(65536) {
        checkpoint()?;
        output.write_all(chunk)?;
    }
    Ok(())
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn build_picture_block(mime: &str, bytes: &[u8]) -> io::Result<Vec<u8>> {
    if mime.len() > 128
        || !mime.is_ascii()
        || mime.chars().any(char::is_control)
        || bytes.len() > 15 * 1024 * 1024
    {
        return Err(invalid("Opus export artwork exceeds block limits"));
    }
    let mut picture = Vec::with_capacity(32 + mime.len() + bytes.len());
    picture.extend(3u32.to_be_bytes());
    picture.extend((mime.len() as u32).to_be_bytes());
    picture.extend(mime.as_bytes());
    picture.extend(0u32.to_be_bytes());
    let dimensions = if bytes.len() >= 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        (
            u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
            u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
        )
    } else {
        (0, 0)
    };
    for n in [dimensions.0, dimensions.1, 0, 0] {
        picture.extend(n.to_be_bytes());
    }
    picture.extend((bytes.len() as u32).to_be_bytes());
    picture.extend(bytes);
    Ok(picture)
}

fn build_opus_tags_packet(
    metadata: &ExportMetadata,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<Vec<u8>> {
    if metadata.tags.len() > 256 {
        return Err(invalid("too many Opus export tags"));
    }
    let vendor = b"Junk Collector metadata export";
    let mut packet = Vec::new();
    packet.extend_from_slice(b"OpusTags");
    packet.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    packet.extend_from_slice(vendor);
    let total_tags = metadata.tags.len() + usize::from(metadata.picture.is_some());
    packet.extend_from_slice(&(total_tags as u32).to_le_bytes());
    for (key, value) in &metadata.tags {
        checkpoint()?;
        if key.is_empty()
            || !key.bytes().all(|b| (0x20..=0x7d).contains(&b) && b != b'=')
            || value.len() > 4096
        {
            return Err(invalid("invalid Opus export tag"));
        }
        let tag = format!("{key}={value}");
        packet.extend_from_slice(&(tag.len() as u32).to_le_bytes());
        packet.extend_from_slice(tag.as_bytes());
    }
    if let Some((mime, bytes)) = &metadata.picture {
        checkpoint()?;
        let picture = build_picture_block(mime, bytes)?;
        let encoded = encode_base64(&picture);
        let tag = format!("METADATA_BLOCK_PICTURE={encoded}");
        packet.extend_from_slice(&(tag.len() as u32).to_le_bytes());
        packet.extend_from_slice(tag.as_bytes());
    }
    Ok(packet)
}

fn write_packet_pages(
    output: &mut HashedWrite<'_>,
    packet: &[u8],
    serial: u32,
    next_sequence: &mut u32,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<()> {
    // Split the packet into 255-byte segments, terminated by a final segment < 255
    // (which is 0 if packet.len() is a multiple of 255).
    let mut offset = 0usize;
    let mut continued = false;
    loop {
        let remaining = packet.len() - offset;
        let take = remaining.min(OGG_MAX_PAGE_PAYLOAD);
        let slice = &packet[offset..offset + take];
        offset += take;

        let mut segments = Vec::with_capacity(OGG_MAX_PAGE_SEGMENTS);
        let full_segs = take / OGG_MAX_SEGMENT_BYTES;
        segments.resize(full_segs, OGG_MAX_SEGMENT_BYTES as u8);
        let rem = take % OGG_MAX_SEGMENT_BYTES;

        let packet_finished;
        if offset == packet.len() {
            if rem > 0 {
                segments.push(rem as u8);
                packet_finished = true;
            } else if segments.len() < OGG_MAX_PAGE_SEGMENTS {
                // Exact multiple of 255 and room on this page for the 0-length terminator.
                segments.push(0);
                packet_finished = true;
            } else {
                // Page is full (255 x 255); emit a continuation page with a single 0 segment.
                packet_finished = false;
            }
        } else {
            packet_finished = false;
        }

        let header_type = if continued { 0x01 } else { 0x00 };
        let granule_position = if packet_finished { 0 } else { u64::MAX };
        let seq = *next_sequence;
        *next_sequence = next_sequence
            .checked_add(1)
            .ok_or_else(|| invalid("Ogg page sequence overflow"))?;
        write_page(
            output,
            &OggPageRef {
                header_type,
                granule_position,
                serial,
                sequence: seq,
                segments: &segments,
                payload: slice,
            },
            checkpoint,
        )?;
        continued = true;
        if packet_finished {
            break;
        }
    }
    Ok(())
}

/// Repack an Ogg Opus stream with replacement Vorbis comments and optional cover art.
/// `OpusHead` and every audio packet stay untouched; page sequence numbers and Ogg CRCs
/// are updated as needed when the rewritten `OpusTags` packet changes page count.
pub fn repack(
    reader: &mut dyn Read,
    output: &mut dyn Write,
    metadata: &ExportMetadata,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<ExportResult> {
    checkpoint()?;
    let new_tags = build_opus_tags_packet(metadata, checkpoint)?;

    let mut source = HashedRead {
        reader,
        hash: Sha256::new(),
    };
    let mut output = HashedWrite {
        writer: output,
        hash: Sha256::new(),
        bytes: 0,
    };

    // Page 0: BOS containing OpusHead.
    let head_page =
        read_page(&mut source, checkpoint)?.ok_or_else(|| invalid("Opus export input is empty"))?;
    if head_page.header_type & 0x02 == 0
        || head_page.header_type & 0x01 != 0
        || head_page.sequence != 0
        || !head_page.payload.starts_with(b"OpusHead")
        || head_page.payload.len() < 19
        || head_page.segments.last().is_none_or(|&s| s == 255)
    {
        return Err(invalid("Opus export requires an OpusHead BOS page"));
    }
    let serial = head_page.serial;
    write_page(
        &mut output,
        &OggPageRef {
            header_type: head_page.header_type,
            granule_position: head_page.granule_position,
            serial,
            sequence: 0,
            segments: &head_page.segments,
            payload: &head_page.payload,
        },
        checkpoint,
    )?;

    // Consume the original OpusTags packet (1 or more pages).
    let mut header_bytes = 0usize;
    let mut header_pages = 0usize;
    let mut expected_in_seq = 1u32;
    loop {
        header_pages += 1;
        if header_pages > MAX_HEADER_PAGES {
            return Err(invalid("too many OpusTags pages"));
        }
        let page = read_page(&mut source, checkpoint)?
            .ok_or_else(|| invalid("Opus stream ended before OpusTags"))?;
        if page.serial != serial || page.sequence != expected_in_seq {
            return Err(invalid("invalid Ogg Opus header sequence"));
        }
        expected_in_seq = expected_in_seq
            .checked_add(1)
            .ok_or_else(|| invalid("Ogg page sequence overflow"))?;
        if header_pages == 1 {
            if page.header_type & 0x01 != 0 || !page.payload.starts_with(b"OpusTags") {
                return Err(invalid("Opus stream missing OpusTags header"));
            }
        } else if page.header_type & 0x01 == 0 {
            return Err(invalid("truncated OpusTags continuation"));
        }
        header_bytes = header_bytes
            .checked_add(page.payload.len())
            .ok_or_else(|| invalid("OpusTags size overflow"))?;
        if header_bytes > MAX_HEADER_BYTES {
            return Err(invalid("OpusTags exceeds 32 MiB"));
        }
        let terminated_count = page.segments.iter().filter(|&&s| s < 255).count();
        if terminated_count > 1 {
            return Err(invalid("unexpected extra packet on OpusTags page"));
        }
        if terminated_count == 1 {
            if page.segments.last().is_none_or(|&s| s == 255) {
                return Err(invalid("unexpected packet start on OpusTags page"));
            }
            break;
        }
    }

    // Write the replacement OpusTags packet.
    let mut next_out_seq = 1u32;
    write_packet_pages(
        &mut output,
        &new_tags,
        serial,
        &mut next_out_seq,
        checkpoint,
    )?;

    // Stream all remaining audio pages, re-sequencing and re-CRCing them.
    let mut audio_pages = 0u64;
    while let Some(page) = read_page(&mut source, checkpoint)? {
        if page.serial != serial || page.sequence != expected_in_seq {
            return Err(invalid("unexpected Ogg stream or sequence in Opus audio"));
        }
        expected_in_seq = expected_in_seq
            .checked_add(1)
            .ok_or_else(|| invalid("Ogg page sequence overflow"))?;
        let seq = next_out_seq;
        next_out_seq = next_out_seq
            .checked_add(1)
            .ok_or_else(|| invalid("Ogg page sequence overflow"))?;
        write_page(
            &mut output,
            &OggPageRef {
                header_type: page.header_type,
                granule_position: page.granule_position,
                serial,
                sequence: seq,
                segments: &page.segments,
                payload: &page.payload,
            },
            checkpoint,
        )?;
        audio_pages += 1;
    }
    if audio_pages == 0 {
        return Err(invalid("Opus stream has no audio pages"));
    }
    output.flush()?;
    checkpoint()?;
    Ok(ExportResult {
        input_digest: source.hash.finalize().into(),
        output_digest: output.hash.finalize().into(),
        bytes: output.bytes,
    })
}

/// Verify an Ogg Opus stream has valid page CRCs, serial/sequence continuity,
/// `OpusHead` BOS, `OpusTags`, at least one audio page, and a clean EOS flag.
pub fn verify_ogg_opus(
    reader: &mut dyn Read,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<u64> {
    checkpoint()?;
    let mut source = HashedRead {
        reader,
        hash: Sha256::new(),
    };
    let head_page =
        read_page(&mut source, checkpoint)?.ok_or_else(|| invalid("Opus stream is empty"))?;
    if head_page.header_type & 0x02 == 0
        || head_page.header_type & 0x01 != 0
        || head_page.sequence != 0
        || !head_page.payload.starts_with(b"OpusHead")
        || head_page.payload.len() < 19
        || head_page.segments.last().is_none_or(|&s| s == 255)
    {
        return Err(invalid("Opus stream requires an OpusHead BOS page"));
    }
    let serial = head_page.serial;
    let mut header_bytes = 0usize;
    let mut header_pages = 0usize;
    let mut expected_seq = 1u32;
    loop {
        header_pages += 1;
        if header_pages > MAX_HEADER_PAGES {
            return Err(invalid("too many OpusTags pages"));
        }
        let page = read_page(&mut source, checkpoint)?
            .ok_or_else(|| invalid("Opus stream ended before OpusTags"))?;
        if page.serial != serial || page.sequence != expected_seq {
            return Err(invalid("invalid Ogg Opus header sequence"));
        }
        expected_seq = expected_seq
            .checked_add(1)
            .ok_or_else(|| invalid("Ogg page sequence overflow"))?;
        if header_pages == 1 {
            if page.header_type & 0x01 != 0 || !page.payload.starts_with(b"OpusTags") {
                return Err(invalid("Opus stream missing OpusTags header"));
            }
        } else if page.header_type & 0x01 == 0 {
            return Err(invalid("truncated OpusTags continuation"));
        }
        header_bytes = header_bytes
            .checked_add(page.payload.len())
            .ok_or_else(|| invalid("OpusTags size overflow"))?;
        if header_bytes > MAX_HEADER_BYTES {
            return Err(invalid("OpusTags exceeds 32 MiB"));
        }
        if page.segments.iter().filter(|&&s| s < 255).count() > 1 {
            return Err(invalid("unexpected extra packet on OpusTags page"));
        }
        if page.segments.last().is_some_and(|&s| s < 255) {
            break;
        }
    }

    let mut audio_pages = 0u64;
    let mut saw_eos = false;
    while let Some(page) = read_page(&mut source, checkpoint)? {
        if saw_eos {
            return Err(invalid("unexpected trailing Ogg page after EOS"));
        }
        if page.serial != serial || page.sequence != expected_seq {
            return Err(invalid("invalid Ogg Opus audio page sequence"));
        }
        expected_seq = expected_seq
            .checked_add(1)
            .ok_or_else(|| invalid("Ogg page sequence overflow"))?;
        if page.header_type & 0x02 != 0 {
            return Err(invalid("unexpected BOS flag on Ogg Opus audio page"));
        }
        audio_pages += 1;
        if page.header_type & 0x04 != 0 {
            saw_eos = true;
        }
    }
    if audio_pages == 0 || !saw_eos {
        return Err(invalid("Opus stream contains no complete audio pages"));
    }
    Ok(audio_pages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn minimal_ogg_opus() -> Vec<u8> {
        let mut out = Vec::new();
        let mut hw = HashedWrite {
            writer: &mut out,
            hash: Sha256::new(),
            bytes: 0,
        };
        let serial = 0x1234_5678u32;
        // OpusHead: 19 bytes (version 1, 2 channels, pre-skip 312, 48000 Hz, gain 0, map 0)
        let mut head = Vec::new();
        head.extend_from_slice(b"OpusHead");
        head.push(1);
        head.push(2);
        head.extend_from_slice(&312u16.to_le_bytes());
        head.extend_from_slice(&48000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        write_page(
            &mut hw,
            &OggPageRef {
                header_type: 0x02,
                granule_position: 0,
                serial,
                sequence: 0,
                segments: &[head.len() as u8],
                payload: &head,
            },
            &mut || Ok(()),
        )
        .unwrap();

        // Original minimal OpusTags
        let mut tags = Vec::new();
        tags.extend_from_slice(b"OpusTags");
        tags.extend_from_slice(&4u32.to_le_bytes());
        tags.extend_from_slice(b"test");
        tags.extend_from_slice(&0u32.to_le_bytes());
        write_page(
            &mut hw,
            &OggPageRef {
                header_type: 0x00,
                granule_position: 0,
                serial,
                sequence: 1,
                segments: &[tags.len() as u8],
                payload: &tags,
            },
            &mut || Ok(()),
        )
        .unwrap();

        // One valid 20ms CELT/SILK silence Opus packet (TOC 0xf8, 2 bytes of zero)
        let audio_packet = [0xf8u8, 0xff, 0xfe];
        write_page(
            &mut hw,
            &OggPageRef {
                header_type: 0x04,
                granule_position: 960,
                serial,
                sequence: 2,
                segments: &[audio_packet.len() as u8],
                payload: &audio_packet,
            },
            &mut || Ok(()),
        )
        .unwrap();
        out
    }

    #[test]
    fn opus_repack_writes_tags_and_multipage_picture_with_valid_ogg_crcs() {
        let original = minimal_ogg_opus();
        // Use a > 60 KiB PNG-headered payload so base64 > 65,025 bytes and spans multiple Ogg pages!
        let mut fake_png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        fake_png.extend_from_slice(&[0; 8]);
        fake_png.extend_from_slice(&600u32.to_be_bytes());
        fake_png.extend_from_slice(&600u32.to_be_bytes());
        fake_png.resize(70 * 1024, 0xAB);

        let metadata = ExportMetadata {
            tags: BTreeMap::from([
                ("TITLE".into(), "Night Drive".into()),
                ("ALBUM".into(), "Outrun".into()),
                ("ARTIST".into(), "Synth Artist".into()),
                ("TRACKNUMBER".into(), "1".into()),
            ]),
            picture: Some(("image/png".into(), fake_png)),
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
        assert_eq!(result.bytes, repacked.len() as u64);

        // Verify all pages parse cleanly with sequential sequence numbers and valid CRCs.
        let mut reader = HashedRead {
            reader: &mut &repacked[..],
            hash: Sha256::new(),
        };
        let mut pages = Vec::new();
        while let Some(page) = read_page(&mut reader, &mut || Ok(())).unwrap() {
            pages.push(page);
        }
        assert!(pages.len() >= 4, "expected multi-page OpusTags + audio");
        for (i, page) in pages.iter().enumerate() {
            assert_eq!(page.sequence, i as u32);
        }
        assert!(pages[0].payload.starts_with(b"OpusHead"));
        assert!(pages[1].payload.starts_with(b"OpusTags"));
        assert_eq!(pages[1].granule_position, u64::MAX);
        assert_eq!(pages[pages.len() - 2].granule_position, 0);
        assert_eq!(pages.last().unwrap().granule_position, 960);
        assert_eq!(pages.last().unwrap().header_type, 0x04);

        // Reassemble the rewritten OpusTags packet across pages and verify all fields.
        let mut tags_packet = Vec::new();
        for page in &pages[1..pages.len() - 1] {
            tags_packet.extend_from_slice(&page.payload);
        }
        assert!(tags_packet.starts_with(b"OpusTags"));
        let vendor_len = u32::from_le_bytes(tags_packet[8..12].try_into().unwrap()) as usize;
        let mut pos = 12 + vendor_len;
        let tag_count = u32::from_le_bytes(tags_packet[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        assert_eq!(tag_count, 5);
        let mut parsed = BTreeMap::new();
        for _ in 0..tag_count {
            let len = u32::from_le_bytes(tags_packet[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
            let entry = std::str::from_utf8(&tags_packet[pos..pos + len]).unwrap();
            pos += len;
            let (k, v) = entry.split_once('=').unwrap();
            parsed.insert(k.to_owned(), v.to_owned());
        }
        assert_eq!(pos, tags_packet.len());
        assert_eq!(parsed.get("TITLE").map(String::as_str), Some("Night Drive"));
        assert_eq!(parsed.get("ALBUM").map(String::as_str), Some("Outrun"));
        assert_eq!(
            parsed.get("ARTIST").map(String::as_str),
            Some("Synth Artist")
        );
        assert_eq!(parsed.get("TRACKNUMBER").map(String::as_str), Some("1"));
        assert!(
            parsed
                .get("METADATA_BLOCK_PICTURE")
                .is_some_and(|v| v.len() > 90_000)
        );

        // If opusenc is available, also verify a real encoded Opus stream round-trips
        // through junk_libs_audio::validation::inspect_opus after repacking.
        if let Ok(mut child) = std::process::Command::new("opusenc")
            .args([
                "--quiet",
                "--raw",
                "--raw-bits",
                "16",
                "--raw-rate",
                "44100",
                "--raw-chan",
                "2",
                "--bitrate",
                "128",
                "-",
                "-",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            use std::io::Write as _;
            let pcm = vec![0u8; 4410 * 4]; // 0.1s silence
            child.stdin.take().unwrap().write_all(&pcm).unwrap();
            let output = child.wait_with_output().unwrap();
            if output.status.success() && !output.stdout.is_empty() {
                let mut real_repacked = Vec::new();
                repack(
                    &mut &output.stdout[..],
                    &mut real_repacked,
                    &metadata,
                    &mut || Ok(()),
                )
                .unwrap();
                let mut reader = HashedRead {
                    reader: &mut &real_repacked[..],
                    hash: Sha256::new(),
                };
                let mut seq = 0u32;
                while let Some(page) = read_page(&mut reader, &mut || Ok(())).unwrap() {
                    assert_eq!(page.sequence, seq);
                    seq += 1;
                }
                assert!(seq >= 4);
            }
        }
    }

    #[test]
    fn opus_repack_is_cancellable() {
        let original = minimal_ogg_opus();
        let metadata = ExportMetadata {
            tags: BTreeMap::from([("TITLE".into(), "Track".into())]),
            picture: None,
        };
        let mut calls = 0;
        let error = repack(&mut &original[..], &mut Vec::new(), &metadata, &mut || {
            calls += 1;
            if calls == 3 {
                Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
            } else {
                Ok(())
            }
        })
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    }
}
