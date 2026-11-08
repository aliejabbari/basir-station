//! BASIR's map holds one zoom (18). The ground-control page also shows wider views (zoom 16 and 17):
//! each of those tiles is made here from its 16 or 4 children, every child shrunk by averaging into
//! its place. A child the map lacks stays transparent (the satellite basemap shows there); a tile
//! with every child is a JPEG and is kept like a tile of the map itself.
//!
//! The webview then loads 49 tiles for a screen at zoom 16 instead of 576 of zoom 18 (each scaled to
//! 64 px): WebKitGTK spent about two seconds of its main thread on those when the page opened.

use std::future::Future;
use std::io::Cursor;
use std::path::Path;
use std::time::Duration;

use image::{DynamicImage, ImageFormat, RgbaImage};

/// The zoom of BASIR's own tiles (`[map] min_zoom = max_zoom = 18`).
pub const NATIVE_ZOOM: u32 = 18;
/// How many zooms below the map's are made from it: 16 children at most per tile.
pub const LEVELS: u32 = 2;

const SIZE: u32 = 256;

/// Whether tiles of zoom `z` are made from the map's (rather than read from it).
pub fn made_here(z: u32) -> bool {
    z < NATIVE_ZOOM && z + LEVELS >= NATIVE_ZOOM
}

/// The children of tile (z, x, y) at the map's zoom, row by row: (column, row, x, y), where column
/// and row say where the child goes in the tile (0 .. n-1, n = 2^(18 - z)).
pub fn children(z: u32, x: u32, y: u32) -> Vec<(u32, u32, u32, u32)> {
    let n = 1u32 << (NATIVE_ZOOM - z);
    let mut out = Vec::with_capacity((n * n) as usize);
    for j in 0..n {
        for i in 0..n {
            out.push((i, j, x * n + i, y * n + j));
        }
    }
    out
}

/// One tile from its `n` × `n` children (`None` where the map has none). Returns the encoded tile,
/// its content type and whether every child was there; `None` when no child decodes.
pub fn compose(n: u32, kids: &[(u32, u32, Option<Vec<u8>>)]) -> Option<(Vec<u8>, &'static str, bool)> {
    if n == 0 || SIZE % n != 0 {
        return None;
    }
    let s = SIZE / n;
    let mut out = RgbaImage::new(SIZE, SIZE);
    let mut placed = 0usize;
    for (i, j, bytes) in kids {
        let Some(bytes) = bytes else { continue };
        let Ok(img) = image::load_from_memory(bytes) else { continue };
        let mut img = img.to_rgba8();
        if img.width() != SIZE || img.height() != SIZE {
            img = image::imageops::resize(&img, SIZE, SIZE, image::imageops::FilterType::Triangle);
        }
        shrink_into(&img, &mut out, i * s, j * s, n);
        placed += 1;
    }
    if placed == 0 {
        return None;
    }
    let complete = placed == (n * n) as usize && kids.len() == (n * n) as usize;
    let mut buf = Cursor::new(Vec::new());
    if complete {
        let rgb = DynamicImage::ImageRgba8(out).to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 88).encode_image(&rgb).ok()?;
        Some((buf.into_inner(), "image/jpeg", true))
    } else {
        DynamicImage::ImageRgba8(out).write_to(&mut buf, ImageFormat::Png).ok()?;
        Some((buf.into_inner(), "image/png", false))
    }
}

/// How long a tile with holes (`.part`) or with no child at all (`.none`) is used before it is made
/// again: a map copy may have filled them since. A tile with every child (`.img`) is kept like a tile
/// of the map itself.
pub const FRESH: Duration = Duration::from_secs(600);

/// Tile (z, x, y) from `base` (this computer's cache of one tile root, `<z>/<x>/<y>.img` as for the
/// map's own tiles), else made from the children `fetch` reads and kept there.
pub async fn made<F, Fut>(base: &Path, z: u32, x: u32, y: u32, fetch: F) -> Option<(Vec<u8>, &'static str)>
where
    F: Fn(u32, u32) -> Fut,
    Fut: Future<Output = Option<Vec<u8>>>,
{
    if !made_here(z) {
        return None;
    }
    let dir = base.join(z.to_string()).join(x.to_string());
    let whole = dir.join(format!("{y}.img"));
    let part = dir.join(format!("{y}.part"));
    let none = dir.join(format!("{y}.none"));
    let kind = |b: &[u8]| if b.starts_with(b"\x89PNG") { "image/png" } else { "image/jpeg" };
    if let Ok(bytes) = tokio::fs::read(&whole).await {
        let ct = kind(&bytes);
        return Some((bytes, ct));
    }
    let fresh = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|age| age < FRESH).unwrap_or(false);
    if fresh(&part) {
        if let Ok(bytes) = tokio::fs::read(&part).await {
            let ct = kind(&bytes);
            return Some((bytes, ct));
        }
    }
    if fresh(&none) {
        return None;
    }
    let n = 1u32 << (NATIVE_ZOOM - z);
    let got: Vec<(u32, u32, Option<Vec<u8>>)> = futures::future::join_all(children(z, x, y).into_iter().map(|(i, j, cx, cy)| {
        let f = fetch(cx, cy);
        async move { (i, j, f.await) }
    }))
    .await;
    let made = tokio::task::spawn_blocking(move || compose(n, &got)).await.ok().flatten();
    let _ = tokio::fs::create_dir_all(&dir).await;
    // written aside, then renamed: a tile asked for twice at once is never read half-written
    let keep = |to: std::path::PathBuf, bytes: Vec<u8>| async move {
        let tmp = to.with_extension(format!("tmp{}", crate::fleet::new_id()));
        if tokio::fs::write(&tmp, &bytes).await.is_ok() && tokio::fs::rename(&tmp, &to).await.is_err() {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
    };
    match made {
        Some((bytes, ct, complete)) => {
            keep(if complete { whole } else { part }, bytes.clone()).await;
            Some((bytes, ct))
        }
        None => {
            keep(none, Vec::new()).await;
            None
        }
    }
}

/// `src` (SIZE × SIZE) averaged over k × k blocks into `dst` at (x0, y0).
fn shrink_into(src: &RgbaImage, dst: &mut RgbaImage, x0: u32, y0: u32, k: u32) {
    let s = SIZE / k;
    let area = k * k;
    for oy in 0..s {
        for ox in 0..s {
            let mut acc = [0u32; 4];
            for dy in 0..k {
                for dx in 0..k {
                    let p = src.get_pixel(ox * k + dx, oy * k + dy).0;
                    for c in 0..4 {
                        acc[c] += p[c] as u32;
                    }
                }
            }
            let px = image::Rgba([0, 1, 2, 3].map(|c| ((acc[c] + area / 2) / area) as u8));
            dst.put_pixel(x0 + ox, y0 + oy, px);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(rgb: [u8; 3], fmt: ImageFormat) -> Vec<u8> {
        let img = RgbaImage::from_pixel(SIZE, SIZE, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
        let mut buf = Cursor::new(Vec::new());
        if fmt == ImageFormat::Jpeg {
            let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 95).encode_image(&rgb).unwrap();
        } else {
            DynamicImage::ImageRgba8(img).write_to(&mut buf, fmt).unwrap();
        }
        buf.into_inner()
    }

    fn near(a: [u8; 4], b: [u8; 4], tol: i32) -> bool {
        a.iter().zip(b.iter()).all(|(x, y)| (*x as i32 - *y as i32).abs() <= tol)
    }

    #[test]
    fn which_zooms_and_which_children() {
        assert!(!made_here(15) && made_here(16) && made_here(17) && !made_here(18) && !made_here(19));
        let k = children(17, 100, 200);
        assert_eq!(k, vec![(0, 0, 200, 400), (1, 0, 201, 400), (0, 1, 200, 401), (1, 1, 201, 401)]);
        let k = children(16, 3, 5);
        assert_eq!(k.len(), 16);
        assert_eq!(k[0], (0, 0, 12, 20));
        assert_eq!(k[15], (3, 3, 15, 23));
        // the children cover exactly the parent: the z18 tile under any point is among them
        for (_, _, cx, cy) in k {
            assert_eq!((cx >> 2, cy >> 2), (3, 5));
        }
    }

    #[test]
    fn four_children_make_a_jpeg_each_in_its_quarter() {
        let colours = [[200, 30, 30], [30, 200, 30], [30, 30, 200], [220, 220, 40]];
        let kids: Vec<_> = children(17, 0, 0)
            .into_iter()
            .enumerate()
            .map(|(n, (i, j, _, _))| (i, j, Some(solid(colours[n], if n % 2 == 0 { ImageFormat::Jpeg } else { ImageFormat::Png }))))
            .collect();
        let (bytes, ct, complete) = compose(2, &kids).unwrap();
        assert_eq!(ct, "image/jpeg");
        assert!(complete);
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (256, 256));
        for (n, (cx, cy)) in [(64, 64), (192, 64), (64, 192), (192, 192)].into_iter().enumerate() {
            let c = colours[n];
            assert!(near(img.get_pixel(cx, cy).0, [c[0], c[1], c[2], 255], 6), "quarter {n}: {:?}", img.get_pixel(cx, cy));
        }
    }

    #[test]
    fn a_missing_child_stays_clear_and_none_is_no_tile() {
        let mut kids: Vec<_> = children(16, 0, 0).into_iter().map(|(i, j, _, _)| (i, j, Some(solid([90, 120, 150], ImageFormat::Png)))).collect();
        kids[5].2 = None; // column 1, row 1
        kids[6].2 = Some(b"not an image".to_vec());
        let (bytes, ct, complete) = compose(4, &kids).unwrap();
        assert_eq!(ct, "image/png");
        assert!(!complete);
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(64 + 32, 64 + 32).0[3], 0, "the missing sixteenth is transparent");
        assert_eq!(img.get_pixel(128 + 32, 64 + 32).0[3], 0, "so is the one that does not decode");
        assert_eq!(img.get_pixel(10, 10).0, [90, 120, 150, 255]);
        let none: Vec<_> = children(16, 0, 0).into_iter().map(|(i, j, _, _)| (i, j, None)).collect();
        assert!(compose(4, &none).is_none());
    }

    #[tokio::test]
    async fn made_once_then_from_the_cache_and_holes_made_again() {
        use std::collections::HashMap;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let base = std::env::temp_dir().join(format!("pyramid-{}-{}", std::process::id(), crate::fleet::new_id()));
        // the map: zoom 18 around (400..404, 800..804) except one tile, nothing elsewhere
        let mut map: HashMap<(u32, u32), Vec<u8>> = HashMap::new();
        for x in 400..404 {
            for y in 800..804 {
                map.insert((x, y), solid([(x * 20) as u8, (y * 3) as u8, 90], ImageFormat::Jpeg));
            }
        }
        map.remove(&(403, 803));
        let reads = AtomicUsize::new(0);
        let fetch = |x: u32, y: u32| {
            reads.fetch_add(1, Ordering::Relaxed);
            let v = map.get(&(x, y)).cloned();
            async move { v }
        };
        // zoom 17 (200, 400): four children, all there -> a whole tile, kept
        let (b1, ct) = made(&base, 17, 200, 400, &fetch).await.unwrap();
        assert_eq!(ct, "image/jpeg");
        assert_eq!(reads.load(Ordering::Relaxed), 4);
        assert!(base.join("17/200/400.img").exists());
        let (b2, _) = made(&base, 17, 200, 400, &fetch).await.unwrap();
        assert_eq!((b1, reads.load(Ordering::Relaxed)), (b2, 4), "the second time from the cache, no reads");
        // zoom 16 (100, 200): sixteen children, one missing -> a tile with a hole, kept for a while
        let (_, ct) = made(&base, 16, 100, 200, &fetch).await.unwrap();
        assert_eq!((ct, reads.load(Ordering::Relaxed)), ("image/png", 20));
        assert!(base.join("16/100/200.part").exists());
        made(&base, 16, 100, 200, &fetch).await.unwrap();
        assert_eq!(reads.load(Ordering::Relaxed), 20, "a fresh tile with a hole is used as it is");
        // made again once it is old: the map may have the missing tile by then
        let old = std::time::SystemTime::now() - FRESH - Duration::from_secs(5);
        std::fs::File::options().write(true).open(base.join("16/100/200.part")).unwrap().set_modified(old).unwrap();
        made(&base, 16, 100, 200, &fetch).await.unwrap();
        assert_eq!(reads.load(Ordering::Relaxed), 36);
        // nowhere near the map: no tile, and the next asks read nothing for a while
        assert!(made(&base, 16, 7, 7, &fetch).await.is_none());
        assert_eq!(reads.load(Ordering::Relaxed), 52);
        assert!(made(&base, 16, 7, 7, &fetch).await.is_none());
        assert_eq!(reads.load(Ordering::Relaxed), 52, "a known empty tile reads nothing");
        // zooms not made here: none
        assert!(made(&base, 15, 50, 100, &fetch).await.is_none() && made(&base, 18, 400, 800, &fetch).await.is_none());
        assert_eq!(reads.load(Ordering::Relaxed), 52);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn shrinking_averages_every_pixel() {
        // a one-pixel checkerboard of black and white is mid grey, not black or white
        let src = RgbaImage::from_fn(SIZE, SIZE, |x, y| if (x + y) % 2 == 0 { image::Rgba([0, 0, 0, 255]) } else { image::Rgba([255, 255, 255, 255]) });
        let mut dst = RgbaImage::new(SIZE, SIZE);
        shrink_into(&src, &mut dst, 0, 0, 4);
        let p = dst.get_pixel(17, 40).0;
        assert!((127..=128).contains(&p[0]) && p[3] == 255, "{p:?}");
        assert_eq!(dst.get_pixel(100, 100).0[3], 0, "outside its sixteenth nothing is written");
    }
}
