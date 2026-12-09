//! Windows Composition blurs only the moving capsule. The foreground plate supplies the theme tint.

use std::sync::OnceLock;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, LWA_ALPHA, RegisterClassExW, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_core::w;

fn window_instance() -> Option<HINSTANCE> {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    let instance = unsafe { GetModuleHandleW(None) }.ok()?.into();
    REGISTERED
        .get_or_init(|| unsafe {
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: w!("GrandHonorOsdBackdrop"),
                ..Default::default()
            }) != 0
        })
        .then_some(instance)
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Shape {
    pub bounds: RECT,
    pub corner_width: i32,
    pub corner_height: i32,
    pub opacity: u8,
}

use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionEffectSourceParameter, Compositor};
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, Result, implement};
use windows_numerics::Vector2;

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct GaussianBlur {
    source: IGraphicsEffectSource,
}

impl IGraphicsEffectSource_Impl for GaussianBlur_Impl {}

impl IGraphicsEffect_Impl for GaussianBlur_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::from("DesktopBlur"))
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for GaussianBlur_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        // CLSID_D2D1GaussianBlur
        Ok(GUID::from_u128(0x1feb6d69_2fe6_4ac9_8c58_1d7f93e7a6a5))
    }

    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match index {
            0 => PropertyValue::CreateSingle(18.0), // StandardDeviation
            1 => PropertyValue::CreateUInt32(1),    // Balanced
            2 => PropertyValue::CreateUInt32(1),    // Hard border
            _ => return Err(E_INVALIDARG.into()),
        }?
        .cast()
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        Ok(self.source.clone())
    }
}

use windows::UI::Composition::{CompositionRoundedRectangleGeometry, SpriteVisual};
use windows::Win32::UI::WindowsAndMessaging::WS_EX_NOREDIRECTIONBITMAP;

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(hwnd: HWND, attr: u32, data: &u32, size: u32) -> i32;
}

thread_local! {
    static QUEUE: std::cell::OnceCell<DispatcherQueueController> = const { std::cell::OnceCell::new() };
}

pub(super) struct Backdrop {
    hwnd: HWND,

    shape: Option<Shape>,
    _target: DesktopWindowTarget,
    visual: SpriteVisual,
    geometry: CompositionRoundedRectangleGeometry,
}

impl Backdrop {
    pub fn new() -> Option<Self> {
        Self::create().ok()
    }
    fn create() -> Result<Self> {
        let instance = window_instance().ok_or(E_NOTIMPL)?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT,
                w!("GrandHonorOsdBackdrop"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?
        };
        let result = Self::attach(hwnd);
        if result.is_err() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        result
    }

    fn attach(hwnd: HWND) -> Result<Self> {
        unsafe {
            windows_core::HRESULT(DwmSetWindowAttribute(hwnd, 17, &1, 4)).ok()?;
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        }
        QUEUE.with(|queue| {
            if queue.get().is_none() {
                let controller = unsafe {
                    CreateDispatcherQueueController(DispatcherQueueOptions {
                        dwSize: size_of::<DispatcherQueueOptions>() as u32,
                        threadType: DQTYPE_THREAD_CURRENT,
                        apartmentType: DQTAT_COM_STA,
                    })?
                };
                let _ = queue.set(controller);
            }
            Ok::<_, windows_core::Error>(())
        })?;
        let compositor = Compositor::new()?;
        let interop = compositor.cast::<ICompositorDesktopInterop>()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
        let geometry = compositor.CreateRoundedRectangleGeometry()?;
        let clip = compositor.CreateGeometricClipWithGeometry(&geometry)?;
        let visual = compositor.CreateSpriteVisual()?;
        visual.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        visual.SetClip(&clip)?;
        {
            let source = HSTRING::from("Desktop");
            let parameter = CompositionEffectSourceParameter::Create(&source)?;
            let effect: IGraphicsEffect = GaussianBlur {
                source: parameter.cast()?,
            }
            .into();
            let brush = compositor.CreateEffectFactory(&effect)?.CreateBrush()?;
            brush.SetSourceParameter(&source, &compositor.CreateHostBackdropBrush()?)?;
            visual.SetBrush(&brush)?;
        }
        target.SetRoot(&visual)?;
        Ok(Self {
            hwnd,
            shape: None,
            _target: target,
            visual,
            geometry,
        })
    }

    pub fn show(&mut self, foreground: HWND, shape: Shape) -> bool {
        if self.shape == Some(shape) {
            return true;
        }
        let bounds = shape.bounds;
        let width = bounds.right - bounds.left;
        let height = bounds.bottom - bounds.top;
        if self
            .geometry
            .SetSize(Vector2 {
                X: width as f32,
                Y: height as f32,
            })
            .is_err()
            || self
                .geometry
                .SetCornerRadius(Vector2 {
                    X: shape.corner_width as f32 * 0.5,
                    Y: shape.corner_height as f32 * 0.5,
                })
                .is_err()
            || self
                .visual
                .SetOpacity(f32::from(shape.opacity) / 255.0)
                .is_err()
            || unsafe {
                SetWindowPos(
                    self.hwnd,
                    Some(foreground),
                    bounds.left,
                    bounds.top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            }
            .is_err()
        {
            return false;
        }
        self.shape = Some(shape);
        true
    }

    pub fn hide(&mut self) {
        if self.shape.take().is_some() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
