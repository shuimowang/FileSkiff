//! MediaPlayer frame-server destination and readback on the playback thread.
//! Keep one GPU render target and one matching CPU-readable staging texture
//! for the whole preview. Only packed BGRA pixels leave the media process.
use windows::{
    Graphics::DirectX::Direct3D11::IDirect3DSurface,
    Media::Playback::MediaPlayer,
    Win32::{
        Foundation::{E_INVALIDARG, E_UNEXPECTED, HMODULE},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
                D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
                ID3D11Texture2D,
            },
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGISurface,
            },
        },
        System::WinRT::Direct3D11::CreateDirect3D11SurfaceFromDXGISurface,
    },
    core::{Error, Interface, Result},
};

pub(super) struct Surface {
    destination: IDirect3DSurface,
    target: ID3D11Texture2D,
    staging: ID3D11Texture2D,
    context: ID3D11DeviceContext,
    width: u32,
    height: u32,
}

impl Surface {
    pub(super) fn new(width: u32, height: u32) -> Result<Self> {
        if !(2..=1280).contains(&width)
            || !(2..=1280).contains(&height)
            || width * height > 1280 * 720
        {
            return Err(E_INVALIDARG.into());
        }
        Self::create(width, height, D3D_DRIVER_TYPE_HARDWARE)
            .or_else(|_| Self::create(width, height, D3D_DRIVER_TYPE_WARP))
    }

    fn create(width: u32, height: u32, driver: D3D_DRIVER_TYPE) -> Result<Self> {
        let mut device = None;
        let mut context = None;
        // SAFETY: use the default adapter with a matching driver type. Both
        // output slots are initialized, writable and live throughout the call.
        unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let device = device.ok_or_else(|| Error::from(E_UNEXPECTED))?;
        let context = context.ok_or_else(|| Error::from(E_UNEXPECTED))?;
        // Media Foundation can use this context internally on a decoder thread.
        if let Ok(lock) = context.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = lock.SetMultithreadProtected(true);
            }
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            MipLevels: 1,
            ArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let target = texture(&device, &desc)?;
        let staging = texture(
            &device,
            &D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                BindFlags: 0,
                ..desc
            },
        )?;
        let surface = target.cast::<IDXGISurface>()?;
        let destination = unsafe { CreateDirect3D11SurfaceFromDXGISurface(&surface)? }.cast()?;
        Ok(Self {
            destination,
            target,
            staging,
            context,
            width,
            height,
        })
    }

    pub(super) fn read(&mut self, player: &MediaPlayer) -> Result<Vec<u8>> {
        player.CopyFrameToVideoSurface(&self.destination)?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: same device, dimensions and pixel format. Mapping subresource
        // zero waits for the GPU copy and exposes it for read access only.
        unsafe {
            self.context.CopyResource(&self.staging, &self.target);
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let _guard = Unmap(self);
        // SAFETY: _guard keeps the staging texture mapped through the copy.
        unsafe { pack(&mapped, self.width, self.height) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        let _ = self.destination.Close();
    }
}

struct Unmap<'a>(&'a Surface);
impl Drop for Unmap<'_> {
    fn drop(&mut self) {
        unsafe { self.0.context.Unmap(&self.0.staging, 0) }
    }
}

fn texture(device: &ID3D11Device, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut texture = None;
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture))? };
    texture.ok_or_else(|| Error::from(E_UNEXPECTED))
}

// SAFETY: mapped must be a live read mapping of a width × height BGRA texture.
unsafe fn pack(mapped: &D3D11_MAPPED_SUBRESOURCE, width: u32, height: u32) -> Result<Vec<u8>> {
    let row = width as usize * 4;
    let pitch = mapped.RowPitch as usize;
    if mapped.pData.is_null() || pitch < row || pitch > isize::MAX as usize / height as usize {
        return Err(E_UNEXPECTED.into());
    }
    let mut pixels = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        // Exclude GPU padding, including any unallocated tail on the final row.
        let line =
            unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * pitch), row) };
        let start = pixels.len();
        pixels.extend_from_slice(line);
        for pixel in pixels[start..].as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::{D3D11_MAPPED_SUBRESOURCE, Surface, pack};

    #[test]
    fn readback_skips_padding_and_preserves_channel_order() {
        let mut rows = [
            1u8, 2, 3, 0, 4, 5, 6, 9, 91, 92, 93, 94, 7, 8, 9, 0, 10, 11, 12, 13,
        ];
        let mut mapped = D3D11_MAPPED_SUBRESOURCE {
            pData: rows.as_mut_ptr().cast(),
            RowPitch: 12,
            DepthPitch: 0,
        };
        assert_eq!(
            unsafe { pack(&mapped, 2, 2) }.unwrap(),
            [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]
        );
        mapped.RowPitch = 4;
        assert!(unsafe { pack(&mapped, 2, 2) }.is_err());
    }

    #[test]
    fn bounds_checked_before_creating_device() {
        assert!(Surface::new(0, 2).is_err());
        assert!(Surface::new(u32::MAX, u32::MAX).is_err());
        assert!(Surface::new(1280, 1280).is_err());
    }
}
