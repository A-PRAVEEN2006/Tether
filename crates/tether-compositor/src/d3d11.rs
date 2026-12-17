//! Direct3D 11 + DXGI SwapChain + DirectComposition visual rendering pipeline.

use anyhow::{Context, Result};
use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
    D3D11_BOX, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

use crate::framebuffer::RgbaFrame;

/// Height in pixels reserved at the top of each window for Rotate / Screenshot / Keymapper buttons.
pub const TOP_BAR_HEIGHT: u32 = 32;
/// Height in pixels reserved at the bottom of each window for Back / Home / Recents buttons.
pub const NAV_BAR_HEIGHT: u32 = 36;

/// Shared Direct3D 11 and DirectComposition device state owned by the compositor UI thread.
pub struct D3DContext {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub dxgi_factory: IDXGIFactory2,
    pub dcomp_device: IDCompositionDevice,
}

impl D3DContext {
    /// Creates a D3D11 device (hardware with WARP fallback), DXGI factory, and DirectComposition device.
    pub fn new() -> Result<Self> {
        let feature_levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];

        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;

        let hr = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };

        if hr.is_err() {
            tracing::warn!("Hardware D3D11 device creation failed, falling back to WARP");
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    None,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&feature_levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }
            .context("D3D11CreateDevice (WARP fallback) failed")?;
        }

        let device = device.context("D3D11CreateDevice returned null device")?;
        let context = context.context("D3D11CreateDevice returned null context")?;

        let dxgi_device: IDXGIDevice = device.cast().context("cast ID3D11Device -> IDXGIDevice")?;
        let adapter = unsafe { dxgi_device.GetAdapter() }.context("IDXGIDevice::GetAdapter")?;
        let dxgi_factory: IDXGIFactory2 =
            unsafe { adapter.GetParent() }.context("IDXGIAdapter::GetParent<IDXGIFactory2>")?;

        let dcomp_device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(&dxgi_device) }
                .context("DCompositionCreateDevice")?;

        Ok(Self {
            device,
            context,
            dxgi_factory,
            dcomp_device,
        })
    }

    /// Creates a per-window DXGI swapchain bound to a DirectComposition visual tree.
    pub fn create_window_target(
        &self,
        hwnd: HWND,
        width: u32,
        height: u32,
    ) -> Result<WindowRenderTarget> {
        let w = width.max(1);
        let h = height.max(1);

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };

        let swapchain = unsafe {
            self.dxgi_factory
                .CreateSwapChainForComposition(&self.device, &desc, None)
        }
        .context("CreateSwapChainForComposition")?;

        let dcomp_target = unsafe { self.dcomp_device.CreateTargetForHwnd(hwnd, true) }
            .context("IDCompositionDevice::CreateTargetForHwnd")?;
        let dcomp_visual = unsafe { self.dcomp_device.CreateVisual() }
            .context("IDCompositionDevice::CreateVisual")?;

        unsafe {
            dcomp_visual
                .SetContent(&swapchain)
                .context("IDCompositionVisual::SetContent")?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .context("IDCompositionTarget::SetRoot")?;
            self.dcomp_device
                .Commit()
                .context("IDCompositionDevice::Commit")?;
        }

        let mut target = WindowRenderTarget {
            swapchain,
            dcomp_target,
            dcomp_visual,
            upload_texture: None,
            upload_size: (0, 0),
            top_texture: None,
            top_state: (0, false),
            nav_texture: None,
            nav_width: 0,
            swapchain_size: (w, h),
        };
        target.clear_initial(self)?;
        Ok(target)
    }
}

/// Per-window DXGI swapchain, DirectComposition target/visual, and staging upload texture.
pub struct WindowRenderTarget {
    swapchain: IDXGISwapChain1,
    dcomp_target: IDCompositionTarget,
    dcomp_visual: IDCompositionVisual,
    upload_texture: Option<ID3D11Texture2D>,
    upload_size: (u32, u32),
    top_texture: Option<ID3D11Texture2D>,
    top_state: (u32, bool),
    nav_texture: Option<ID3D11Texture2D>,
    nav_width: u32,
    swapchain_size: (u32, u32),
}

impl Drop for WindowRenderTarget {
    fn drop(&mut self) {
        unsafe {
            let _ = self.dcomp_visual.SetContent(None);
            let _ = self.dcomp_target.SetRoot(None);
        }
    }
}

impl WindowRenderTarget {
    /// Resizes the DXGI swapchain buffers to match the new HWND client area.
    pub fn resize(&mut self, d3d: &D3DContext, width: u32, height: u32) -> Result<()> {
        let w = width.max(1);
        let h = height.max(1);
        if self.swapchain_size == (w, h) {
            return Ok(());
        }

        unsafe {
            d3d.context.Flush();
            self.swapchain.ResizeBuffers(
                2,
                w,
                h,
                DXGI_FORMAT_R8G8B8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )
        }
        .context("IDXGISwapChain1::ResizeBuffers")?;

        self.swapchain_size = (w, h);
        unsafe { d3d.dcomp_device.Commit() }.context("IDCompositionDevice::Commit after resize")?;
        Ok(())
    }

    /// Uploads an RGBA8 framebuffer to the D3D11 texture, copies to the swapchain backbuffer, and presents.
    pub fn render_frame(
        &mut self,
        d3d: &D3DContext,
        frame: &RgbaFrame,
        keymapper_enabled: bool,
    ) -> Result<()> {
        if !frame.is_valid() {
            anyhow::bail!(
                "invalid RgbaFrame for display {}: {}x{} ({} bytes)",
                frame.display_id,
                frame.width,
                frame.height,
                frame.data.len()
            );
        }

        self.ensure_upload_texture(d3d, frame.width, frame.height)?;
        let upload_tex = self
            .upload_texture
            .as_ref()
            .context("upload texture missing")?;

        unsafe {
            d3d.context.UpdateSubresource(
                upload_tex,
                0,
                None,
                frame.data.as_ptr().cast(),
                frame.stride(),
                0,
            );
        }

        let back_buffer: ID3D11Texture2D = unsafe { self.swapchain.GetBuffer(0) }
            .context("IDXGISwapChain1::GetBuffer(0)")?;

        let (sw, sh) = self.swapchain_size;
        let chrome_h = TOP_BAR_HEIGHT + NAV_BAR_HEIGHT;
        let content_h = sh.saturating_sub(chrome_h).max(1);
        if frame.width < sw || frame.height < content_h {
            Self::clear_back_buffer(d3d, &back_buffer)?;
        }

        let copy_w = frame.width.min(sw);
        let copy_h = frame.height.min(content_h);
        let src_box = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: copy_w,
            bottom: copy_h,
            back: 1,
        };

        unsafe {
            d3d.context.CopySubresourceRegion(
                &back_buffer,
                0,
                0,
                TOP_BAR_HEIGHT,
                0,
                upload_tex,
                0,
                Some(&src_box),
            );
        }

        self.draw_top_bar(d3d, &back_buffer, sw, sh, keymapper_enabled)?;
        self.draw_nav_bar(d3d, &back_buffer, sw, sh)?;

        unsafe {
            self.swapchain
                .Present(0, DXGI_PRESENT(0))
                .ok()
                .context("IDXGISwapChain1::Present")?;
            d3d.dcomp_device
                .Commit()
                .context("IDCompositionDevice::Commit")?;
        }

        Ok(())
    }

    pub fn refresh_chrome(&mut self, d3d: &D3DContext, keymapper_enabled: bool) -> Result<()> {
        let back_buffer: ID3D11Texture2D = unsafe { self.swapchain.GetBuffer(0) }
            .context("IDXGISwapChain1::GetBuffer(0) chrome")?;
        let (sw, sh) = self.swapchain_size;
        self.draw_top_bar(d3d, &back_buffer, sw, sh, keymapper_enabled)?;
        self.draw_nav_bar(d3d, &back_buffer, sw, sh)?;
        unsafe {
            self.swapchain
                .Present(0, DXGI_PRESENT(0))
                .ok()
                .context("IDXGISwapChain1::Present chrome")?;
            d3d.dcomp_device
                .Commit()
                .context("IDCompositionDevice::Commit chrome")?;
        }
        Ok(())
    }

    fn clear_initial(&mut self, d3d: &D3DContext) -> Result<()> {
        let back_buffer: ID3D11Texture2D = unsafe { self.swapchain.GetBuffer(0) }
            .context("IDXGISwapChain1::GetBuffer(0) initial")?;
        Self::clear_back_buffer(d3d, &back_buffer)?;
        let (sw, sh) = self.swapchain_size;
        self.draw_top_bar(d3d, &back_buffer, sw, sh, false)?;
        self.draw_nav_bar(d3d, &back_buffer, sw, sh)?;
        unsafe {
            self.swapchain
                .Present(0, DXGI_PRESENT(0))
                .ok()
                .context("IDXGISwapChain1::Present initial")?;
            d3d.dcomp_device
                .Commit()
                .context("IDCompositionDevice::Commit initial")?;
        }
        Ok(())
    }

    fn draw_top_bar(
        &mut self,
        d3d: &D3DContext,
        back_buffer: &ID3D11Texture2D,
        sw: u32,
        sh: u32,
        keymapper_enabled: bool,
    ) -> Result<()> {
        if sh <= TOP_BAR_HEIGHT + NAV_BAR_HEIGHT || sw == 0 {
            return Ok(());
        }
        if self.top_texture.is_none() || self.top_state != (sw, keymapper_enabled) {
            let rgba = build_top_bar_rgba(sw, TOP_BAR_HEIGHT, keymapper_enabled);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: sw,
                Height: TOP_BAR_HEIGHT,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: 0,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex: Option<ID3D11Texture2D> = None;
            unsafe { d3d.device.CreateTexture2D(&desc, None, Some(&mut tex)) }
                .context("CreateTexture2D for top bar")?;
            if let Some(ref t) = tex {
                unsafe {
                    d3d.context.UpdateSubresource(
                        t,
                        0,
                        None,
                        rgba.as_ptr().cast(),
                        sw * 4,
                        0,
                    );
                }
            }
            self.top_texture = tex;
            self.top_state = (sw, keymapper_enabled);
        }
        if let Some(ref top_tex) = self.top_texture {
            let top_box = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: sw,
                bottom: TOP_BAR_HEIGHT,
                back: 1,
            };
            unsafe {
                d3d.context.CopySubresourceRegion(
                    back_buffer,
                    0,
                    0,
                    0,
                    0,
                    top_tex,
                    0,
                    Some(&top_box),
                );
            }
        }
        Ok(())
    }

    fn draw_nav_bar(
        &mut self,
        d3d: &D3DContext,
        back_buffer: &ID3D11Texture2D,
        sw: u32,
        sh: u32,
    ) -> Result<()> {
        if sh <= NAV_BAR_HEIGHT || sw == 0 {
            return Ok(());
        }
        if self.nav_texture.is_none() || self.nav_width != sw {
            let rgba = build_nav_bar_rgba(sw, NAV_BAR_HEIGHT);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: sw,
                Height: NAV_BAR_HEIGHT,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: 0,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex: Option<ID3D11Texture2D> = None;
            unsafe { d3d.device.CreateTexture2D(&desc, None, Some(&mut tex)) }
                .context("CreateTexture2D for nav bar")?;
            if let Some(ref t) = tex {
                unsafe {
                    d3d.context.UpdateSubresource(
                        t,
                        0,
                        None,
                        rgba.as_ptr().cast(),
                        sw * 4,
                        0,
                    );
                }
            }
            self.nav_texture = tex;
            self.nav_width = sw;
        }
        if let Some(ref nav_tex) = self.nav_texture {
            let nav_y = sh - NAV_BAR_HEIGHT;
            let nav_box = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: sw,
                bottom: NAV_BAR_HEIGHT,
                back: 1,
            };
            unsafe {
                d3d.context.CopySubresourceRegion(
                    back_buffer,
                    0,
                    0,
                    nav_y,
                    0,
                    nav_tex,
                    0,
                    Some(&nav_box),
                );
            }
        }
        Ok(())
    }

    fn clear_back_buffer(d3d: &D3DContext, back_buffer: &ID3D11Texture2D) -> Result<()> {
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        unsafe {
            d3d.device
                .CreateRenderTargetView(back_buffer, None, Some(&mut rtv))
        }
        .context("CreateRenderTargetView")?;
        if let Some(rtv) = rtv {
            let color = [0.06_f32, 0.06, 0.08, 1.0];
            unsafe {
                d3d.context.ClearRenderTargetView(&rtv, &color);
            }
        }
        Ok(())
    }

    fn ensure_upload_texture(&mut self, d3d: &D3DContext, width: u32, height: u32) -> Result<()> {
        if self.upload_texture.is_some() && self.upload_size == (width, height) {
            return Ok(());
        }

        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: 0,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };

        let mut tex: Option<ID3D11Texture2D> = None;
        unsafe { d3d.device.CreateTexture2D(&desc, None, Some(&mut tex)) }
            .context("CreateTexture2D for RGBA8 upload")?;

        self.upload_texture = tex;
        self.upload_size = (width, height);
        Ok(())
    }
}

fn build_top_bar_rgba(width: u32, height: u32, keymapper_enabled: bool) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut buf = vec![0u8; w * h * 4];
    for y in 0..h {
        let is_border = y + 1 == h;
        let (r, g, b) = if is_border {
            (46u8, 46u8, 56u8)
        } else {
            (20u8, 22u8, 29u8)
        };
        for x in 0..w {
            let off = (y * w + x) * 4;
            buf[off] = r;
            buf[off + 1] = g;
            buf[off + 2] = b;
            buf[off + 3] = 255;
        }
    }

    let cy = (h / 2) as i32;
    let fg = [212u8, 214u8, 224u8, 255u8];
    let accent = [56u8, 189u8, 248u8, 255u8];
    let set_px = |buf: &mut [u8], px: i32, py: i32, col: [u8; 4]| {
        if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
            let off = ((py as usize) * w + (px as usize)) * 4;
            buf[off..off + 4].copy_from_slice(&col);
        }
    };

    // 1. Left third: Rotate icon (circular arc + arrow)
    let cx_rot = (w / 6) as i32;
    for dy in -6i32..=6i32 {
        for dx in -6i32..=6i32 {
            let d2 = dx * dx + dy * dy;
            if (20..=40).contains(&d2) && !(dx > 2 && dy > 2) {
                set_px(&mut buf, cx_rot + dx, cy + dy, fg);
            }
        }
    }
    set_px(&mut buf, cx_rot + 5, cy - 2, fg);
    set_px(&mut buf, cx_rot + 6, cy - 2, fg);
    set_px(&mut buf, cx_rot + 4, cy - 1, fg);

    // 2. Center third: Screenshot camera icon (rect + lens circle)
    let cx_shot = (w / 2) as i32;
    for dy in -5i32..=5i32 {
        for dx in -7i32..=7i32 {
            if dx.abs() >= 6 || dy.abs() >= 4 {
                set_px(&mut buf, cx_shot + dx, cy + dy, fg);
            }
        }
    }
    for dy in -2i32..=2i32 {
        for dx in -2i32..=2i32 {
            if dx * dx + dy * dy <= 5 {
                set_px(&mut buf, cx_shot + dx, cy + dy, fg);
            }
        }
    }

    // 3. Right third: Keymapper keyboard icon (cyan when active)
    let cx_keys = (w * 5 / 6) as i32;
    let key_col = if keymapper_enabled { accent } else { fg };
    for dy in -4i32..=4i32 {
        for dx in -8i32..=8i32 {
            if dx.abs() >= 7 || dy.abs() >= 3 {
                set_px(&mut buf, cx_keys + dx, cy + dy, key_col);
            } else if (dx + 4) % 3 == 0 && dy.abs() == 1 {
                set_px(&mut buf, cx_keys + dx, cy + dy, key_col);
            }
        }
    }

    buf
}

fn build_nav_bar_rgba(width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut buf = vec![0u8; w * h * 4];
    for y in 0..h {
        let is_border = y == 0;
        let (r, g, b) = if is_border {
            (48u8, 48u8, 58u8)
        } else {
            (22u8, 22u8, 28u8)
        };
        for x in 0..w {
            let off = (y * w + x) * 4;
            buf[off] = r;
            buf[off + 1] = g;
            buf[off + 2] = b;
            buf[off + 3] = 255;
        }
    }

    let cy = (h / 2) as i32;
    let fg = [212u8, 212u8, 220u8, 255u8];
    let set_px = |buf: &mut [u8], px: i32, py: i32| {
        if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
            let off = ((py as usize) * w + (px as usize)) * 4;
            buf[off..off + 4].copy_from_slice(&fg);
        }
    };

    // 1. Left third: Back triangle (◀)
    let cx_back = (w / 6) as i32;
    for dy in -6i32..=6i32 {
        let span = 6 - dy.abs();
        for dx in -span..=0 {
            set_px(&mut buf, cx_back + dx + 3, cy + dy);
        }
    }

    // 2. Center third: Home ring (●)
    let cx_home = (w / 2) as i32;
    for dy in -7i32..=7i32 {
        for dx in -7i32..=7i32 {
            let d2 = dx * dx + dy * dy;
            if (20..=49).contains(&d2) {
                set_px(&mut buf, cx_home + dx, cy + dy);
            }
        }
    }

    // 3. Right third: Recents square (■)
    let cx_recents = (w * 5 / 6) as i32;
    for dy in -6i32..=6i32 {
        for dx in -6i32..=6i32 {
            if dx.abs() >= 5 || dy.abs() >= 5 {
                set_px(&mut buf, cx_recents + dx, cy + dy);
            }
        }
    }

    buf
}
