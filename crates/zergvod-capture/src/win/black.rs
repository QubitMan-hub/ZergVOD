//! Tells whether a captured picture is black, which is what a game in exclusive full screen can look
//! like to Windows.

use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;

use super::WinGpuFrame;

/// Side of one sample in pixels.
const SAMPLE: u32 = 16;
/// Samples per row and per column.
const GRID: u32 = 6;

/// Looks at 36 small squares spread over the picture. `None` if it cannot be read.
pub fn looks_black(frame: &WinGpuFrame) -> Option<bool> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { frame.texture.GetDesc(&mut desc) };
    let (width, height) = (desc.Width, desc.Height);
    if width < SAMPLE * GRID || height < SAMPLE * GRID {
        return None;
    }
    let half_float = desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
    desc.Width = SAMPLE * GRID;
    desc.Height = SAMPLE * GRID;
    desc.MipLevels = 1;
    desc.ArraySize = 1;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    let mut staging: Option<ID3D11Texture2D> = None;
    unsafe {
        frame
            .device
            .CreateTexture2D(&desc, None, Some(&mut staging))
    }
    .ok()?;
    let staging = staging?;
    let place = |i: u32, len: u32| (len - SAMPLE) * i / (GRID - 1);
    for row in 0..GRID {
        for column in 0..GRID {
            let (left, top) = (place(column, width), place(row, height));
            let area = D3D11_BOX {
                left,
                top,
                front: 0,
                right: left + SAMPLE,
                bottom: top + SAMPLE,
                back: 1,
            };
            unsafe {
                frame.context.CopySubresourceRegion(
                    &staging,
                    0,
                    column * SAMPLE,
                    row * SAMPLE,
                    0,
                    &frame.texture,
                    0,
                    Some(&area),
                );
            }
        }
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        let context = &frame.context;
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .ok()?;
    }
    let pixel_bytes = if half_float { 8 } else { 4 };
    let row_bytes = (SAMPLE * GRID) as usize * pixel_bytes;
    let black = (0..(SAMPLE * GRID) as usize).all(|row| {
        // SAFETY: the driver mapped `RowPitch` bytes for every row, and a row is no longer than that.
        let bytes = unsafe {
            let start = mapped
                .pData
                .cast::<u8>()
                .add(row * mapped.RowPitch as usize);
            std::slice::from_raw_parts(start, row_bytes)
        };
        bytes.chunks_exact(pixel_bytes).all(|pixel| {
            if half_float {
                let part = |at: usize| u16::from_le_bytes([pixel[at], pixel[at + 1]]);
                [0, 2, 4].iter().all(|&at| half_is_dark(part(at)))
            } else {
                pixel[..3].iter().all(|&part| part <= DARK)
            }
        })
    });
    unsafe { frame.context.Unmap(&staging, 0) };
    Some(black)
}

/// A tenth of full brightness. Black can come through as the lowest video level, 16.
const DARK: u8 = 26;

/// Zero, negative, or below 1/16 of white.
fn half_is_dark(bits: u16) -> bool {
    !(0x2C00..0x8000).contains(&bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::d3d::create_shared_d3d11_device_for_monitor;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_USAGE_DEFAULT,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

    #[test]
    fn a_black_picture_is_told_from_a_dark_one_with_an_interface() {
        // A PC without any graphics device cannot run this.
        let Ok(shared) = create_shared_d3d11_device_for_monitor(None) else {
            return;
        };
        let black = |draw: &dyn Fn(&mut [u8])| {
            let mut pixels = vec![0u8; 320 * 200 * 4];
            draw(&mut pixels);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: 320,
                Height: 200,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let data = D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: 320 * 4,
                SysMemSlicePitch: 0,
            };
            let mut texture = None;
            unsafe {
                shared
                    .device
                    .CreateTexture2D(&desc, Some(&data), Some(&mut texture))
                    .expect("texture");
            }
            looks_black(&WinGpuFrame {
                device: shared.device.clone(),
                context: shared.context.clone(),
                texture: texture.expect("texture"),
            })
        };
        assert_eq!(black(&|_| {}), Some(true));
        assert_eq!(black(&|p| p.fill(16)), Some(true), "video black");
        let corner = |p: &mut [u8]| p[(199 * 320 + 318) * 4] = 200;
        assert_eq!(black(&corner), Some(false), "something in a corner");
    }

    #[test]
    fn half_floats_are_compared_without_converting() {
        assert!(half_is_dark(0) && half_is_dark(0x8000) && half_is_dark(0x2BFF));
        assert!(!half_is_dark(0x3C00), "1.0 is white");
    }
}
