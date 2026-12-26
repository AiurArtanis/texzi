//! One CPU-bound decoder across windows. A detached worker holds its permit
//! until it exits. Leases follow the actual image bytes, even across unmount.
use super::super::file_location::FileIdentity;
use super::*;
use ::image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use nsh_core::element::{ImageSrc, blocking};
use std::{
    fs::File,
    io::{Cursor, Read},
    sync::atomic::AtomicUsize,
};

const MAX_BYTES: u64 = 24 << 20;
const MAX_PIXELS: u64 = 12_000_000;
const LIVE_BYTES: usize = 96 << 20;
static BYTES: AtomicUsize = AtomicUsize::new(0);
static DECODER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

pub(super) async fn serial<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
) -> Result<T, &'static str> {
    let permit = DECODER.acquire().await.map_err(|_| "viewer.busy")?;
    blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|_| "viewer.bad")?
}

struct Leased(Vec<u8>);
impl AsRef<[u8]> for Leased {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl Drop for Leased {
    fn drop(&mut self) {
        BYTES.fetch_sub(self.0.len(), Ordering::Relaxed);
    }
}
#[derive(Clone)]
pub(super) struct Picture {
    pub src: ImageSrc,
    pub bytes: usize,
    pub natural: [f32; 2],
}
fn allowed(w: u32, h: u32) -> bool {
    w != 0 && h != 0 && w.max(h) <= 65536 && u64::from(w) * u64::from(h) <= MAX_PIXELS
}
impl Picture {
    fn new(w: u32, h: u32, rgba: Vec<u8>, natural: [f32; 2]) -> Result<Self, &'static str> {
        if !allowed(w, h)
            || rgba.len() != w as usize * h as usize * 4
            || natural.iter().any(|d| !d.is_finite() || *d <= 0.)
        {
            return Err("viewer.limit");
        }
        BYTES
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                n.checked_add(rgba.len()).filter(|n| *n <= LIVE_BYTES)
            })
            .map_err(|_| "viewer.busy")?;
        Ok(Self {
            bytes: rgba.len(),
            src: ImageSrc::rgba(w, h, Leased(rgba)),
            natural,
        })
    }
}
pub(super) fn svg(bytes: &[u8], edge: u32) -> Result<Picture, &'static str> {
    let mut r = crate::static_svg::rasterize(bytes, edge).map_err(|_| "viewer.svg")?;
    straighten(&mut r.pixels);
    Picture::new(
        r.width,
        r.height,
        r.pixels,
        [r.size.width.0, r.size.height.0],
    )
}

// NSH's SVG backend produces premultiplied channels, ImageSrc consumes straight RGBA.
fn straighten(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

fn bitmap(bytes: &[u8], format: ImageFormat) -> Result<Picture, &'static str> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(96 << 20);
    limits.max_image_width = Some(65536);
    limits.max_image_height = Some(65536);
    reader.limits(limits);
    let fail = |e| {
        if matches!(e, ::image::ImageError::Limits(_)) {
            "viewer.limit"
        } else {
            "viewer.bad"
        }
    };
    let decoder = reader.into_decoder().map_err(fail)?;
    let (w, h) = decoder.dimensions();
    if !allowed(w, h) || decoder.total_bytes() > 64 << 20 {
        return Err("viewer.limit");
    }
    let decoded = DynamicImage::from_decoder(decoder).map_err(fail)?;
    let rgba = if w.max(h) > 8192 {
        decoded
            .resize(8192, 8192, ::image::imageops::FilterType::Triangle)
            .into_rgba8()
    } else {
        decoded.into_rgba8()
    };
    Picture::new(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
        [w as f32, h as f32],
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp(FileIdentity, u64, u64);
impl Stamp {
    fn read(file: &File) -> std::io::Result<Self> {
        let m = file.metadata()?;
        Ok(Self(FileIdentity::of(file)?, m.len(), m.last_write_time()))
    }
    pub fn current(self, path: &Path) -> bool {
        File::open(path).and_then(|f| Self::read(&f)).ok() == Some(self)
    }
}
pub(super) fn load(path: &Path) -> Result<(Picture, Stamp), &'static str> {
    let file = File::open(path).map_err(|_| "viewer.read")?;
    let stamp = Stamp::read(&file).map_err(|_| "viewer.read")?;
    if stamp.1 > MAX_BYTES {
        return Err("viewer.limit");
    }
    let mut data = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| "viewer.read")?;
    if data.len() as u64 != stamp.1 {
        return Err("viewer.replaced");
    }
    let picture = match extension(path).as_str() {
        "svg" => svg(&data, 3072)?,
        "png" => bitmap(&data, ImageFormat::Png)?,
        "jpg" | "jpeg" => bitmap(&data, ImageFormat::Jpeg)?,
        _ => return Err("viewer.bad"),
    };
    if !stamp.current(path) {
        return Err("viewer.replaced");
    }
    Ok((picture, stamp))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn straight_alpha_pixels_and_predictable_budget_rejections() {
        assert!(!allowed(4000, 3001));
        assert!(!allowed(0, 3000));
        assert!(!allowed(u32::MAX, u32::MAX));
        assert!(matches!(
            Picture::new(20, 20, vec![0; 20], [20., 20.]),
            Err("viewer.limit")
        ));
        let mut pixels = [128, 64, 0, 128, 0, 0, 0, 0, 20, 32, 54, 255];
        straighten(&mut pixels);
        assert_eq!(pixels, [255, 128, 0, 128, 0, 0, 0, 0, 20, 32, 54, 255]);
    }
}
