//! Window-scoped Windows Graphics Capture. No desktop capture is supported.
use super::{CalibrationFrame, MAX_PIXELS, Res, WindowIdentity};
use std::{
    mem::size_of,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{
            E_NOINTERFACE, E_NOTIMPL, HMODULE, HWND, POINT, RECT, REGDB_E_CLASSNOTREG,
            RO_E_METADATA_NAME_NOT_FOUND,
        },
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
                D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11Texture2D,
            },
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIAdapter, IDXGIDevice},
            Gdi::ClientToScreen,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
            RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
        },
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::GetClientRect},
    },
    core::{Interface, factory},
};

struct Apartment;
impl Apartment {
    fn new() -> Res<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .map_err(|_| "Windows Graphics Capture недоступен")?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}
struct Frame(Direct3D11CaptureFrame);
impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

pub(super) struct Source {
    id: WindowIdentity,
    size: (i32, i32),
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    // The WinRT apartment outlives all COM objects above.
    _apartment: Apartment,
}
pub(super) enum InitError {
    Unavailable,
    Failed(String),
}
impl From<String> for InitError {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}
impl From<&str> for InitError {
    fn from(e: &str) -> Self {
        Self::Failed(e.into())
    }
}
impl Drop for Source {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
fn window(id: WindowIdentity) -> HWND {
    HWND(id.window as usize as *mut _)
}
fn bounds(id: WindowIdentity) -> Res<((i32, i32), (i32, i32))> {
    unsafe {
        let w = window(id);
        let mut client = RECT::default();
        GetClientRect(w, &mut client).map_err(|_| "Не удалось проверить размер окна")?;
        let mut origin = POINT::default();
        if !ClientToScreen(w, &mut origin).as_bool() {
            return Err("Не удалось проверить положение окна".into());
        }
        let mut outer = RECT::default();
        DwmGetWindowAttribute(
            w,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut outer as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .map_err(|_| "Не удалось проверить границы окна")?;
        let size = (outer.right - outer.left, outer.bottom - outer.top);
        let offset = (origin.x - outer.left, origin.y - outer.top);
        let client_size = (client.right - client.left, client.bottom - client.top);
        crop_valid(size, offset, client_size)?;
        Ok((size, offset))
    }
}
fn crop_valid(size: (i32, i32), offset: (i32, i32), client: (i32, i32)) -> Res<()> {
    let (w, h) = size;
    let (x, y) = offset;
    let (cw, ch) = client;
    if w < 100
        || h < 100
        || cw < 100
        || ch < 100
        || x < 0
        || y < 0
        || x.checked_add(cw).is_none_or(|v| v > w)
        || y.checked_add(ch).is_none_or(|v| v > h)
        || (w as u64) * (h as u64) > MAX_PIXELS as u64
    {
        return Err("Границы захвата не совпадают с окном игры".into());
    }
    Ok(())
}
fn api_unavailable(code: windows::core::HRESULT) -> bool {
    [
        E_NOINTERFACE,
        E_NOTIMPL,
        REGDB_E_CLASSNOTREG,
        RO_E_METADATA_NAME_NOT_FOUND,
    ]
    .contains(&code)
}
impl Source {
    pub(super) fn new(id: WindowIdentity) -> Result<Self, InitError> {
        let apartment = Apartment::new()?;
        let (size, _) = bounds(id)?;
        unsafe {
            let interop: IGraphicsCaptureItemInterop =
                factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(|e| {
                    if api_unavailable(e.code()) {
                        InitError::Unavailable
                    } else {
                        InitError::Failed("Захват окна недоступен".into())
                    }
                })?;
            let item: GraphicsCaptureItem = interop
                .CreateForWindow(window(id))
                .map_err(|_| "Не удалось выбрать окно игры")?;
            let item_size = item
                .Size()
                .map_err(|_| "Не удалось определить размер захвата")?;
            if (item_size.Width, item_size.Height) != size {
                return Err("Размер захвата не совпадает с границами окна".into());
            }
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|_| "Не удалось создать устройство Direct3D")?;
            let device = device.ok_or("Нет устройства Direct3D")?;
            let context = context.ok_or("Нет контекста Direct3D")?;
            let dxgi: IDXGIDevice = device.cast().map_err(|_| "Устройство DXGI недоступно")?;
            let winrt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)
                .and_then(|v| v.cast())
                .map_err(|_| "Не удалось создать устройство захвата")?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &winrt,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                item_size,
            )
            .map_err(|_| "Не удалось создать буфер захвата")?;
            let session = match pool.CreateCaptureSession(&item) {
                Ok(session) => session,
                Err(_) => {
                    let _ = pool.Close();
                    return Err("Не удалось создать сеанс захвата".into());
                }
            };
            // A pointer over the game should never become part of the template.
            // Older Windows versions may not implement this property.
            let _ = session.SetIsCursorCaptureEnabled(false);
            if session.StartCapture().is_err() {
                let _ = session.Close();
                let _ = pool.Close();
                return Err("Windows не запустила захват окна".into());
            }
            Ok(Self {
                id,
                size,
                pool,
                session,
                device,
                context,
                _apartment: apartment,
            })
        }
    }

    fn next(&self) -> Res<Frame> {
        // Drop queued frames so the check uses a new rendering.
        for _ in 0..2 {
            match self.pool.TryGetNextFrame() {
                Ok(f) => {
                    let _ = f.Close();
                }
                Err(_) => break,
            }
        }
        let deadline = Instant::now() + Duration::from_millis(1800);
        while Instant::now() < deadline {
            if let Ok(f) = self.pool.TryGetNextFrame() {
                return Ok(Frame(f));
            }
            thread::sleep(Duration::from_millis(10));
        }
        Err("Игра не предоставила свежий кадр".into())
    }
    pub(super) fn capture(&self) -> Res<CalibrationFrame> {
        let (size, offset) = bounds(self.id)?;
        if size != self.size {
            return Err("Размер окна изменился".into());
        }
        let frame = self.next()?;
        let content = frame
            .0
            .ContentSize()
            .map_err(|_| "Не удалось проверить кадр")?;
        if (content.Width, content.Height) != size {
            return Err("Размер кадра изменился".into());
        }
        let surface = frame.0.Surface().map_err(|_| "Нет поверхности кадра")?;
        let access: IDirect3DDxgiInterfaceAccess =
            surface.cast().map_err(|_| "Поверхность DXGI недоступна")?;
        let texture: ID3D11Texture2D =
            unsafe { access.GetInterface() }.map_err(|_| "Текстура кадра недоступна")?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            texture.GetDesc(&mut desc);
        }
        if desc.Width != size.0 as u32
            || desc.Height != size.1 as u32
            || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
            || desc.SampleDesc.Count != 1
            || desc.ArraySize != 1
            || desc.MipLevels != 1
        {
            return Err("Формат кадра не поддерживается".into());
        }
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut staging = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut staging)) }
            .map_err(|_| "Нет буфера чтения кадра")?;
        let staging = staging.ok_or("Нет буфера чтения кадра")?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context.CopyResource(&staging, &texture);
        }
        unsafe {
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(|_| "Не удалось прочитать кадр")?;
        let result = (|| {
            let mut client = RECT::default();
            unsafe { GetClientRect(window(self.id), &mut client) }
                .map_err(|_| "Не удалось проверить окно")?;
            let (cw, ch) = (client.right - client.left, client.bottom - client.top);
            crop_valid(size, offset, (cw, ch))?;
            if bounds(self.id)? != (size, offset)
                || mapped.pData.is_null()
                || (mapped.RowPitch as u64) < size.0 as u64 * 4
            {
                return Err("Границы кадра изменились".into());
            }
            let dpi = unsafe { GetDpiForWindow(window(self.id)) };
            if !(48..=768).contains(&dpi) {
                return Err("Не удалось определить масштаб окна".into());
            }
            let mut bgra = Vec::with_capacity(cw as usize * ch as usize * 4);
            for row in 0..ch as usize {
                let start =
                    (offset.1 as usize + row) * mapped.RowPitch as usize + offset.0 as usize * 4;
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        mapped.pData.cast::<u8>().add(start),
                        cw as usize * 4,
                    )
                };
                bgra.extend_from_slice(bytes);
            }
            Ok(CalibrationFrame {
                width: cw as u32,
                height: ch as u32,
                dpi,
                bgra,
                window: self.id.window,
                process: self.id.process,
            })
        })();
        unsafe {
            self.context.Unmap(&staging, 0);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fallback_only_for_missing_api() {
        use windows::Win32::Foundation::E_ACCESSDENIED;
        assert!(api_unavailable(E_NOINTERFACE));
        assert!(api_unavailable(REGDB_E_CLASSNOTREG));
        assert!(!api_unavailable(E_ACCESSDENIED));
        assert!(!api_unavailable(windows::core::HRESULT(
            0x80004005u32 as i32
        )));
    }
    #[test]
    fn crop_requires_exact_in_bounds_window() {
        assert!(crop_valid((820, 640), (10, 30), (800, 600)).is_ok());
        for (size, offset, client) in [
            ((820, 640), (-1, 30), (800, 600)),
            ((820, 640), (30, 30), (800, 600)),
            ((100000, 640), (0, 0), (800, 600)),
            ((820, 640), (i32::MAX, 30), (800, 600)),
        ] {
            assert!(crop_valid(size, offset, client).is_err());
        }
    }
}
