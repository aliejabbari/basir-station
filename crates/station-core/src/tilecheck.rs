//! What a good map tile is, judged the same way on this computer and on a board
//! (`probe/basir_tiles_io.py` holds the board's copy of these rules; a test runs both on the same
//! files).
//!
//! BASIR reads `<z>/<x>/<y>.png` with cv::imdecode, and most tiles here are JPEG data named .png;
//! some are real PNG. A tile it cannot decode is a hole in the map that no comparison shows, so a
//! copy refuses anything that is not a complete 256x256 JPEG or PNG: truncated files (no JPEG EOI,
//! no PNG IEND), empty files, HTTP error pages a downloader saved as tiles, other sizes. The checks
//! walk the JPEG marker chain or the PNG chunk chain (with their CRCs), which is cheap and is
//! exactly where a cut-off or wrong file shows.

pub const TILE: u32 = 256;
/// A 256x256 tile is never this big; a bigger file is not a tile.
pub const TILE_MAX: u64 = 8 << 20;
const PNG_SIG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// None for a tile BASIR can decode, else a short reason code (the same codes as the Python).
pub fn check_tile(data: &[u8]) -> Option<String> {
    check_tile_size(data, TILE)
}

pub fn check_tile_size(data: &[u8], size: u32) -> Option<String> {
    if data.is_empty() {
        return Some("empty".into());
    }
    if data.starts_with(b"\xff\xd8\xff") {
        return check_jpeg(data, size);
    }
    if data.starts_with(PNG_SIG) {
        return check_png(data, size);
    }
    let head: Vec<u8> = data[..data.len().min(256)].iter().skip_while(|b| b.is_ascii_whitespace()).map(|b| b.to_ascii_lowercase()).collect();
    if head.first() == Some(&b'<') || head.first() == Some(&b'{') || head.windows(4).any(|w| w == b"html") {
        return Some("html".into());
    }
    if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return Some("webp".into());
    }
    if data.starts_with(b"GIF") {
        return Some("gif".into());
    }
    Some("not_an_image".into())
}

fn be16(d: &[u8], at: usize) -> usize {
    usize::from(d[at]) << 8 | usize::from(d[at + 1])
}

fn be32(d: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

fn check_jpeg(data: &[u8], size: u32) -> Option<String> {
    let mut end = data.len();
    while end > 4 && data[end - 1] == 0 {
        end -= 1; // zero padding after EOI is harmless
    }
    if &data[end - 2..end] != b"\xff\xd9" {
        return Some("truncated".into());
    }
    let (mut pos, mut dims) = (2usize, None);
    let mut seg;
    loop {
        if pos + 4 > end {
            return Some("truncated".into());
        }
        if data[pos] != 0xFF {
            return Some("bad_marker".into());
        }
        let m = data[pos + 1];
        if m == 0xFF {
            pos += 1;
            continue;
        }
        if m == 0x01 || (0xD0..=0xD7).contains(&m) {
            pos += 2;
            continue;
        }
        if m == 0xD9 {
            return Some("no_image".into());
        }
        seg = be16(data, pos + 2);
        if seg < 2 || pos + 2 + seg > end {
            return Some("truncated".into());
        }
        if (0xC0..=0xCF).contains(&m) && ![0xC4, 0xC8, 0xCC].contains(&m) {
            if seg < 8 {
                return Some("bad_marker".into());
            }
            let (h, w) = (be16(data, pos + 5), be16(data, pos + 7));
            let comps = data[pos + 9];
            dims = Some((w, h));
            if comps != 1 && comps != 3 {
                return Some(format!("components:{comps}"));
            }
        }
        if m == 0xDA {
            break;
        }
        pos += 2 + seg;
    }
    let Some((w, h)) = dims else { return Some("no_sof".into()) };
    if (w, h) != (size as usize, size as usize) {
        return Some(format!("size:{w}x{h}"));
    }
    if pos + 2 + seg >= end - 2 {
        return Some("truncated".into());
    }
    None
}

fn check_png(data: &[u8], size: u32) -> Option<String> {
    let n = data.len();
    let (mut pos, mut first, mut idat) = (8usize, true, false);
    loop {
        if pos + 12 > n {
            return Some("truncated".into());
        }
        let len = be32(data, pos) as usize;
        let kind = &data[pos + 4..pos + 8];
        if pos + 12 + len > n {
            return Some("truncated".into());
        }
        let crc = be32(data, pos + 8 + len);
        if crc32fast::hash(&data[pos + 4..pos + 8 + len]) != crc {
            return Some("png_crc".into());
        }
        if first {
            if kind != b"IHDR" || len != 13 {
                return Some("bad_png".into());
            }
            let (w, h) = (be32(data, pos + 8), be32(data, pos + 12));
            if (w, h) != (size, size) {
                return Some(format!("size:{w}x{h}"));
            }
            first = false;
        } else if kind == b"IDAT" {
            idat = true;
        } else if kind == b"IEND" {
            if data[pos + 12 + len..].iter().any(|&b| b != 0) {
                return Some("trailing_data".into());
            }
            return (!idat).then(|| "no_idat".into());
        }
        pos += 12 + len;
    }
}

/// A non-tile file (DEM): not empty, and a TIFF when its name says so.
pub fn check_file(head: &[u8], size: u64, rel: &str) -> Option<String> {
    if size == 0 {
        return Some("empty".into());
    }
    let low = rel.to_ascii_lowercase();
    let tiff = [b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"];
    if (low.ends_with(".tif") || low.ends_with(".tiff")) && !tiff.iter().any(|t| head.starts_with(*t)) {
        return Some("not_a_tiff".into());
    }
    None
}

/// `z/x/y.ext` with numbers and a tile extension.
pub fn is_tile_name(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    let num = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit());
    if parts.len() != 3 || !num(parts[0], 2) || !num(parts[1], 9) {
        return false;
    }
    match parts[2].rsplit_once('.') {
        Some((y, ext)) => num(y, 9) && ["png", "jpg", "jpeg", "webp"].contains(&ext),
        None => false,
    }
}

/// A relative path that stays inside the root (and, for tiles, is a tile name), or None.
pub fn safe_rel(name: &str, tiles: bool) -> Option<String> {
    let name = name.strip_prefix("./").unwrap_or(name);
    if name.is_empty() || name.starts_with('/') || name.contains(['\\', '\0', '\n', '\t']) {
        return None;
    }
    if name.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return None;
    }
    if tiles && !is_tile_name(name) {
        return None;
    }
    Some(name.to_string())
}

#[cfg(test)]
pub(crate) mod samples {
    //! Small tiles built byte by byte (no image library here): structurally real JPEG and PNG
    //! files whose headers and ends are what the checks read. `fixtures/tiles` holds real encoded
    //! ones (made with PIL, decoded by OpenCV in the Python test).

    /// A baseline JPEG skeleton: SOI, APP0, DQT, SOF0 (w x h, 3 components), DHT, SOS, data, EOI.
    pub fn jpeg(w: u16, h: u16, seed: u8) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8];
        v.extend_from_slice(&[0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
        v.extend_from_slice(&[0xFF, 0xDB, 0, 67, 0]);
        v.extend((0..64).map(|i| 1 + i as u8));
        let [wh, wl] = w.to_be_bytes();
        let [hh, hl] = h.to_be_bytes();
        v.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8, hh, hl, wh, wl, 3, 1, 0x22, 0, 2, 0x11, 0, 3, 0x11, 0]);
        v.extend_from_slice(&[0xFF, 0xC4, 0, 20, 0, 1]);
        v.extend_from_slice(&[0; 15]);
        v.push(0);
        v.extend_from_slice(&[0xFF, 0xDA, 0, 12, 3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0]);
        v.extend((0..900u32).map(|i| ((i * 31 + u32::from(seed)) % 255) as u8).map(|b| if b == 0xFF { 0xFE } else { b }));
        v.extend_from_slice(&[0xFF, 0xD9]);
        v
    }

    pub fn png(w: u32, h: u32) -> Vec<u8> {
        let mut v = super::PNG_SIG.to_vec();
        let chunk = |v: &mut Vec<u8>, kind: &[u8], body: &[u8]| {
            v.extend_from_slice(&(body.len() as u32).to_be_bytes());
            let mut c = kind.to_vec();
            c.extend_from_slice(body);
            v.extend_from_slice(&c);
            v.extend_from_slice(&crc32fast::hash(&c).to_be_bytes());
        };
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut v, b"IHDR", &ihdr);
        chunk(&mut v, b"IDAT", &[0x78, 0x9c, 1, 2, 3, 4, 5]);
        chunk(&mut v, b"IEND", &[]);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::samples::{jpeg, png};
    use super::*;

    #[test]
    fn good_tiles_pass() {
        assert_eq!(check_tile(&jpeg(256, 256, 1)), None);
        assert_eq!(check_tile(&png(256, 256)), None);
        let mut padded = jpeg(256, 256, 2);
        padded.extend_from_slice(&[0; 700]);
        assert_eq!(check_tile(&padded), None, "zero padding after EOI");
    }

    #[test]
    fn bad_tiles_fail_with_a_reason() {
        let j = jpeg(256, 256, 3);
        assert_eq!(check_tile(b"").as_deref(), Some("empty"));
        assert_eq!(check_tile(&j[..j.len() / 2]).as_deref(), Some("truncated"));
        assert_eq!(check_tile(&j[..j.len() - 1]).as_deref(), Some("truncated"));
        assert_eq!(check_tile(&j[..40]).as_deref(), Some("truncated"));
        assert_eq!(check_tile(b"<!DOCTYPE html><html><body>404</body></html>").as_deref(), Some("html"));
        assert_eq!(check_tile(b"  <html>").as_deref(), Some("html"));
        assert_eq!(check_tile(&jpeg(512, 512, 0)).as_deref(), Some("size:512x512"));
        assert_eq!(check_tile(&png(512, 512)).as_deref(), Some("size:512x512"));
        let p = png(256, 256);
        assert_eq!(check_tile(&p[..p.len() - 12]).as_deref(), Some("truncated"));
        let mut broken = p.clone();
        broken[20] ^= 0xFF;
        assert_eq!(check_tile(&broken).as_deref(), Some("png_crc"));
        let mut junk = j.clone();
        junk.extend_from_slice(b"junk");
        assert_eq!(check_tile(&junk).as_deref(), Some("truncated"));
        assert_eq!(check_tile(b"\x00\x01garbage").as_deref(), Some("not_an_image"));
    }

    #[test]
    fn names() {
        assert_eq!(safe_rel("18/5/6.png", true).as_deref(), Some("18/5/6.png"));
        assert_eq!(safe_rel("./18/5/6.png", true).as_deref(), Some("18/5/6.png"));
        for n in ["../x.png", "/etc/passwd", "18/../../x.png", "18/5/6.txt", "18//6.png", ""] {
            assert_eq!(safe_rel(n, true), None, "{n}");
        }
        assert_eq!(safe_rel("esfahan.tif", false).as_deref(), Some("esfahan.tif"));
        assert_eq!(check_file(b"II*\0abc", 7, "a.tif"), None);
        assert_eq!(check_file(b"<html", 5, "a.tif").as_deref(), Some("not_a_tiff"));
    }

    /// The board's checks (Python) and these give the same verdict on the same files, including
    /// real encoded tiles.
    #[cfg(unix)]
    #[test]
    fn same_verdicts_as_the_board_script() {
        let dir = std::env::temp_dir().join(format!("tilecheck_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let j = jpeg(256, 256, 9);
        let p = png(256, 256);
        let fx = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/tiles");
        let mut cases: Vec<(String, Vec<u8>)> = vec![
            ("ok.jpg".into(), j.clone()),
            ("ok.png".into(), p.clone()),
            ("cut.jpg".into(), j[..300].to_vec()),
            ("cut.png".into(), p[..30].to_vec()),
            ("page.html".into(), b"<html>no</html>".to_vec()),
            ("empty".into(), Vec::new()),
            ("big.jpg".into(), jpeg(512, 256, 0)),
        ];
        if let Ok(rd) = std::fs::read_dir(fx) {
            for e in rd.flatten() {
                cases.push((format!("fx_{}", e.file_name().to_string_lossy()), std::fs::read(e.path()).unwrap()));
            }
        }
        for (n, d) in &cases {
            std::fs::write(dir.join(n), d).unwrap();
        }
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../probe/basir_tiles_io.py");
        let out = std::process::Command::new("python3").arg(script).arg("--check").args(cases.iter().map(|(n, _)| dir.join(n))).output();
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(out) = out else { return };
        let text = String::from_utf8_lossy(&out.stdout);
        let py: Vec<&str> = text.lines().map(|l| l.rsplit('\t').next().unwrap_or("")).collect();
        assert_eq!(py.len(), cases.len(), "{text}");
        for ((n, d), v) in cases.iter().zip(py) {
            assert_eq!(check_tile(d).unwrap_or_else(|| "ok".into()), v, "{n}");
        }
        assert!(cases.iter().filter(|(n, _)| n.starts_with("fx_")).count() >= 4, "fixtures/tiles holds real tiles");
    }
}
