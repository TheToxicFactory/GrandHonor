use std::cell::Cell;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{FONT, SLIDER};

const TBM_GETTHUMBRECT: u32 = WM_USER + 25;
const TBM_GETCHANNELRECT: u32 = WM_USER + 26;

#[derive(Clone, Copy)]
struct Palette {
    background: COLORREF,
    surface: COLORREF,
    pressed: COLORREF,
    border: COLORREF,
    text: COLORREF,
    disabled: COLORREF,
    accent: COLORREF,
    sun: COLORREF,
}

const fn rgb(value: u32) -> COLORREF {
    COLORREF((value >> 16) | (value & 0x00ff00) | ((value & 255) << 16))
}

thread_local! {
    static PALETTE: Cell<Option<Palette>> = const { Cell::new(None) };
    static BACKGROUND: Cell<HBRUSH> = const { Cell::new(HBRUSH(std::ptr::null_mut())) };
}

static DARK: Palette = Palette {
    background: rgb(0x262626), surface: rgb(0x303030), pressed: rgb(0x464646),
    border: rgb(0x4d4d4d), text: rgb(0xf5f5f5), disabled: rgb(0xa6a6a6), accent: rgb(0x60cdff),
    sun: rgb(0xffd452),
};
static LIGHT: Palette = Palette {
    background: rgb(0xf4f4f4), surface: rgb(0xffffff), pressed: rgb(0xe4e4e4),
    border: rgb(0xd0d0d0), text: rgb(0x1b1b1b), disabled: rgb(0x555555), accent: rgb(0x005fb8),
    sun: rgb(0xb45309),
};

pub(super) fn initialize() -> bool {
    let mut contrast = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize,
            Some((&raw mut contrast).cast()), Default::default());
    }
    if contrast.dwFlags.0 & HCF_HIGHCONTRASTON.0 != 0 { return false; }
    let light = !super::super::is_dark_theme();
    let palette = Palette {
        accent: rgb(crate::osd::shell_accent(light)),
        ..if light { LIGHT } else { DARK }
    };
    let brush = unsafe { CreateSolidBrush(palette.background) };
    if brush.is_invalid() { return false; }
    BACKGROUND.set(brush);
    PALETTE.set(Some(palette));
    true
}

pub(super) fn release() {
    PALETTE.set(None);
    let brush = BACKGROUND.replace(HBRUSH::default());
    if !brush.is_invalid() { unsafe { let _ = DeleteObject(brush.into()); } }
}

// Win32 DRAWITEMSTRUCT, NMHDR and NMCUSTOMDRAW.
#[repr(C)]
struct DrawItem {
    kind: u32, id: u32, item: u32, action: u32, state: u32,
    hwnd: HWND, dc: HDC, rect: RECT, item_data: usize,
}

#[repr(C)]
struct NotifyHeader { hwnd: HWND, id: usize, code: u32 }

#[repr(C)]
struct CustomDraw {
    hdr: NotifyHeader, stage: u32, dc: HDC, rect: RECT, item: usize,
    state: u32, item_data: LPARAM,
}

pub(super) fn paint(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let palette = PALETTE.get()?;
    unsafe {
        match message {
            WM_ERASEBKGND => {
                let mut rect = RECT::default();
                GetClientRect(hwnd, &mut rect).ok()?;
                FillRect(HDC(wp.0 as *mut _), &rect, BACKGROUND.get());
                Some(LRESULT(1))
            }
            WM_CTLCOLORSTATIC => {
                let dc = HDC(wp.0 as *mut _);
                let id = GetDlgCtrlID(HWND(lp.0 as *mut _));
                SetTextColor(dc, if id == super::SUN { palette.sun }
                    else if id == super::VALUE { palette.accent } else { palette.text });
                SetBkMode(dc, TRANSPARENT);
                Some(LRESULT(BACKGROUND.get().0 as isize))
            }
            WM_DRAWITEM => {
                let item = (lp.0 as *const DrawItem).as_ref()?;
                if item.kind != 4 { return None; } // ODT_BUTTON
                draw_button(item, &palette);
                Some(LRESULT(1))
            }
            WM_NOTIFY => {
                let header = (lp.0 as *const NotifyHeader).as_ref()?;
                if header.id != SLIDER as usize || header.code != (-12i32 as u32) { return None; } // NM_CUSTOMDRAW
                let draw = (lp.0 as *const CustomDraw).as_ref()?;
                if draw.stage != 1 { return None; } // CDDS_PREPAINT
                draw_slider(draw, &palette);
                Some(LRESULT(4)) // CDRF_SKIPDEFAULT
            }
            _ => None,
        }
    }
}

fn rounded(dc: HDC, rect: RECT, radius: i32, fill: COLORREF, border: COLORREF) {
    unsafe {
        let old_brush = SelectObject(dc, GetStockObject(DC_BRUSH));
        let old_pen = SelectObject(dc, GetStockObject(DC_PEN));
        let old_fill = SetDCBrushColor(dc, fill);
        let old_border = SetDCPenColor(dc, border);
        let _ = RoundRect(dc, rect.left, rect.top, rect.right, rect.bottom, radius, radius);
        SetDCBrushColor(dc, old_fill);
        SetDCPenColor(dc, old_border);
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
    }
}

fn draw_button(item: &DrawItem, palette: &Palette) {
    let selected = item.state & 1 != 0;
    let disabled = item.state & 4 != 0;
    let focused = item.state & 16 != 0;
    let mut rect = item.rect;
    let fill = if selected { palette.pressed } else { palette.surface };
    let border = if focused { palette.accent } else { palette.border };
    unsafe {
        FillRect(item.dc, &rect, BACKGROUND.get());
        rounded(item.dc, rect, (rect.bottom - rect.top) / 3, fill, border);
        let mut text = [0u16; 128];
        let size = GetWindowTextW(item.hwnd, &mut text).max(0) as usize;
        let old_font = SelectObject(item.dc, FONT.get().into());
        SetTextColor(item.dc, if disabled { palette.disabled } else { palette.text });
        SetBkMode(item.dc, TRANSPARENT);
        DrawTextW(item.dc, &mut text[..size], &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        SelectObject(item.dc, old_font);
    }
}

fn draw_slider(draw: &CustomDraw, palette: &Palette) {
    let mut bounds = RECT::default();
    let mut channel = RECT::default();
    let mut native_thumb = RECT::default();
    let hwnd = draw.hdr.hwnd;
    unsafe {
        if GetClientRect(hwnd, &mut bounds).is_err() { return; }
        FillRect(draw.dc, &bounds, BACKGROUND.get());
        SendMessageW(hwnd, TBM_GETCHANNELRECT, None, Some(LPARAM((&raw mut channel) as isize)));
        SendMessageW(hwnd, TBM_GETTHUMBRECT, None, Some(LPARAM((&raw mut native_thumb) as isize)));
        let enabled = windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(hwnd).as_bool();
        let focused = GetFocus() == hwnd;
        let height = bounds.bottom - bounds.top;
        let y = bounds.top + height / 2;
        let size = (height / 7).max(4);
        // The channel is wider than the thumb's travel. Use the native center so the painted
        // thumb and its hit target align at the ends as well as in the middle.
        let x = native_thumb.left + (native_thumb.right - native_thumb.left) / 2;
        let track = RECT { top: y - size / 2, bottom: y + size / 2, left: channel.left, right: channel.right };
        rounded(draw.dc, track, size, palette.border, palette.border);
        if enabled && x > track.left {
            let fill = RECT { right: x, ..track };
            rounded(draw.dc, fill, size, palette.accent, palette.accent);
        }
        let radius = (height / 4).max(7);
        let thumb = RECT { top: y - radius, bottom: y + radius, left: x - radius, right: x + radius };
        rounded(draw.dc, thumb, radius * 2, palette.surface, if focused { palette.accent } else { palette.border });
        let radius = radius / 2;
        let dot = RECT { top: y - radius, bottom: y + radius, left: x - radius, right: x + radius };
        let ink = if enabled { palette.accent } else { palette.disabled };
        rounded(draw.dc, dot, radius * 2, ink, ink);
    }
}
