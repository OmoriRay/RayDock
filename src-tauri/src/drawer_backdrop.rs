use crate::config::Result;
use std::{mem::size_of, ptr, slice};
use windows::{
    core::Owned,
    Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, GdiFlush, GetDC, ReleaseDC, SelectObject,
        SetBrushOrgEx, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
        HALFTONE, HDC, SRCCOPY,
    },
};

// Screen DCs are released to the desktop; compatible DCs are deleted.
struct CaptureDcs(HDC, HDC);
impl Drop for CaptureDcs {
    fn drop(&mut self) {
        unsafe {
            if !self.1.is_invalid() {
                let _ = DeleteDC(self.1);
            }
            ReleaseDC(None, self.0);
        }
    }
}

pub fn capture(x: i32, y: i32, width: i32, height: i32, scale: f64) -> Result<Vec<u8>> {
    if width <= 0 || height <= 0 {
        return Err("empty drawer capture".into());
    }
    let (w, h) = ((width as usize).div_ceil(4), (height as usize).div_ceil(4));
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down, quarter-resolution BGRX
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err("GetDC(desktop) failed".into());
        }
        let dcs = CaptureDcs(screen, CreateCompatibleDC(Some(screen)));
        if dcs.1.is_invalid() {
            return Err("CreateCompatibleDC failed".into());
        }
        let mut bits = ptr::null_mut();
        let dib = Owned::new(CreateDIBSection(
            Some(screen),
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )?);
        if SetStretchBltMode(dcs.1, HALFTONE) == 0 {
            return Err("SetStretchBltMode failed".into());
        }
        SetBrushOrgEx(dcs.1, 0, 0, None).ok()?;
        let old = SelectObject(dcs.1, (*dib).into());
        if old.is_invalid() {
            return Err("SelectObject(drawer bitmap) failed".into());
        }
        let copied = StretchBlt(
            dcs.1,
            0,
            0,
            w as i32,
            h as i32,
            Some(screen),
            x,
            y,
            width,
            height,
            SRCCOPY,
        );
        SelectObject(dcs.1, old);
        copied.ok()?;
        GdiFlush().ok()?;
        let pixels = slice::from_raw_parts(bits.cast::<[u8; 4]>(), w * h);
        let mut bgr: Vec<_> = pixels.iter().map(|p| [p[0], p[1], p[2]]).collect();
        // Three equal box passes approximate a Gaussian with sigma ~ radius + 0.5.
        blur(&mut bgr, w, h, (20.0 * scale / 4.0 - 0.5).round() as usize);
        Ok(encode_bmp(&bgr, w, h))
    }
}

// Write transposed rows so the vertical pass uses the same sliding sum.
fn box_rows(src: &[[u8; 3]], dst: &mut [[u8; 3]], w: usize, h: usize, radius: usize) {
    let count = (2 * radius + 1) as u32;
    for (y, row) in src.chunks_exact(w).enumerate() {
        let mut sum = row[0].map(|c| u32::from(c) * radius as u32);
        for i in 0..=radius {
            for (channel, value) in sum.iter_mut().zip(row[i.min(w - 1)]) {
                *channel += u32::from(value);
            }
        }
        for x in 0..w {
            dst[x * h + y] = sum.map(|v| ((v + count / 2) / count) as u8);
            let remove = row[x.saturating_sub(radius)];
            let add = row[(x + radius + 1).min(w - 1)];
            for c in 0..3 {
                sum[c] = sum[c] - u32::from(remove[c]) + u32::from(add[c]);
            }
        }
    }
}

fn blur(pixels: &mut [[u8; 3]], w: usize, h: usize, radius: usize) {
    let mut scratch = vec![[0; 3]; pixels.len()];
    for _ in 0..3 {
        box_rows(pixels, &mut scratch, w, h, radius);
        box_rows(&scratch, pixels, h, w, radius);
    }
}

fn encode_bmp(bgr: &[[u8; 3]], w: usize, h: usize) -> Vec<u8> {
    let stride = (3 * w + 3) & !3;
    let size = stride * h;
    let mut bmp = vec![0; 54 + size];
    bmp[..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&((54 + size) as u32).to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    bmp[22..26].copy_from_slice(&(-(h as i32)).to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
    bmp[34..38].copy_from_slice(&(size as u32).to_le_bytes());
    for (row, out) in bgr.chunks_exact(w).zip(bmp[54..].chunks_exact_mut(stride)) {
        out[..3 * w].copy_from_slice(row.as_flattened());
    }
    bmp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_rejects_empty_rectangles() {
        assert!(capture(0, 0, 0, 1, 1.).is_err());
    }

    #[test]
    fn desktop_dc_captures_quarter_size_rounded_up() {
        let bmp = capture(0, 0, 481, 158, 1.).unwrap();
        assert_eq!(bmp[18..22], 121i32.to_le_bytes());
        assert_eq!(bmp[22..26], (-40i32).to_le_bytes());
    }

    #[test]
    fn top_down_bmp_has_bgr_rows_and_zero_stride_padding() {
        let bmp = encode_bmp(
            &[[1, 2, 3]; 3]
                .into_iter()
                .chain([[4, 5, 6]; 3])
                .collect::<Vec<_>>(),
            3,
            2,
        );
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(bmp.len(), 78);
        for (offset, value) in [
            (2, 78i32),
            (10, 54),
            (14, 40),
            (18, 3),
            (22, -2),
            (30, 0),
            (34, 24),
        ] {
            assert_eq!(bmp[offset..offset + 4], value.to_le_bytes());
        }
        assert_eq!(bmp[26..30], [1, 0, 24, 0]);
        assert_eq!(
            &bmp[54..],
            &[1, 2, 3, 1, 2, 3, 1, 2, 3, 0, 0, 0, 4, 5, 6, 4, 5, 6, 4, 5, 6, 0, 0, 0]
        );
    }

    #[test]
    fn blur_spreads_an_impulse_symmetrically_and_preserves_flat_channels() {
        let mut pixels = [[0, 90, 0]; 81];
        pixels[40][0] = 255;
        blur(&mut pixels, 9, 9, 1);
        assert!(pixels[40][0] < 255 && pixels[40][0] > pixels[41][0]);
        assert!(pixels[41][0] > 0);
        assert_eq!(pixels[41], pixels[39]);
        assert!(pixels[41][0].abs_diff(pixels[49][0]) <= 1);
        assert!(pixels.iter().all(|p| p[1..] == [90, 0]));
    }
}
