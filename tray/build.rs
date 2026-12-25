//! Draws the icons: the logo (`web/public/logo.svg`, the one source) with a dot for the state in the
//! bottom right corner, as straight RGBA in every size. Same dot as in Hangar Drive.
//!
//! A build script reports errors to Cargo by panicking; that is the intended interface.

use std::fmt::Write as _;
use std::path::PathBuf;

use resvg::{tiny_skia, usvg};

#[path = "../crates/hangar-backup-protocol/build_info.rs"]
mod build_info;

const LOGO: &str = "../web/public/logo.svg";
/// Name in the code and color of the dot. Green and gray are Hangar Drive's.
const DOTS: [(&str, &str); 6] = [
    ("IDLE", "#8592a3"),
    ("SAVED", "#3fb950"),
    ("MISSING", "#f2c037"),
    ("FAILED", "#ff3b3b"),
    ("RUNNING", "#4d9fff"),
    (PAUSED, "#f2e3c6"),
];
/// Its dot carries two bars, so the color is not the only sign.
const PAUSED: &str = "PAUSED";
/// Left edges of the bars, their width and height, in the logo's units.
const BARS: ([u32; 2], u32, u32) = ([178, 208], 14, 44);
/// The tile of the logo: the ring cuts the dot free from the letter and from any taskbar.
const RING: &str = "#141a24";
/// In the logo's 256 units: at 16 px the dot covers exactly the pixels 10 to 14.
const CENTER: u32 = 200;
const RADIUS: u32 = 40;
const RING_RADIUS: u32 = 64;
/// Below this the small cream mark is only a smudge.
const DETAIL_FROM: u32 = 24;
const DETAIL_FILL: &str = "fill=\"#f2e3c6\"";
const SIZES: [u32; 5] = [16, 20, 24, 32, 44];

fn main() {
    println!("cargo:rerun-if-changed={LOGO}");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../crates/hangar-backup-protocol/build_info.rs");
    println!("cargo:rerun-if-changed=../crates/hangar-backup-protocol/program.ico");
    build_info::link_resources("hangar-backup-tray", "Hangar Backup icon");
    let logo = std::fs::read_to_string(LOGO).expect("the logo can be read");
    let marks = logo.lines().filter(|line| line.contains(DETAIL_FILL));
    assert_eq!(marks.count(), 1, "the logo has its cream mark on one line");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let mut code = String::new();
    for (name, color) in DOTS {
        let _ = writeln!(code, "const {name}: &[(u32, &[u8])] = &[");
        for size in SIZES {
            let file = format!("{name}-{size}.rgba");
            let drawn = draw(&logo, color, size, name == PAUSED);
            std::fs::write(out.join(&file), drawn).expect("OUT_DIR is writable");
            let _ = writeln!(
                code,
                "    ({size}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file}\"))),"
            );
        }
        code.push_str("];\n");
    }
    std::fs::write(out.join("icons.rs"), code).expect("OUT_DIR is writable");
}

fn draw(logo: &str, color: &str, size: u32, bars: bool) -> Vec<u8> {
    let end = logo.rfind("</svg>").expect("the logo is an SVG");
    let lines = logo[..end].lines();
    let mut svg: String = lines
        .filter(|line| size >= DETAIL_FROM || !line.contains(DETAIL_FILL))
        .collect();
    for (radius, color) in [(RING_RADIUS, RING), (RADIUS, color)] {
        let _ = write!(
            svg,
            "<circle cx=\"{CENTER}\" cy=\"{CENTER}\" r=\"{radius}\" fill=\"{color}\"/>"
        );
    }
    if bars {
        let (left, width, height) = BARS;
        let top = CENTER - height / 2;
        for x in left {
            let _ = write!(
                svg,
                "<rect x=\"{x}\" y=\"{top}\" width=\"{width}\" height=\"{height}\" fill=\"{RING}\"/>"
            );
        }
    }
    svg.push_str("</svg>");
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).expect("the icon is valid");
    let mut pixels = tiny_skia::Pixmap::new(size, size).expect("the size is not zero");
    let scale = size as f32 / tree.size().width();
    let scale = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, scale, &mut pixels.as_mut());
    pixels
        .pixels()
        .iter()
        .map(|pixel| pixel.demultiply())
        .flat_map(|color| [color.red(), color.green(), color.blue(), color.alpha()])
        .collect()
}
