//! Drawings and stamps: PNG pictures that are put on top of NV12 frames.

use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapInterpolationModeFant, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
    WICRect,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

use crate::share::Frame;
use crate::{ExportError, ExportResult};

/// Transparency of a pixel, and what the picture adds to the frame there.
#[derive(Clone, Copy)]
struct Dot<const CH: usize> {
    /// How much of the frame stays, 0 to 256.
    keep: u16,
    add: [u8; CH],
}

impl<const CH: usize> Dot<CH> {
    fn new(alpha: f32, add: [f32; CH]) -> Self {
        Self {
            keep: 256 - (alpha * 256.0 / 255.0).round() as u16,
            add: add.map(|v| v.round().clamp(0.0, 255.0) as u8),
        }
    }

    fn blend(&self, frame: &mut [u8; CH]) {
        for (value, add) in frame.iter_mut().zip(self.add) {
            let kept = (u16::from(*value) * self.keep + 128) >> 8;
            *value = (kept + u16::from(add)).min(255) as u8;
        }
    }
}

/// A picture as large as the frames it is for. Only the part with something on it is kept.
pub(crate) struct Overlay {
    /// In pixels of the frame, all even: left, top, width, height.
    area: (usize, usize, usize, usize),
    luma: Vec<Dot<1>>,
    chroma: Vec<Dot<2>>,
}

impl Overlay {
    /// `png` covers the whole source picture, and is cropped and scaled the way the video is.
    pub(crate) fn new(png: &[u8], source: (u32, u32), frame: Frame) -> ExportResult<Self> {
        let pixels = decode(png, source, frame)
            .map_err(|e| ExportError::Failed(format!("Cannot read a drawing: {e}")))?;
        Ok(Self::from_pixels(
            &pixels,
            frame.width as usize,
            frame.height as usize,
        ))
    }

    /// `pixels` are blue, green, red and alpha, with the colours already multiplied by alpha.
    fn from_pixels(pixels: &[u8], width: usize, height: usize) -> Self {
        let pixels = pixels.as_chunks::<4>().0;
        let (mut left, mut right, mut top, mut bottom) = (width, 0, height, 0);
        for (y, row) in pixels.chunks_exact(width).enumerate() {
            let seen = |px: &[u8; 4]| px[3] > 0;
            if let Some(first) = row.iter().position(seen) {
                let last = row.iter().rposition(seen).unwrap_or(first);
                (left, right) = (left.min(first), right.max(last + 1));
                (top, bottom) = (top.min(y), y + 1);
            }
        }
        let area = if right == 0 {
            (0, 0, 0, 0)
        } else {
            let (left, top) = (left & !1, top & !1);
            let (right, bottom) = (right.next_multiple_of(2), bottom.next_multiple_of(2));
            (left, top, right.min(width) - left, bottom.min(height) - top)
        };
        let (left, top, w, h) = area;
        let at = |x: usize, y: usize| pixels[(top + y) * width + left + x].map(f32::from);

        // BT.709 with levels from 16 to 235, like the video.
        let mut luma = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let [b, g, r, a] = at(x, y);
                let value = 16.0 * a / 255.0 + 0.1826 * r + 0.6142 * g + 0.0620 * b;
                luma.push(Dot::new(a, [value]));
            }
        }
        let mut chroma = Vec::with_capacity(w * h / 4);
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                let four = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
                let [b, g, r, a] =
                    [0, 1, 2, 3].map(|c| four.iter().map(|px| px[c]).sum::<f32>() / 4.0);
                let base = 128.0 * a / 255.0;
                let cb = base - 0.1006 * r - 0.3386 * g + 0.4392 * b;
                let cr = base + 0.4392 * r - 0.3989 * g - 0.0403 * b;
                chroma.push(Dot::new(a, [cb, cr]));
            }
        }
        Self { area, luma, chroma }
    }

    /// Puts the picture on a tightly packed NV12 frame.
    pub(crate) fn draw(&self, nv12: &mut [u8], width: usize, height: usize) {
        let (left, top, w, h) = self.area;
        if w == 0 {
            return;
        }
        let (luma, chroma) = nv12.split_at_mut(width * height);
        let rows = luma.chunks_exact_mut(width).skip(top);
        for (row, dots) in rows.zip(self.luma.chunks_exact(w)) {
            let row = row[left..left + w].as_chunks_mut::<1>().0;
            row.iter_mut().zip(dots).for_each(|(px, dot)| dot.blend(px));
        }
        let rows = chroma.chunks_exact_mut(width).skip(top / 2).take(h / 2);
        for (row, dots) in rows.zip(self.chroma.chunks_exact(w / 2)) {
            let row = row[left..left + w].as_chunks_mut::<2>().0;
            row.iter_mut().zip(dots).for_each(|(px, dot)| dot.blend(px));
        }
    }
}

/// Reads a PNG with the decoder of Windows.
fn decode(png: &[u8], source: (u32, u32), frame: Frame) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(png)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let picture: IWICBitmapSource =
            WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &decoder.GetFrame(0)?)?;
        let (mut w, mut h) = (0, 0);
        picture.GetSize(&mut w, &mut h)?;
        // The drawing may have another size than the video, but it covers the same picture.
        let scale = |x: u32| (u64::from(x) * u64::from(w) / u64::from(source.0.max(1))) as i32;
        let clipper = factory.CreateBitmapClipper()?;
        clipper.Initialize(
            &picture,
            &WICRect {
                X: scale(frame.crop_x),
                Y: 0,
                Width: scale(frame.crop_w).max(1),
                Height: h as i32,
            },
        )?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(
            &clipper,
            frame.width,
            frame.height,
            WICBitmapInterpolationModeFant,
        )?;
        let stride = frame.width * 4;
        let mut pixels = vec![0u8; (stride * frame.height) as usize];
        scaler.CopyPixels(std::ptr::null(), stride, &mut pixels)?;
        Ok(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_covers_only_what_it_paints() {
        // 8 x 4, with one white, one half red and one clear pixel among transparent ones.
        let mut pixels = vec![0u8; 8 * 4 * 4];
        let mut put = |x: usize, y: usize, px: [u8; 4]| {
            pixels[(y * 8 + x) * 4..][..4].copy_from_slice(&px);
        };
        for (x, y) in [(2, 2), (3, 2), (2, 3), (3, 3)] {
            put(x, y, [255; 4]);
        }
        for (x, y) in [(4, 2), (5, 2), (4, 3), (5, 3)] {
            put(x, y, [0, 0, 128, 128]);
        }
        let overlay = Overlay::from_pixels(&pixels, 8, 4);
        assert_eq!(overlay.area, (2, 2, 4, 2));

        let mut nv12 = [vec![100u8; 32], vec![128u8; 16]].concat();
        overlay.draw(&mut nv12, 8, 4);
        assert_eq!(nv12[16..24], [100, 100, 235, 235, 81, 81, 100, 100]);
        assert_eq!(nv12[..16], [100; 16]);
        // Grey stays grey under white. Red adds its own colour.
        assert_eq!(nv12[32..42], [128; 10]);
        let (cb, cr) = (nv12[44], nv12[45]);
        assert!(cb.abs_diff(115) <= 1 && cr.abs_diff(184) <= 1, "{cb} {cr}");
        assert_eq!(nv12[42..44], [128, 128]);
    }
}
