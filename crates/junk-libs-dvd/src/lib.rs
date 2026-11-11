//! Pure interpretation of optical capture reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadMap {
    pub file_index: usize,
    pub reported_finished_bytes: u64,
    pub reported_unreadable_bytes: u64,
    pub reported_unresolved_bytes: u64,
    pub covers_image: bool,
}

fn number(text: &str) -> Option<u64> {
    if let Some(hex) = text.strip_prefix("0x") {
        u64::from_str_radix(hex, 16).ok()
    } else {
        text.parse().ok()
    }
}

/// Interpret only contiguous ddrescue block tables. A map's current-position
/// line and comments do not establish coverage.
pub fn read_map(bytes: &[u8], file_index: usize, image_bytes: Option<u64>) -> Option<ReadMap> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut result = ReadMap {
        file_index,
        reported_finished_bytes: 0,
        reported_unreadable_bytes: 0,
        reported_unresolved_bytes: 0,
        covers_image: false,
    };
    let mut lines = text.lines().filter_map(|line| {
        let line = line.split_once('#').map_or(line, |(data, _)| data).trim();
        (!line.is_empty()).then_some(line)
    });
    // GNU ddrescue has one status line before the contiguous block table.
    let mut status = lines.next()?.split_whitespace();
    number(status.next()?)?;
    if !matches!(
        status.next()?,
        "?" | "*" | "%" | "/" | "-" | "F" | "G" | "+"
    ) || status.next()?.parse::<u64>().ok()? == 0
        || status.next().is_some()
    {
        return None;
    }
    let mut end = 0u64;
    for line in lines {
        let mut fields = line.split_whitespace();
        let (start, size, kind) = (fields.next()?, fields.next()?, fields.next()?);
        if fields.next().is_some() {
            return None;
        }
        let start = number(start)?;
        let size = number(size)?;
        if start != end || size == 0 {
            return None;
        }
        end = start.checked_add(size)?;
        let total = match kind {
            "+" => &mut result.reported_finished_bytes,
            "-" => &mut result.reported_unreadable_bytes,
            "?" | "*" | "/" => &mut result.reported_unresolved_bytes,
            _ => return None,
        };
        *total = total.checked_add(size)?;
    }
    if end == 0 || image_bytes.is_some_and(|size| end > size) {
        return None;
    }
    result.covers_image = image_bytes == Some(end);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn map_counts_known_ranges_and_requires_full_image_extent() {
        let map = b"# Mapfile. Created by GNU ddrescue
0x2000 + 1
0x0000 0x1000 +
0x1000 0x0800 -
0x1800 0x0800 ?
";
        let result = read_map(map, 2, Some(8192)).unwrap();
        assert_eq!(result.reported_finished_bytes, 4096);
        assert_eq!(result.reported_unreadable_bytes, 2048);
        assert_eq!(result.reported_unresolved_bytes, 2048);
        assert!(result.covers_image);
        assert!(!read_map(map, 2, Some(16384)).unwrap().covers_image);
    }
    #[test]
    fn recognizes_phase_status_and_inline_comments_without_counting_the_cursor() {
        let map = b"0x400 % 2 # sweep cursor\n0 4096 + # first block\n4096 2048 *\n";
        let partial = read_map(map, 0, Some(8192)).unwrap();
        assert_eq!(partial.reported_finished_bytes, 4096);
        assert_eq!(partial.reported_unresolved_bytes, 2048);
        assert!(!partial.covers_image);
        assert!(read_map(map, 0, Some(4096)).is_none());
    }
    #[test]
    fn malformed_or_noncontiguous_maps_do_not_establish_coverage() {
        for text in [
            "0 + 1\n0 4096 +\n2048 4096 +",
            "0 + 1\n4096 4096 +",
            "0 + 1\n0 4096 +\n4096 0 -",
            "0 + 1",
            "0 4096 +",
            "0 + 1\n0 4096 +\n0 + 1",
            "0 + 0\n0 4096 +",
            "0 + 1\n0 4096 x",
        ] {
            assert!(read_map(text.as_bytes(), 0, Some(4096)).is_none(), "{text}");
        }
    }
}
