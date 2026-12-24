//! Makes `assets/rustyfiles.ico` and `assets/rustyfiles.png` from the two logo SVGs: `cargo run -p rf-app --example make_icon`.
//! Every size is drawn from the vector; 16 to 24 px use the small version. Sizes under 256 px are stored as plain bitmaps, which
//! every reader of icons takes, and 256 px as a PNG.
use resvg::{tiny_skia, usvg};

fn draw(svg: &str, px: u32) -> tiny_skia::Pixmap {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).expect("svg");
    let mut pix = tiny_skia::Pixmap::new(px, px).expect("pixmap");
    let s = px as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(s, s), &mut pix.as_mut());
    pix
}

fn png(pix: &tiny_skia::Pixmap) -> Vec<u8> {
    let rgba: Vec<u8> = pix.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_raw(pix.width(), pix.height(), rgba).unwrap().write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A 32-bit bitmap as an icon holds it: twice the height in the header, bottom row first, then an empty mask.
fn bitmap(pix: &tiny_skia::Pixmap) -> Vec<u8> {
    let (w, h) = (pix.width(), pix.height());
    let mut out = Vec::new();
    for v in [40u32, w, h * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    for y in (0..h).rev() {
        for x in 0..w {
            let c = pix.pixel(x, y).unwrap().demultiply();
            out.extend([c.blue(), c.green(), c.red(), c.alpha()]);
        }
    }
    out.resize(out.len() + (w.div_ceil(32) * 4 * h) as usize, 0);
    out
}

fn main() {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let read = |n: &str| std::fs::read_to_string(assets.join(n)).unwrap();
    let (big, small) = (read("rustyfiles.svg"), read("rustyfiles-small.svg"));
    let images: Vec<(u32, Vec<u8>)> = [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256]
        .into_iter()
        .map(|px| {
            let pix = draw(if px <= 24 { &small } else { &big }, px);
            (px, if px == 256 { png(&pix) } else { bitmap(&pix) })
        })
        .collect();
    let mut ico = Vec::new();
    for v in [0u16, 1, images.len() as u16] {
        ico.extend(v.to_le_bytes());
    }
    let mut at = 6 + 16 * images.len() as u32;
    for (px, data) in &images {
        let side = (*px % 256) as u8;
        ico.extend([side, side, 0, 0, 1, 0, 32, 0]);
        ico.extend((data.len() as u32).to_le_bytes());
        ico.extend(at.to_le_bytes());
        at += data.len() as u32;
    }
    for (_, data) in &images {
        ico.extend(data);
    }
    std::fs::write(assets.join("rustyfiles.ico"), ico).unwrap();
    std::fs::write(assets.join("rustyfiles.png"), png(&draw(&big, 256))).unwrap();
}
