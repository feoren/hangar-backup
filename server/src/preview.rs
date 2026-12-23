//! What of a file a browser may show. Its name says nothing: only a picture or a PDF that begins as
//! one is sent as such, and everything else that is text goes as plain text, HTML and SVG too
//! (ADR 0007).

/// So many bytes tell every kind below.
pub const HEAD_BYTES: usize = 64;

/// The type of a picture or a PDF by its first bytes.
pub fn media_type(head: &[u8]) -> Option<&'static str> {
    let is_at = |place: usize, bytes: &[u8]| {
        head.get(place..)
            .is_some_and(|rest| rest.starts_with(bytes))
    };
    if is_at(0, b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if is_at(0, b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if is_at(0, b"GIF87a") || is_at(0, b"GIF89a") {
        Some("image/gif")
    } else if is_at(0, b"RIFF") && is_at(8, b"WEBP") {
        Some("image/webp")
    } else if is_avif(head) {
        Some("image/avif")
    } else if is_at(0, b"%PDF-") {
        Some(PDF)
    } else {
        None
    }
}

pub const PDF: &str = "application/pdf";

/// The first box names the kinds of file it is: the main one, a number, and more of them.
fn is_avif(head: &[u8]) -> bool {
    let Some((len, rest)) = head.split_first_chunk::<4>() else {
        return false;
    };
    let Some(brands) = rest.strip_prefix(b"ftyp") else {
        return false;
    };
    let len = (u32::from_be_bytes(*len) as usize).saturating_sub(8);
    let brands = &brands[..len.min(brands.len())];
    let mut brands = brands.as_chunks::<4>().0.iter().enumerate();
    brands.any(|(index, brand)| index != 1 && (brand == b"avif" || brand == b"avis"))
}

/// The text of a file, or of its beginning when it is `cut`. `None` when it is none.
pub fn text(bytes: &[u8], cut: bool) -> Option<String> {
    let text = if let Some(rest) = bytes.strip_prefix(b"\xff\xfe") {
        utf_16(rest, u16::from_le_bytes, cut)?
    } else if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        utf_16(rest, u16::from_be_bytes, cut)?
    } else {
        let rest = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        match std::str::from_utf8(rest) {
            Ok(text) => text.to_owned(),
            // The last letter was cut in two.
            Err(error) if cut && error.error_len().is_none() => {
                String::from_utf8_lossy(&rest[..error.valid_up_to()]).into_owned()
            }
            Err(_) => rest
                .iter()
                .map(|byte| windows_1252(*byte))
                .collect::<Option<_>>()?,
        }
    };
    // What a text file has none of. The escape colours the logs of many programs.
    let is_binary = |letter: char| {
        letter.is_control() && !matches!(letter, '\t' | '\n' | '\r' | '\x0c' | '\x1b' | '\u{85}')
    };
    (!text.contains(is_binary)).then_some(text)
}

fn utf_16(bytes: &[u8], read: fn([u8; 2]) -> u16, cut: bool) -> Option<String> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() && !cut {
        return None;
    }
    let mut units: Vec<u16> = pairs.iter().map(|pair| read(*pair)).collect();
    if cut
        && units
            .last()
            .is_some_and(|last| (0xD800..0xDC00).contains(last))
    {
        units.pop();
    }
    String::from_utf16(&units).ok()
}

/// What older programs of Windows wrote in Europe and America.
fn windows_1252(byte: u8) -> Option<char> {
    const FROM_80: [char; 32] = [
        '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0',
        '‘', '’', '“', '”', '•', '\u{2013}', '\u{2014}', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => Some(FROM_80[usize::from(byte - 0x80)]).filter(|letter| *letter != '\0'),
        _ => Some(char::from(byte)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_bytes_tell_the_type() {
        for (head, told) in [
            (&b"\x89PNG\r\n\x1a\n...."[..], Some("image/png")),
            (b"\xff\xd8\xff\xe0", Some("image/jpeg")),
            (b"GIF89a", Some("image/gif")),
            (b"RIFF\x10\0\0\0WEBPVP8 ", Some("image/webp")),
            (
                b"\0\0\0\x1cftypavif\0\0\0\0avifmif1miaf",
                Some("image/avif"),
            ),
            (b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif", Some("image/avif")),
            (b"%PDF-1.7", Some("application/pdf")),
            (b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom", None),
            // The brand of another box, and a number that looks like one.
            (b"\0\0\0\x10ftypmp42\0\0\0\0avif", None),
            (b"\0\0\0\x10ftypmp42avif", None),
            (b"RIFF\x10\0\0\0WAVE", None),
            (b"<svg xmlns", None),
            (b" %PDF-1.7", None),
            (b"", None),
        ] {
            assert_eq!(media_type(head), told, "{head:?}");
        }
    }

    #[test]
    fn text_is_what_reads_as_text() {
        assert_eq!(text(b"", false).as_deref(), Some(""));
        assert_eq!(
            text("\u{feff}Ä\n".as_bytes(), false).as_deref(),
            Some("Ä\n")
        );
        assert_eq!(text(b"\xff\xfeA\0\xc4\0", false).as_deref(), Some("AÄ"));
        assert_eq!(text(b"\xfe\xff\0A", false).as_deref(), Some("A"));
        assert_eq!(text(b"caf\xe9 \x80", false).as_deref(), Some("café €"));
        assert_eq!(text(b"\x1b[31mred", false).as_deref(), Some("\x1b[31mred"));
        for binary in [
            &b"\x7fELF\x02\x01\0"[..],
            b"a\0b",
            b"\x01\x02",
            b"MZ\x90\0",
            b"\xff\xfeA",
        ] {
            assert_eq!(text(binary, false), None, "{binary:?}");
        }
    }

    #[test]
    fn a_letter_cut_in_two_is_left_out() {
        assert_eq!(text(b"a\xc3", true).as_deref(), Some("a"));
        assert_eq!(text(b"\xff\xfeA\0\x3d\xd8", true).as_deref(), Some("A"));
        assert_eq!(text(b"\xff\xfeA\0\x3d", true).as_deref(), Some("A"));
    }
}
