//! The pictures of one window (`Windows.Graphics.Capture`): also of what is behind another window, and never of anything
//! else on the screen. Windows gives a picture when the window changes.

use crate::platform::window_pictures;
use image::RgbaImage;
use windows::{
    core::{factory, Interface, Result},
    Graphics::{
        Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{E_FAIL, HMODULE, HWND},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{
                D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
                D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
            },
            Dxgi::IDXGIDevice,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
    },
};

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
/// The pictures that Windows keeps for this app. While they wait, it takes no more.
const WAITING: i32 = 2;

pub struct Capture {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    shared: IDirect3DDevice,
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
}

fn device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut last = E_FAIL.into();
    // A device without a graphics card has the one that Windows runs on the processor.
    for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let (mut device, mut context) = (None, None);
        // SAFETY: both out pointers outlive the call, and the driver is one of Windows, which needs no module.
        let made = unsafe { D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)) };
        match (made, device, context) {
            (Ok(()), Some(device), Some(context)) => return Ok((device, context)),
            (Err(error), ..) => last = error,
            _ => {}
        }
    }
    Err(last)
}

fn start(shared: &IDirect3DDevice, item: &GraphicsCaptureItem, size: SizeInt32) -> Result<(Direct3D11CaptureFramePool, GraphicsCaptureSession)> {
    // This thread asks for each picture, so no thread has to wait for the messages of a window.
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(shared, FORMAT, WAITING, size)?;
    let session = pool.CreateCaptureSession(item)?;
    let _ = session.SetIsCursorCaptureEnabled(false);
    // The line that Windows draws around a window that is captured. A Windows that cannot leave it out draws it.
    let _ = session.SetIsBorderRequired(false);
    session.StartCapture()?;
    Ok((pool, session))
}

impl Capture {
    pub fn of(window: isize) -> Result<Self> {
        let (device, context) = device()?;
        // SAFETY: the device is open. A window that is gone makes the call that takes it fail.
        let (shared, item) = unsafe {
            let shared: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            let item: GraphicsCaptureItem = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(HWND(window as *mut _))?;
            (shared, item)
        };
        let size = item.Size()?;
        let (pool, session) = start(&shared, &item, size)?;
        Ok(Self { device, context, shared, item, pool, session, size })
    }

    /// The window as it is now, if it changed since the last time.
    pub fn next(&mut self) -> Option<RgbaImage> {
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            newest = Some(frame);
        }
        let frame = newest?;
        let size = frame.ContentSize().ok()?;
        if size != self.size {
            // The picture has the old size. A window that is still gives no other one, but a new session always has a first.
            let _ = frame.Close();
            if let Ok(new) = start(&self.shared, &self.item, size) {
                self.end();
                (self.pool, self.session) = new;
                self.size = size;
            }
            return None;
        }
        let image = self.pixels(&frame).ok().flatten();
        let _ = frame.Close();
        image
    }

    fn end(&self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }

    fn pixels(&self, frame: &Direct3D11CaptureFrame) -> Result<Option<RgbaImage>> {
        // SAFETY: the textures belong to this device and only this thread uses it. The map is read inside its rows, before it
        // is undone.
        unsafe {
            let texture: ID3D11Texture2D = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            let mut kind = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut kind);
            (kind.Usage, kind.BindFlags, kind.CPUAccessFlags, kind.MiscFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0);
            let mut copy = None;
            self.device.CreateTexture2D(&kind, None, Some(&mut copy))?;
            let copy = copy.ok_or(E_FAIL)?;
            self.context.CopyResource(&copy, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let stride = mapped.RowPitch as usize;
            let bytes = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), stride * kind.Height as usize);
            let image = window_pictures::rgba(kind.Width, kind.Height, stride, bytes);
            self.context.Unmap(&copy, 0);
            Ok(image)
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.end();
    }
}
