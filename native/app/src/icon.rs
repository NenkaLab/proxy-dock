//! The app icon (icon.svg at the project root: a blue square with round corners, three bars on a dock), drawn here for the tray
//! and for the exe files' .ico (`cargo run -p routedock --example make_ico` writes app/icons/routedock.ico).

/// the sizes in an .ico
pub const SIZES: &[u32] = &[16, 20, 24, 32, 40, 48, 64, 256];

/// size x size RGBA (straight alpha), drawn with anti-aliasing
pub fn rgba(size: u32) -> Vec<u8> {
    rgba_look(size, "ok")
}

/// The icon in a look. The tray's say the state of the app: "ok" (blue), "updating" (orange, a down arrow in a white
/// badge), "off" (grey: switched off on purpose), "error" (red, "!" in a white badge: a card stopped with an error).
/// The others are RouteDock.exe's further icons (`routedock_core::progicon::ICONS`): what stands on the dock tells a
/// desktop shortcut's switch, card or routine and the kind of a RouteDock file, on and off also without their colours.
pub fn rgba_look(size: u32, look: &str) -> Vec<u8> {
    let straight = |p: &tiny_skia::PremultipliedColorU8| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    };
    pixmap(size, look).pixels().iter().flat_map(straight).collect()
}

type Rgb = (u8, u8, u8);
const BARS: Rgb = (0xD9, 0xD9, 0xD9);

/// Draws in units of icon.svg, which is 163 wide.
struct Pen {
    map: tiny_skia::Pixmap,
    to: tiny_skia::Transform,
}

impl Pen {
    fn fill(&mut self, path: Option<tiny_skia::Path>, (r, g, b): Rgb) {
        let mut paint = tiny_skia::Paint { anti_alias: true, ..Default::default() };
        paint.set_color_rgba8(r, g, b, 255);
        if let Some(path) = path {
            self.map.fill_path(&path, &paint, tiny_skia::FillRule::Winding, self.to, None);
        }
    }

    /// a rounded rectangle (cubic corners)
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgb) {
        let c = r * 0.552_284_8;
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(x + r, y);
        pb.line_to(x + w - r, y);
        pb.cubic_to(x + w - r + c, y, x + w, y + r - c, x + w, y + r);
        pb.line_to(x + w, y + h - r);
        pb.cubic_to(x + w, y + h - r + c, x + w - r + c, y + h, x + w - r, y + h);
        pb.line_to(x + r, y + h);
        pb.cubic_to(x + r - c, y + h, x, y + h - r + c, x, y + h - r);
        pb.line_to(x, y + r);
        pb.cubic_to(x, y + r - c, x + r - c, y, x + r, y);
        pb.close();
        self.fill(pb.finish(), color);
    }

    fn disc(&mut self, x: f32, y: f32, r: f32, color: Rgb) {
        self.fill(tiny_skia::PathBuilder::from_circle(x, y, r), color);
    }

    /// lines through `points`, `width` wide with round ends and corners; closed: the area too
    fn lines(&mut self, points: &[(f32, f32)], width: f32, closed: bool) {
        let mut pb = tiny_skia::PathBuilder::new();
        for (i, (x, y)) in points.iter().enumerate() {
            if i == 0 { pb.move_to(*x, *y) } else { pb.line_to(*x, *y) }
        }
        if closed {
            pb.close();
        }
        let Some(path) = pb.finish() else { return };
        let mut paint = tiny_skia::Paint { anti_alias: true, ..Default::default() };
        paint.set_color_rgba8(BARS.0, BARS.1, BARS.2, 255);
        let (line_cap, line_join) = (tiny_skia::LineCap::Round, tiny_skia::LineJoin::Round);
        let stroke = tiny_skia::Stroke { width, line_cap, line_join, ..Default::default() };
        self.map.stroke_path(&path, &paint, &stroke, self.to, None);
        if closed {
            self.fill(Some(path), BARS);
        }
    }

    /// The square, or a sheet of paper with its corner folded for a file. (Each corner is one curve that is straight
    /// where it leaves the sides, so that no bend is seen there.)
    fn ground(&mut self, sheet: bool, color: Rgb) {
        // (the square's corners are as round as an arc of about 27 units)
        let (l, r, c, fold) = if sheet { (16.0, 147.0, 44.0, 44.0) } else { (0.0, 163.0, 64.0, 0.0) };
        let end = 163.0;
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(l + c, 0.0);
        if sheet {
            pb.line_to(r - fold, 0.0);
            pb.line_to(r, fold);
        } else {
            pb.line_to(r - c, 0.0);
            pb.cubic_to(r, 0.0, r, 0.0, r, c);
        }
        pb.line_to(r, end - c);
        pb.cubic_to(r, end, r, end, r - c, end);
        pb.line_to(l + c, end);
        pb.cubic_to(l, end, l, end, l, end - c);
        pb.line_to(l, c);
        pb.cubic_to(l, 0.0, l, 0.0, l + c, 0.0);
        pb.close();
        self.fill(pb.finish(), color);
        if sheet {
            let light = |v: u8| v + ((255 - v) as f32 * 0.55) as u8;
            let mut pb = tiny_skia::PathBuilder::new();
            pb.move_to(r - fold, 0.0);
            pb.line_to(r, fold);
            pb.line_to(r - fold + 16.0, fold);
            pb.cubic_to(r - fold, fold, r - fold, fold, r - fold, fold - 16.0);
            pb.close();
            self.fill(pb.finish(), (light(color.0), light(color.1), light(color.2)));
        }
    }

    /// What stands on the dock; `ground` is the colour behind it.
    fn sign(&mut self, look: &str, ground: Rgb) {
        match look {
            // the knob at the right, or an outline with it at the left
            "switch_on" => {
                self.rect(32.0, 42.0, 100.0, 54.0, 27.0, BARS);
                self.disc(105.0, 69.0, 18.0, ground);
            }
            "switch_off" => {
                self.rect(32.0, 42.0, 100.0, 54.0, 27.0, BARS);
                self.rect(41.0, 51.0, 82.0, 36.0, 18.0, ground);
                self.disc(60.0, 69.0, 11.0, BARS);
            }
            // runs, or stands still
            "card_on" => self.lines(&[(68.0, 46.0), (68.0, 88.0), (103.0, 67.0)], 23.0, true),
            "card_off" => self.rect(55.0, 40.0, 54.0, 54.0, 9.0, BARS),
            // (the bolt of the app's routines)
            "routine" => {
                let bolt = [(91.0, 34.0), (54.0, 73.0), (78.0, 73.0), (72.0, 98.0), (110.0, 60.0), (86.0, 60.0)];
                self.lines(&bolt, 5.0, true);
            }
            // a board: blocks with their links
            "profile" => {
                for y in [48.0, 88.0] {
                    self.lines(&[(51.0, 68.0), (113.0, y)], 8.0, false);
                }
                self.rect(34.0, 52.0, 34.0, 32.0, 8.0, BARS);
                self.rect(96.0, 34.0, 34.0, 28.0, 8.0, BARS);
                self.rect(96.0, 74.0, 34.0, 26.0, 8.0, BARS);
            }
            // copies
            "prefab" => {
                self.rect(44.0, 34.0, 48.0, 48.0, 9.0, BARS);
                self.rect(63.0, 47.0, 60.0, 59.0, 14.0, ground);
                self.rect(70.0, 54.0, 46.0, 46.0, 9.0, BARS);
            }
            _ => {
                for (x, y, h) in [(104.0, 65.0, 35.0), (72.0, 49.0, 51.0), (40.0, 37.0, 63.0)] {
                    self.rect(x, y, 20.0, h, 6.0, BARS);
                    // (a snippet is one part of the whole)
                    if look == "snippet" && x > 40.0 {
                        self.rect(x + 5.0, y + 5.0, 10.0, h - 10.0, 2.0, ground);
                    }
                }
            }
        }
    }
}

pub(crate) fn pixmap(size: u32, look: &str) -> tiny_skia::Pixmap {
    use tiny_skia::{PathBuilder, Pixmap, Rect, Transform};
    let k = size as f32 / 163.0;
    let mut pen = Pen { map: Pixmap::new(size, size).unwrap(), to: Transform::from_scale(k, k) };
    let (ground, sheet) = match look {
        "updating" => ((0xE8, 0x71, 0x0A), false),
        "off" => ((0x6E, 0x6E, 0x6E), false),
        "error" | "switch_off" | "card_off" => ((0xC4, 0x2B, 0x1C), false),
        "switch_on" | "card_on" => ((0x10, 0x7C, 0x41), false),
        "settings" => ((0x5B, 0x4B, 0xC4), true),
        "profile" => ((0x00, 0x83, 0x8F), true),
        "snippet" => ((0xA8, 0x62, 0x00), true),
        "prefab" => ((0xB0, 0x30, 0x7E), true),
        _ => ((0x00, 0x78, 0xD4), false),
    };
    pen.ground(sheet, ground);
    if sheet {
        // (smaller, and lower: clear of the fold)
        pen.to = pen.to.pre_concat(Transform::from_row(0.8, 0.0, 0.0, 0.8, 16.0, 34.0));
    }
    pen.sign(look, ground);
    // the dock
    pen.rect(24.0, 106.0, 116.0, 20.0, 6.0, BARS);
    // the badge: a white disc at the bottom right, the sign in the background's colour
    if look == "updating" || look == "error" {
        let (cx, cy, r) = (163.0 * 0.74, 163.0 * 0.74, 163.0 * 0.26);
        pen.disc(cx, cy, r, (0xFF, 0xFF, 0xFF));
        let mut pb = PathBuilder::new();
        if look == "error" {
            // "!": a bar and a dot
            pb.push_rect(Rect::from_xywh(cx - r * 0.15, cy - r * 0.62, r * 0.3, r * 0.75).unwrap());
            pb.push_circle(cx, cy + r * 0.45, r * 0.17);
        } else {
            // a down arrow: a shaft and a head
            pb.push_rect(Rect::from_xywh(cx - r * 0.14, cy - r * 0.6, r * 0.28, r * 0.6).unwrap());
            pb.move_to(cx - r * 0.5, cy - r * 0.05);
            pb.line_to(cx + r * 0.5, cy - r * 0.05);
            pb.line_to(cx, cy + r * 0.6);
            pb.close();
        }
        pen.fill(pb.finish(), ground);
    }
    pen.map
}

/// A Windows .ico holding the icon in this look at each of `sizes` (32-bit BGRA bitmaps; 256 and more as PNG)
pub fn ico(sizes: &[u32], look: &str) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&s| {
            if s >= 256 {
                return png_look(s, look);
            }
            let px = rgba_look(s, look);
            let mut dib = Vec::new();
            // BITMAPINFOHEADER: the height counts the colour rows and the mask rows
            for v in [40u32, s, s * 2] {
                dib.extend_from_slice(&v.to_le_bytes());
            }
            dib.extend_from_slice(&1u16.to_le_bytes());
            dib.extend_from_slice(&32u16.to_le_bytes());
            dib.extend_from_slice(&[0u8; 24]);
            // colour rows bottom-up, BGRA
            for y in (0..s).rev() {
                for x in 0..s {
                    let i = ((y * s + x) * 4) as usize;
                    dib.extend_from_slice(&[px[i + 2], px[i + 1], px[i], px[i + 3]]);
                }
            }
            // the AND mask (1: see-through; for what does not know alpha), rows padded to 4 bytes
            for y in (0..s).rev() {
                let mut row = vec![0u8; (s.div_ceil(32) * 4) as usize];
                for x in (0..s).filter(|x| px[((y * s + x) * 4 + 3) as usize] < 128) {
                    row[(x / 8) as usize] |= 0x80 >> (x % 8);
                }
                dib.extend(row);
            }
            dib
        })
        .collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&s, img) in sizes.iter().zip(&images) {
        let d = if s >= 256 { 0 } else { s as u8 };
        out.extend_from_slice(&[d, d, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in images {
        out.extend_from_slice(&img);
    }
    out
}

/// The icon as a PNG of `size` x `size` (for the Linux and macOS packages' icons)
pub fn png(size: u32) -> Vec<u8> {
    png_look(size, "ok")
}

fn png_look(size: u32, look: &str) -> Vec<u8> {
    use std::io::Write;
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut crc = flate2::Crc::new();
        for part in [&kind[..], data] {
            crc.update(part);
            out.extend_from_slice(part);
        }
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }
    // the rows, each after its filter byte (0: none)
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    for row in rgba_look(size, look).chunks((size * 4) as usize) {
        z.write_all(&[0]).and_then(|()| z.write_all(row)).expect("into memory");
    }
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = size.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z.finish().expect("into memory"));
    chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn png_is_well_formed() {
        let p = super::png(16);
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&p[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(p[16..20].try_into().unwrap()), 16);
        assert!(p.ends_with(&[0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82]));
    }

    #[test]
    fn ico_has_every_size() {
        let ico = super::ico(&[16, 32, 256], "ok");
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 3, 0]);
        // the first image starts after the header and three entries
        assert_eq!(u32::from_le_bytes(ico[18..22].try_into().unwrap()), 6 + 48);
        let px = super::rgba(32);
        assert_eq!(px.len(), 32 * 32 * 4);
        // the corner is cut round, the middle of a side is the blue background
        assert_eq!(px[3], 0);
        assert_eq!(&px[64..68], &[0x00, 0x78, 0xD4, 0xFF]);
        assert_eq!(&super::rgba_look(32, "error")[64..68], &[0xC4, 0x2B, 0x1C, 0xFF]);
    }

    /// Every further icon has its own drawing, its file, and its number in the exe; setup gives the files theirs.
    #[test]
    fn the_programs_further_icons() {
        use routedock_core::progicon::{ICONS, icon_number};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let rc = std::fs::read_to_string(root.join("app.rc")).unwrap();
        let mut drawn = vec![super::rgba(48)];
        for (number, look) in ICONS {
            assert!(rc.contains(&format!("{number} ICON \"icons/{look}.ico\"")), "{look}");
            // (they are made on Windows; another processor may round a pixel differently)
            let ico = super::ico(super::SIZES, look);
            assert!(
                !cfg!(windows) || std::fs::read(root.join(format!("icons/{look}.ico"))).unwrap() == ico,
                "run make_ico: {look}"
            );
            let px = super::rgba_look(48, look);
            assert!(!drawn.contains(&px), "{look}");
            drawn.push(px);
        }
        let setup = std::fs::read_to_string(root.join("../../tools/RouteDock.iss")).unwrap();
        for kind in routedock_core::setfile::Content::ALL {
            let line = format!(r#"{{app}}\RouteDock.exe"",{}""#, icon_number(kind.key()));
            assert!(setup.contains(&line), "{line}");
        }
    }
}
