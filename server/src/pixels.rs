//! How many pixels a picture has, by its first bytes: a small file may unpack to more than a browser
//! has memory for.

/// Width times height a browser is given to show.
pub const MAX_PIXELS: u64 = 100_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pixels {
    Of(u64),
    /// More of the file has to be read.
    Unread,
    /// The file does not say so where it should, or says there are none.
    Unknown,
    /// Nothing that has pixels, such as a PDF.
    NoPicture,
}

/// What of a picture is kept to find its size. A box or a mark is far smaller.
const MAX_KEPT: usize = 1024 * 1024;

/// Finds the size while the file is read, piece by piece. What stands before it, such as the profile of
/// the colours and what the camera says, is passed over and not kept, however long it is.
pub struct Measure {
    media: &'static str,
    kept: Vec<u8>,
    /// Of what comes next.
    passed_over: usize,
}

impl Measure {
    /// `media`: see [`crate::preview::media_type`].
    pub fn of(media: &'static str) -> Self {
        Self {
            media,
            kept: Vec::new(),
            passed_over: 0,
        }
    }

    /// The next bytes of the file.
    pub fn feed(&mut self, mut piece: &[u8]) -> Pixels {
        loop {
            let over = self.passed_over.min(piece.len());
            self.passed_over -= over;
            piece = &piece[over..];
            let some = piece.len().min(MAX_KEPT - self.kept.len());
            self.kept.extend_from_slice(&piece[..some]);
            piece = &piece[some..];
            match pixels(self.media, &self.kept) {
                Found::Pixels(found) => return found,
                Found::Unread { from: 0 } if piece.is_empty() || some == 0 => {
                    return Pixels::Unread;
                }
                Found::Unread { from } => {
                    self.passed_over = from.saturating_sub(self.kept.len());
                    self.kept.drain(..from.min(self.kept.len()));
                }
            }
        }
    }
}

enum Found {
    Pixels(Pixels),
    /// Not in what there is. What stands before `from` is not needed again, and reading goes on there
    /// as at the beginning of the file.
    Unread {
        from: usize,
    },
}

fn pixels(media: &str, head: &[u8]) -> Found {
    let found = match media {
        "image/png" => png(head),
        "image/gif" => gif(head),
        "image/webp" => webp(head),
        "image/jpeg" => jpeg(head),
        "image/avif" => avif(head),
        _ => return Found::Pixels(Pixels::NoPicture),
    };
    match found {
        // Without a side a browser goes by something else in the file.
        Ok(Some((0, _) | (_, 0)) | None) => Found::Pixels(Pixels::Unknown),
        Ok(Some((width, height))) => {
            Found::Pixels(Pixels::Of(u64::from(width) * u64::from(height)))
        }
        Err(Unread { from }) => Found::Unread { from },
    }
}

struct Unread {
    from: usize,
}
type Size = Result<Option<(u32, u32)>, Unread>;

const ALL_NEEDED: Unread = Unread { from: 0 };

fn at<const N: usize>(bytes: &[u8], place: usize) -> Result<[u8; N], Unread> {
    let rest = bytes.get(place..).ok_or(ALL_NEEDED)?;
    rest.first_chunk().copied().ok_or(ALL_NEEDED)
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
    let canvas = (le_16(head, 6)?, le_16(head, 8)?);
    let [flags] = at(head, 10)?;
    // Behind the head and the colours for all pictures in it.
    let mut place = 13;
    if flags & 0x80 != 0 {
        place += 3 << ((flags & 7) + 1);
    }
    loop {
        match at(head, place)? {
            // The first picture. Browsers enlarge the canvas to it when it does not fit.
            [b','] => {
                let right = le_16(head, place + 1)? + le_16(head, place + 5)?;
                let bottom = le_16(head, place + 3)? + le_16(head, place + 7)?;
                return Ok(Some((canvas.0.max(right), canvas.1.max(bottom))));
            }
            // Something else, in pieces that each say how long they are. An empty one is the last.
            [b'!'] => {
                place += 2;
                loop {
                    let [len] = at(head, place)?;
                    place += 1 + usize::from(len);
                    if len == 0 {
                        break;
                    }
                }
            }
            _ => return Ok(None),
        }
    }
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

/// Goes from mark to mark as the browsers do, which pass over what stands between two.
fn jpeg(head: &[u8]) -> Size {
    let mut place = 0;
    loop {
        let from = |_| Unread { from: place };
        let [mark, kind] = at(head, place).map_err(from)?;
        if mark != 0xFF {
            place += 1;
            continue;
        }
        match kind {
            // Fills up.
            0xFF => place += 1,
            // No mark, or one that stands alone.
            0x00 | 0x01 | 0xD0..=0xD8 => place += 2,
            // A frame, which has the size.
            0xC0..=0xCF if ![0xC4, 0xC8, 0xCC].contains(&kind) => {
                let height = be_16(head, place + 5).map_err(from)?;
                return Ok(Some((be_16(head, place + 7).map_err(from)?, height)));
            }
            // The picture itself, or its end, without a size before it.
            0xD9 | 0xDA => return Ok(None),
            _ => {
                let len = be_16(head, place + 2).map_err(from)? as usize;
                place += 2 + len.max(2);
            }
        }
    }
}

/// A picture of tiles names the size of each and of the whole, so the largest counts.
fn avif(head: &[u8]) -> Size {
    const SIZE: &[u8] = b"\0\0\0\x14ispe\0\0\0\0";
    let mut place = 0;
    loop {
        let from = |_| Unread { from: place };
        let kind: [u8; 4] = at(head, place.saturating_add(4)).map_err(from)?;
        let (begin, len) = match be_32(head, place).map_err(from)? {
            // Up to the end of the file, so no other box follows.
            0 => return Ok(None),
            1 => {
                let len = at(head, place.saturating_add(8)).map_err(from)?;
                (16, u64::from_be_bytes(len))
            }
            len => (8, u64::from(len)),
        };
        if len < begin {
            return Ok(None);
        }
        let end = place.saturating_add(usize::try_from(len).unwrap_or(usize::MAX));
        if kind != *b"meta" {
            place = end;
            continue;
        }
        let meta = head.get(place..end).ok_or(Unread { from: place })?;
        let mut largest = None;
        for (place, window) in meta.windows(SIZE.len() + 8).enumerate() {
            if window.starts_with(SIZE) {
                let size = (
                    be_32(meta, place + SIZE.len())?,
                    be_32(meta, place + SIZE.len() + 4)?,
                );
                let area = |(width, height): (u32, u32)| u64::from(width) * u64::from(height);
                if largest.is_none_or(|before| area(before) < area(size)) {
                    largest = Some(size);
                }
            }
        }
        return Ok(largest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All at once, and in pieces of any length.
    fn pixels(media: &'static str, file: &[u8]) -> Pixels {
        let found = Measure::of(media).feed(file);
        for len in [1, 7, 1000] {
            let mut measure = Measure::of(media);
            let mut pieces = file.chunks(len).map(|piece| measure.feed(piece));
            let ended = pieces.find(|found| *found != Pixels::Unread);
            assert_eq!(ended.unwrap_or(Pixels::Unread), found, "{media} by {len}");
        }
        found
    }

    fn segment(kind: u8, len: u16) -> Vec<u8> {
        let mut segment = vec![0xFF, kind];
        segment.extend(len.to_be_bytes());
        // With bytes in it that look like a frame of another size.
        let fill = b"\xff\xc0\0\x11\x08\0\x01\0\x01".iter().cycle();
        segment.extend(fill.take(usize::from(len) - 2));
        segment
    }

    const FRAME: &[u8] = b"\xff\xc2\0\x11\x08\x0b\xb8\x0f\xa0\x03";

    /// A camera writes up to 64 KiB of Exif with a small picture in it, an editor a profile for
    /// printing in many segments, and some phones megabytes of depth.
    #[test]
    fn whatever_stands_before_the_size_of_a_photo_is_passed_over() {
        let photos = [
            [segment(0xE0, 16), segment(0xE1, 0xFFFF)].concat(),
            [vec![segment(0xE1, 0xFFFF)], vec![segment(0xE2, 0xFFFF); 45]]
                .concat()
                .concat(),
            [vec![segment(0xE1, 0xFFFF); 100], vec![segment(0xDB, 132)]]
                .concat()
                .concat(),
            // Sloppy ones, which browsers show.
            [
                segment(0xE1, 9000),
                b"\0\0\xff\0 \xff\xff".to_vec(),
                segment(0xFE, 2),
            ]
            .concat(),
        ];
        for before in photos {
            let photo = [b"\xff\xd8", &before[..], FRAME].concat();
            assert_eq!(pixels("image/jpeg", &photo), Pixels::Of(4000 * 3000));
        }
    }

    #[test]
    fn pictures_with_long_profiles_tell_their_size_too() {
        // A PNG and a WebP have it in front of the profile.
        let png = [png_of(4000, 3000), vec![7; 3 << 20]].concat();
        assert_eq!(pixels("image/png", &png), Pixels::Of(4000 * 3000));
        let webp = b"RIFF....WEBPVP8X\x0a\0\0\0\x2c\0\0\0\x9f\x0f\0\xb7\x0b\0ICCP";
        let webp = [&webp[..], &[7; 700_000]].concat();
        assert_eq!(pixels("image/webp", &webp), Pixels::Of(4000 * 3000));
        // An AVIF has it in the same box, or everything else in front of both.
        let size = [
            &b"\0\0\0\x14ispe\0\0\0\0"[..],
            &4000_u32.to_be_bytes(),
            &3000_u32.to_be_bytes(),
        ];
        let meta = [&[0; 4][..], &[7; 700_000], &size.concat()].concat();
        let boxed = |kind: &[u8], content: &[u8]| {
            let len = u32::try_from(content.len() + 8).unwrap().to_be_bytes();
            [&len, kind, content].concat()
        };
        let ftyp = boxed(b"ftyp", b"avif\0\0\0\0");
        let long = [
            &b"\0\0\0\x01mdat\0\0\0\0\0\x20\0\x10"[..],
            &vec![7; 2 << 20],
        ]
        .concat();
        let meta = boxed(b"meta", &meta);
        for file in [
            [&ftyp[..], &meta].concat(),
            [
                &ftyp[..],
                &boxed(b"free", &[]),
                &boxed(b"mdat", &vec![7; 3 << 20]),
                &meta,
            ]
            .concat(),
            [&ftyp[..], &long, &meta].concat(),
        ] {
            assert_eq!(pixels("image/avif", &file), Pixels::Of(4000 * 3000));
        }
    }

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let sides = [width.to_be_bytes(), height.to_be_bytes()].concat();
        [b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR", &sides[..]].concat()
    }

    /// The canvas, what stands before the first picture, and that picture.
    fn gif_of(canvas: (u16, u16), before: &[u8], picture: (u16, u16)) -> Vec<u8> {
        let sides =
            |(width, height): (u16, u16)| [width.to_le_bytes(), height.to_le_bytes()].concat();
        // With four colours, which look like a picture.
        [
            &b"GIF89a"[..],
            &sides(canvas),
            b"\x81\0\0",
            &[b','; 12],
            before,
            b",\0\0\0\0",
            &sides(picture),
        ]
        .concat()
    }

    #[test]
    fn a_gif_is_as_large_as_its_first_picture() {
        let bomb = gif_of((1, 1), &[], (12_000, 12_000));
        assert_eq!(pixels("image/gif", &bomb), Pixels::Of(144_000_000));
        // An animated one: how often it runs, a remark and how long each picture stays.
        let before = b"!\xff\x0bNETSCAPE2.0\x03\x01\0\0\0!\xfe\x02,,\x01,\0!\xf9\x04\0\x0a\0\0\0";
        let animated = gif_of((640, 480), before, (300, 200));
        assert_eq!(pixels("image/gif", &animated), Pixels::Of(640 * 480));
        // Without a canvas browsers take the size of the picture.
        let bare = gif_of((0, 0), &[], (300, 200));
        assert_eq!(pixels("image/gif", &bare), Pixels::Of(300 * 200));
        // Pushed to the side it needs the way there too.
        let mut pushed = gif_of((1, 1), &[], (300, 200));
        let place = pushed.len() - 8;
        pushed[place..place + 4].copy_from_slice(&[0xFF; 4]);
        assert_eq!(
            pixels("image/gif", &pushed),
            Pixels::Of((65_535 + 300) * (65_535 + 200))
        );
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
            ("image/gif", gif_of((512, 256), &[], (512, 256))),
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
            (
                "image/png",
                b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\0\0\0\0\x01",
            ),
            // No picture in it, one without a side, and something no browser knows.
            ("image/gif", b"GIF89a\0\x02\0\x01\0\0\0;"),
            ("image/gif", b"GIF89a\0\0\0\0\0\0\0,\0\0\0\0\0\0\x01\0"),
            ("image/gif", b"GIF89a\0\x02\0\x01\0\0\0?"),
            ("image/jpeg", b"\xff\xd8\xff\xda\0\x02"),
            ("image/jpeg", b"\xff\xd8\xff\xd9"),
            ("image/jpeg", b"\xff\xd8\xff\xc0\0\x11\x08\0\0\xff\xff\x03"),
            ("image/webp", b"RIFF....WEBPnone"),
            ("image/avif", b"\0\0\0\x08ftyp\0\0\0\0mdat"),
            ("image/avif", b"\0\0\0\x08ftyp\0\0\0\x07mdat"),
            ("image/avif", b"\0\0\0\x08ftyp\0\0\0\x0cmeta\0\0\0\0"),
        ] {
            assert_eq!(pixels(media, head), Pixels::Unknown, "{media}");
        }
        let unread = pixels("image/jpeg", b"\xff\xd8 no mark");
        assert_eq!(unread, Pixels::Unread);
        assert_eq!(pixels("application/pdf", b"%PDF-1.7"), Pixels::NoPicture);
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
