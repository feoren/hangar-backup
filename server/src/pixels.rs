//! How many pixels a picture has, by its first bytes: a small file may unpack to more than a browser
//! has memory for.

/// Width times height a browser is given to show.
pub const MAX_PIXELS: u64 = 100_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pixels {
    Of(u64),
    /// More of the file has to be read.
    Unread,
    /// The file does not say so where it should.
    Unknown,
}

/// `head` is the beginning of a file of the type `media`, see [`crate::preview::media_type`].
pub fn pixels(media: &str, head: &[u8]) -> Pixels {
    let found = match media {
        "image/png" => png(head),
        "image/gif" => gif(head),
        "image/webp" => webp(head),
        "image/jpeg" => jpeg(head),
        "image/avif" => avif(head),
        _ => Ok(None),
    };
    match found {
        Ok(Some((width, height))) => Pixels::Of(u64::from(width) * u64::from(height)),
        Ok(None) => Pixels::Unknown,
        Err(Unread) => Pixels::Unread,
    }
}

struct Unread;
type Size = Result<Option<(u32, u32)>, Unread>;

fn at<const N: usize>(bytes: &[u8], place: usize) -> Result<[u8; N], Unread> {
    let rest = bytes.get(place..).ok_or(Unread)?;
    rest.first_chunk().copied().ok_or(Unread)
}

fn be_32(bytes: &[u8], place: usize) -> Result<u32, Unread> {
    at(bytes, place).map(u32::from_be_bytes)
}

fn be_16(bytes: &[u8], place: usize) -> Result<u32, Unread> {
    at(bytes, place).map(|two| u32::from(u16::from_be_bytes(two)))
}

fn le_16(bytes: &[u8], place: usize) -> Result<u32, Unread> {
    at(bytes, place).map(|two| u32::from(u16::from_le_bytes(two)))
}

fn png(head: &[u8]) -> Size {
    if at(head, 12)? != *b"IHDR" {
        return Ok(None);
    }
    Ok(Some((be_32(head, 16)?, be_32(head, 20)?)))
}

fn gif(head: &[u8]) -> Size {
    Ok(Some((le_16(head, 6)?, le_16(head, 8)?)))
}

fn webp(head: &[u8]) -> Size {
    let kind: [u8; 4] = at(head, 12)?;
    Ok(match &kind {
        b"VP8X" => {
            let side = |place| -> Result<u32, Unread> {
                let [low, middle, high] = at(head, place)?;
                Ok(u32::from_le_bytes([low, middle, high, 0]) + 1)
            };
            Some((side(24)?, side(27)?))
        }
        b"VP8L" => {
            let bits = u32::from_le_bytes(at(head, 21)?);
            Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1))
        }
        // The two highest bits only tell how to enlarge it.
        b"VP8 " => Some((le_16(head, 26)? & 0x3FFF, le_16(head, 28)? & 0x3FFF)),
        _ => None,
    })
}

fn jpeg(head: &[u8]) -> Size {
    let mut place = 2;
    loop {
        let [mark, kind] = at(head, place)?;
        if mark != 0xFF {
            return Ok(None);
        }
        match kind {
            // Fills up.
            0xFF => place += 1,
            // Stand alone.
            0x01 | 0xD0..=0xD8 => place += 2,
            // A frame, which has the size.
            0xC0..=0xCF if ![0xC4, 0xC8, 0xCC].contains(&kind) => {
                return Ok(Some((be_16(head, place + 7)?, be_16(head, place + 5)?)));
            }
            // The picture itself, or its end, without a size before it.
            0xD9 | 0xDA => return Ok(None),
            _ => {
                let len: [u8; 2] = at(head, place + 2)?;
                place += 2 + usize::from(u16::from_be_bytes(len)).max(2);
            }
        }
    }
}

/// A picture of tiles names the size of each and of the whole, so the largest counts.
fn avif(head: &[u8]) -> Size {
    const BOX: &[u8] = b"\0\0\0\x14ispe\0\0\0\0";
    let begin = be_32(head, 0)? as usize;
    let len = be_32(head, begin)? as usize;
    if at(head, begin.saturating_add(4))? != *b"meta" {
        return Ok(None);
    }
    let end = begin.saturating_add(len);
    let meta = head.get(begin..end).ok_or(Unread)?;
    let mut largest = None;
    for (place, window) in meta.windows(BOX.len() + 8).enumerate() {
        if window.starts_with(BOX) {
            let size = (
                be_32(meta, place + BOX.len())?,
                be_32(meta, place + BOX.len() + 4)?,
            );
            let area = |(width, height): (u32, u32)| u64::from(width) * u64::from(height);
            if largest.is_none_or(|before| area(before) < area(size)) {
                largest = Some(size);
            }
        }
    }
    Ok(largest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let sides = [width.to_be_bytes(), height.to_be_bytes()].concat();
        [b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR", &sides[..]].concat()
    }

    #[test]
    fn each_kind_tells_its_size() {
        let jpeg = [
            &b"\xff\xd8\xff\xe0\0\x04ab\xff\xff\xc4\0\x02"[..],
            b"\xff\xc2\0\x11\x08\x01\x00\x02\x00",
        ]
        .concat();
        let whole = b"\0\0\0\x14ispe\0\0\0\0\0\0\x02\0\0\0\x01\0";
        let tile = b"\0\0\0\x14ispe\0\0\0\0\0\0\0\x40\0\0\0\x40";
        let avif = [
            &b"\0\0\0\x10ftypavif\0\0\0\0"[..],
            b"\0\0\0\x34meta\0\0\0\0",
            whole,
            tile,
        ]
        .concat();
        for (media, head) in [
            ("image/png", png_of(512, 256)),
            ("image/gif", b"GIF89a\0\x02\0\x01".to_vec()),
            (
                "image/webp",
                b"RIFF....WEBPVP8X\x0a\0\0\0\0\0\0\0\xff\x01\0\xff\0\0".to_vec(),
            ),
            (
                "image/webp",
                b"RIFF....WEBPVP8 ....\0\0\0\x9d\x01\x2a\0\x42\0\x01".to_vec(),
            ),
            (
                "image/webp",
                [
                    &b"RIFF....WEBPVP8L....\x2f"[..],
                    &(511_u32 | 255 << 14).to_le_bytes(),
                ]
                .concat(),
            ),
            ("image/jpeg", jpeg),
            ("image/avif", avif),
        ] {
            assert_eq!(pixels(media, &head), Pixels::Of(512 * 256), "{media}");
            for cut in 0..head.len() {
                assert_eq!(pixels(media, &head[..cut]), Pixels::Unread, "{media} {cut}");
            }
        }
    }

    #[test]
    fn a_size_that_is_not_told_is_unknown() {
        for (media, head) in [
            ("image/png", &b"\x89PNG\r\n\x1a\nand the rest"[..]),
            ("image/jpeg", b"\xff\xd8 no mark"),
            ("image/jpeg", b"\xff\xd8\xff\xda\0\x02"),
            ("image/webp", b"RIFF....WEBPnone"),
            ("image/avif", b"\0\0\0\x08ftyp\0\0\0\x08mdat"),
            ("application/pdf", b"%PDF-1.7"),
        ] {
            assert_eq!(pixels(media, head), Pixels::Unknown, "{media}");
        }
    }

    #[test]
    fn the_largest_sides_do_not_overflow() {
        let head = png_of(u32::MAX, u32::MAX);
        let Pixels::Of(count) = pixels("image/png", &head) else {
            panic!("it has a size");
        };
        assert!(count > MAX_PIXELS);
        // The first box says it is as long as can be.
        assert_eq!(pixels("image/avif", &[0xFF; 64]), Pixels::Unread);
    }
}
