//! Standalone Mods renderer. Its palette follows the modern settings UI.

use std::{collections::HashMap, ffi::c_void, sync::Arc};

use windows_sys::Win32::{Foundation::SIZE, Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush,
    GetTextExtentPoint32W, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
}};

use super::{CATALOG, Screen};

type Rgb = (u8, u8, u8);

const PLUM_TL: Rgb = (0x5A, 0x2E, 0x63);
const PLUM_BL: Rgb = (0x45, 0x24, 0x56);
const PLUM_TR: Rgb = (0x92, 0x4D, 0x8A);
const PLUM_BR: Rgb = (0x5B, 0x25, 0x65);
const WHITE: Rgb = (0xFF, 0xFF, 0xFF);
const IVORY: Rgb = (0xFB, 0xF3, 0xED);
const LILAC: Rgb = (0xD5, 0xA2, 0xD4);
const INK: Rgb = (0x24, 0x00, 0x38);
const PINK: Rgb = (0xFD, 0x74, 0xAF);
const DIM: Rgb = (0xB8, 0x9C, 0xC0);

const TITLE_FACE: &str = "Bahnschrift SemiBold Condensed";
const HEAD_FACE: &str = "Bahnschrift SemiBold Condensed";
const BODY_FACE: &str = "Verdana";
const CHINESE_FACE: &str = "Microsoft YaHei UI";

type Font = (&'static str, u32, i32);

/// A DIB section to paint on: shapes into its pixels, text with GDI as it
/// comes (GDI leaves the alpha byte of the pixels it touched at 0, which
/// [`Canvas::finish`] makes solid).
struct Canvas {
    dc: *mut c_void,
    bitmap: *mut c_void,
    old: *mut c_void,
    bits: *mut u8,
    w: i32,
    h: i32,
    fonts: HashMap<Font, *mut c_void>,
    chinese: bool,
}

impl Canvas {
    fn new(w: u32, h: u32, chinese: bool) -> Option<Canvas> {
        let size = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        if size > isize::MAX as usize { return None; }
        let (w, h) = (i32::try_from(w).ok()?, i32::try_from(h).ok()?);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: a DC and a DIB section of our own, released in `drop`.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old = if bitmap.is_null() || bits.is_null() { std::ptr::null_mut() } else { SelectObject(dc, bitmap) };
            if old.is_null() || old as isize == -1 {
                if !bitmap.is_null() { DeleteObject(bitmap); }
                DeleteDC(dc);
                return None;
            }
            SetBkMode(dc, TRANSPARENT as i32);
            Some(Canvas { dc, bitmap, old, bits: bits.cast(), w, h, fonts: HashMap::new(), chinese })
        }
    }

    fn px(&mut self) -> &mut [u8] {
        // SAFETY: the DIB section's pixels, 4 bytes each, ours while the canvas lives; GDI's
        // drawing so far is finished first.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.w as usize * self.h as usize * 4)
        }
    }

    fn font(&mut self, (face, px, weight): Font) -> *mut c_void {
        let face = if self.chinese { CHINESE_FACE } else { face };
        *self.fonts.entry((face, px, weight)).or_insert_with(|| {
            let name: Vec<u16> = face.encode_utf16().chain([0]).collect();
            // SAFETY: a font of our own, deleted in `drop`.
            unsafe { CreateFontW(-(px as i32), 0, 0, 0, weight, 0, 0, 0, u32::from(DEFAULT_CHARSET), 0, 0, u32::from(ANTIALIASED_QUALITY), 0, name.as_ptr()) }
        })
    }

    fn width(&mut self, text: &str, font: Font) -> f32 {
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        // SAFETY: our DC and font; the text and size are ours.
        unsafe {
            SelectObject(self.dc, f);
            GetTextExtentPoint32W(self.dc, wide.as_ptr(), wide.len() as i32, &mut size);
        }
        size.cx as f32
    }

    /// Text at `x` with its middle at `mid`.
    fn text(&mut self, x: f32, mid: f32, text: &str, font: Font, (r, g, b): Rgb) {
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let top = mid - font.1 as f32 * if font.0 == BODY_FACE { 0.70 } else { 0.62 };
        // SAFETY: our DC and font; the text is ours.
        unsafe {
            SelectObject(self.dc, f);
            SetTextColor(self.dc, u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
            TextOutW(self.dc, x.round() as i32, top.round() as i32, wide.as_ptr(), wide.len() as i32);
        }
    }

    /// `text` cut with "…" to fit `room`.
    fn fitted(&mut self, text: &str, font: Font, room: f32) -> String {
        if self.width(text, font) <= room {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        for n in (0..chars.len()).rev() {
            let cut = chars[..n].iter().collect::<String>().trim_end().to_owned() + "…";
            if self.width(&cut, font) <= room {
                return cut;
            }
        }
        String::new()
    }

    fn fitted_path(&mut self, path: &str, font: Font, room: f32) -> String {
        if self.width(path, font) <= room {
            return path.to_owned();
        }
        let chars: Vec<char> = path.chars().collect();
        for n in (0..chars.len()).rev() {
            let (start, end) = (n / 3, n - n / 3);
            let cut: String = chars[..start].iter().chain(&['…']).chain(&chars[chars.len() - end..]).collect();
            if self.width(&cut, font) <= room {
                return cut;
            }
        }
        String::new()
    }

    /// `text` broken into lines no wider than `room`.
    fn wrap(&mut self, text: &str, font: Font, room: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        let cjk = text.chars().any(|c| larp_core::i18n::char_width(c) > 1);
        let pieces: Vec<String> =
            if cjk { text.chars().map(String::from).collect() } else { text.split_whitespace().map(|w| format!("{w} ")).collect() };
        for p in pieces {
            let next = format!("{line}{p}");
            if !line.is_empty() && self.width(next.trim_end(), font) > room {
                lines.push(line.trim_end().to_owned());
                line = p;
            } else {
                line = next;
            }
        }
        if !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
        }
        lines
    }

    fn fill(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, (r, g, b): Rgb) {
        let w = self.w as usize;
        let (x0, x1) = ((x0.round() as usize).min(w), (x1.round() as usize).min(w));
        if x0 >= x1 { return; }
        let (y0, y1) = ((y0.round() as usize).min(self.h as usize), (y1.round() as usize).min(self.h as usize));
        let pixels = self.px();
        for y in y0..y1 {
            for px in pixels[(y * w + x0) * 4..(y * w + x1) * 4].chunks_exact_mut(4) {
                px.copy_from_slice(&[b, g, r, 255]);
            }
        }
    }

    fn capsule(&mut self, x: f32, y: f32, w: f32, h: f32, (r, g, b): Rgb) {
        let radius = h / 2.0;
        let stride = self.w as usize;
        let height = self.h as usize;
        let pixels = self.px();
        for j in (y.floor().max(0.0) as usize)..((y + h).ceil() as usize).min(height) {
            for i in (x.floor().max(0.0) as usize)..((x + w).ceil() as usize).min(stride) {
                let cx = (i as f32 + 0.5).clamp(x + radius, x + w - radius);
                let d = (i as f32 + 0.5 - cx).hypot(j as f32 + 0.5 - (y + radius));
                let coverage = (radius + 0.5 - d).clamp(0.0, 1.0);
                let pixel = &mut pixels[(j * stride + i) * 4..][..4];
                pixel[0] = mix(pixel[0], b, coverage);
                pixel[1] = mix(pixel[1], g, coverage);
                pixel[2] = mix(pixel[2], r, coverage);
                pixel[3] = 255;
            }
        }
    }

    /// The picture as RGBA: GDI's letters (alpha left at 0) made solid.
    fn finish(mut self) -> Vec<[u8; 4]> {
        self.px().chunks_exact(4).map(|p| [p[2], p[1], p[0], if p[3] == 0 { 255 } else { p[3] }]).collect()
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: objects created by `new` and `font`, deselected before deletion.
        unsafe {
            SelectObject(self.dc, self.old);
            for &f in self.fonts.values() {
                DeleteObject(f);
            }
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn mix(a: u8, b: u8, t: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round().clamp(0.0, 255.0) as u8
}

fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    (mix(a.0, b.0, t), mix(a.1, b.1, t), mix(a.2, b.2, t))
}


struct Row {
    name: String,
    path: String,
    status: &'static str,
    enabled: bool,
    available: bool,
    managed: bool,
}

struct Picture {
    rows: Vec<Row>,
    folders: Vec<(String, String)>,
    cursor: usize,
    tag: &'static str,
    note: Option<String>,
    can_toggle: bool,
    pad: bool,
}

pub(super) fn show(screen: &Screen, pad: bool) {
    let text = |key| larp_core::i18n::text_for(screen.language, key);
    let catalog = CATALOG.lock().unwrap_or_else(|e| e.into_inner());
    let picture = Picture {
        rows: catalog.entries.iter().map(|entry| Row {
            name: entry.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            path: entry.shown_path.clone(),
            status: entry.status,
            enabled: catalog.enabled(&entry.path),
            available: entry.available,
            managed: entry.managed,
        }).collect(),
        folders: catalog.searched.iter().filter(|(_, explicit, readable)| *explicit || *readable)
            .map(|(path, explicit, readable)| {
                let label = if !*readable { format!("LARP_MODS_DIR ({})", text("mods.unavailable")) }
                    else if *explicit { "LARP_MODS_DIR".into() } else { String::new() };
                (path.clone(), label)
            }).collect(),
        cursor: screen.cursor,
        tag: screen.language,
        note: screen.note.clone()
            .or_else(|| catalog.error.as_ref().map(|error| format!("{}: {error}", text("mods.read_error"))))
            .or_else(|| catalog.blocked.then(|| "LARP_NO_MODS=1".into())),
        can_toggle: !catalog.blocked && catalog.error.is_none(),
        pad,
    };
    drop(catalog);
    larp_gpu::overlay::show_painted(Arc::new(move |w, h| paint(&picture, w, h)));
}

fn paint(p: &Picture, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 64 || h < 36 { return None; }
    let mut c = Canvas::new(w, h, p.tag.starts_with("zh"))?;
    let scale = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    let x = |n: f32| (w as f32 - 1920.0 * scale) / 2.0 + n * scale;
    let y = |n: f32| (h as f32 - 1080.0 * scale) / 2.0 + n * scale;
    let text = |key| larp_core::i18n::text_for(p.tag, key);
    let font = |face, size: f32| (face, (size * scale).round().max(1.0) as u32, 400);
    let body = font(BODY_FACE, 24.0);
    let small = font(BODY_FACE, 19.0);
    let head = font(HEAD_FACE, 34.0);
    let bg = c.px();
    for (j, row) in bg.chunks_exact_mut(w as usize * 4).enumerate() {
        let t = j as f32 / h as f32;
        let (left, right) = (mix_rgb(PLUM_TL, PLUM_BL, t), mix_rgb(PLUM_TR, PLUM_BR, t));
        for (i, px) in row.chunks_exact_mut(4).enumerate() {
            let (r, g, b) = mix_rgb(left, right, i as f32 / w as f32);
            px.copy_from_slice(&[b, g, r, 255]);
        }
    }
    c.text(x(33.0), y(45.0), text("mods.title"), font(TITLE_FACE, 37.0), WHITE);
    let subtitle = c.fitted(text("mods.detected"), body, 900.0 * scale);
    let sw = c.width(&subtitle, body) + 32.0 * scale;
    c.fill(x(33.0), y(77.0), x(33.0) + sw, y(112.0), IVORY);
    c.text(x(49.0), y(94.5), &subtitle, body, INK);
    let selected = p.rows.get(p.cursor);
    let top = p.cursor.saturating_sub(9);
    if p.rows.is_empty() {
        c.text(x(33.0), y(205.0), text("mods.empty"), body, WHITE);
    }
    for (i, row) in p.rows.iter().enumerate().skip(top).take(10) {
        let mid = 203.0 + (i - top) as f32 * 68.0;
        let picked = i == p.cursor;
        if picked {
            c.fill(x(33.0), y(mid - 31.0), x(970.0), y(mid + 31.0), LILAC);
        }
        let ink = if picked { INK } else if row.available { WHITE } else { DIM };
        let label = c.fitted(&row.name, body, 745.0 * scale);
        c.text(x(49.0), y(mid), &label, body, ink);
        if row.available && !row.managed {
            let state = text(if row.enabled { "menu.choice.on" } else { "menu.choice.off" });
            let width = c.width(state, body);
            c.text(x(848.0) - width, y(mid), state, body, ink);
            let track = if row.enabled { PINK } else if picked { (0xB9, 0xA6, 0xBE) } else { (0x8F, 0x7B, 0x96) };
            c.capsule(x(875.0), y(mid - 14.0), 61.0 * scale, 28.0 * scale, track);
            let center = if row.enabled { 922.0 } else { 889.0 };
            c.capsule(x(center - 11.0), y(mid - 11.0), 22.0 * scale, 22.0 * scale, IVORY);
        } else if !row.available {
            let end = x(49.0) + c.width(&label, body);
            c.fill(x(49.0), y(mid) - 0.5, end, y(mid) + 0.5, ink);
        }
    }
    let left = x(1180.0);
    let room = 700.0 * scale;
    c.text(left, y(201.0), text("mods.next_launch"), head, WHITE);
    c.fill(left, y(230.0), x(1880.0), y(232.0), PINK);
    let mut line = 272.0;
    for word in [text("mods.help"), if selected.is_some_and(|row| !row.available) { text("mods.removed") } else { "" }] {
        for part in c.wrap(word, body, room) {
            c.text(left, y(line), &part, body, WHITE);
            line += 34.0;
        }
    }
    if let Some(row) = selected {
        line += 12.0;
        c.text(left, y(line), text("mods.this_run"), body, PINK);
        line += 36.0;
        c.text(left, y(line), text(row.status), body, WHITE);
        if row.managed && row.status != "mods.managed" {
            line += 36.0;
            c.text(left, y(line), text("mods.managed"), body, DIM);
        }
        line += 36.0;
        let path = c.fitted_path(&row.path, body, room);
        c.text(left, y(line), &path, body, WHITE);
        line += 48.0;
    }
    if !p.folders.is_empty() {
        c.text(left, y(line), text("mods.search_folders"), body, PINK);
        line += 39.0;
        for (path, tag) in &p.folders {
            if line > 960.0 { break; }
            let tag = c.fitted(tag, small, room * 0.4);
            let badge = c.width(&tag, small);
            let path = c.fitted_path(path, body, room - badge - 16.0 * scale);
            c.text(left, y(line), &path, body, WHITE);
            c.text(left + room - badge, y(line), &tag, small, DIM);
            line += 36.0;
        }
    }
    let mid = y(1036.0);
    if selected.is_some() {
        c.text(x(33.0), mid, &format!("{} / {}", p.cursor + 1, p.rows.len()), body, WHITE);
    }
    let back = format!("{}  [{}]", text("look.foot.back"), if p.pad { "B" } else { "Esc" });
    let footer = if p.can_toggle && selected.is_some_and(|row| row.available && !row.managed) {
        format!("{}  [{}]     {back}", text("mods.toggle"), if p.pad { "A" } else { "Enter" })
    } else { back };
    let footer_width = c.width(&footer, body);
    c.text(x(1880.0) - footer_width, mid, &footer, body, WHITE);
    if let Some(note) = &p.note {
        let note = c.fitted(note, small, x(1880.0) - footer_width - x(245.0));
        c.text(x(225.0), mid, &note, small, PINK);
    }
    Some((w, h, c.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paints_an_unavailable_mod_and_keeps_the_background_opaque() {
        let p = Picture {
            rows: vec![Row { name: "absent.dll".into(), path: "/long/example/path/absent.dll".into(), status: "mods.loaded", enabled: true, available: false, managed: false }],
            folders: vec![("/long/example/path".into(), "LARP_MODS_DIR".into())],
            cursor: 0, tag: "es", note: None, can_toggle: true, pad: false,
        };
        let (w, h, pixels) = paint(&p, 1280, 720).unwrap();
        assert_eq!(pixels.len(), (w * h) as usize);
        assert!(pixels.iter().all(|pixel| pixel[3] == 255));
    }
}
