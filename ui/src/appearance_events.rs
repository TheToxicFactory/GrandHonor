//! Listen only for broadcasts that change the window material or its colours.
use gpui::{Context, Window};
use std::cell::Cell;
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::UISettings;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Power::{
    POWERBROADCAST_SETTING, RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
};
use windows::Win32::UI::Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_POWERSETTINGCHANGE, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
    WM_DWMCOLORIZATIONCOLORCHANGED, WM_DWMCOMPOSITIONCHANGED, WM_NCDESTROY, WM_POWERBROADCAST,
    RemovePropW, SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING,
    SWP_NOZORDER, SetWindowPos, WM_MOVE, WM_SETTINGCHANGE, WM_SIZE, WM_THEMECHANGED,
};

const ENERGY_SAVER: windows::core::GUID =
    windows::core::GUID::from_u128(0x550e8400_e29b_41d4_a716_446655440000);
const BATTERY_SAVER: windows::core::GUID =
    windows::core::GUID::from_u128(0xe00958c0_c213_4ace_ac77_fecced2eeea5);

// Wait for Windows to report the initial mode before allowing Acrylic.
thread_local! { static ENERGY_SAVING: Cell<Option<bool>> = const { Cell::new(None) }; }
thread_local! { static REVEAL_RESIZE: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) }; }
const SUBCLASS_ID: usize = 1;

pub(super) fn observes_window(hwnd: HWND) -> bool {
    unsafe { GetWindowSubclass(hwnd, Some(appearance_message), SUBCLASS_ID, None) }.as_bool()
}

pub(super) fn keep_full_viewport<T>(hwnd: HWND, action: impl FnOnce() -> T) -> T {
    let previous = REVEAL_RESIZE.replace(hwnd);
    let result = action();
    REVEAL_RESIZE.set(previous);
    result
}

/// Keep GPUI's full-size viewport and swap chain while DWM reveals the actual window.
pub(super) fn position_reveal(hwnd: HWND, rect: windows::Win32::Foundation::RECT) -> bool {
    const FLAGS: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(
        SWP_NOACTIVATE.0 | SWP_NOZORDER.0 | SWP_NOOWNERZORDER.0 | SWP_NOSENDCHANGING.0,
    );
    keep_full_viewport(hwnd, || unsafe {
        SetWindowPos(hwnd, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, FLAGS).is_ok()
    })
}

pub(super) fn energy_saving() -> Option<bool> {
    ENERGY_SAVING.get()
}

pub(super) fn contrast_theme_enabled() -> bool {
    #[repr(C)]
    struct HighContrast {
        size: u32,
        flags: u32,
        default_scheme: windows::core::PWSTR,
    }
    const HCF_HIGHCONTRASTON: u32 = 1;
    let size = size_of::<HighContrast>() as u32;
    let mut theme = HighContrast { size, flags: 0, default_scheme: windows::core::PWSTR::null() };
    let status = unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, Some((&raw mut theme).cast()), Default::default())
    };
    status.is_ok() && theme.flags & HCF_HIGHCONTRASTON != 0
}

struct Subscription {
    changed: async_channel::Sender<()>,
    snapshot: async_channel::Sender<()>,
    power: Vec<windows::Win32::System::Power::HPOWERNOTIFY>,
    settings: Option<UISettings>,
    effects: Option<i64>,
    motion: Option<i64>,
}

unsafe extern "system" fn appearance_message(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if matches!(msg, WM_MOVE | WM_SIZE) && REVEAL_RESIZE.get() == hwnd {
        return LRESULT(0);
    }
    if msg == WM_NCDESTROY {
        unsafe {
            let _ = RemovePropW(hwnd, windows::core::w!("GrandHonor.Panel.Closing"));
            let _ = RemovePropW(hwnd, windows::core::w!("GrandHonor.Panel.ClosingFromTrayClick"));
        }
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(appearance_message), id);
            let subscription = Box::from_raw(data as *mut Subscription);
            if let Some(settings) = subscription.settings {
                if let Some(token) = subscription.effects { let _ = settings.RemoveAdvancedEffectsEnabledChanged(token); }
                if let Some(token) = subscription.motion { let _ = settings.RemoveAnimationsEnabledChanged(token); }
            }
            for power in subscription.power {
                let _ = UnregisterPowerSettingNotification(power);
            }
        }
    } else if msg == grandhonor_core::protocol::PANEL_STATE_CHANGED_MESSAGE {
        let subscription = unsafe { &*(data as *const Subscription) };
        let _ = subscription.snapshot.try_send(());
    } else if matches!(
        msg,
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DWMCOLORIZATIONCOLORCHANGED | WM_DWMCOMPOSITIONCHANGED | WM_POWERBROADCAST
    ) {
        if msg == WM_POWERBROADCAST && wp.0 == PBT_POWERSETTINGCHANGE as usize
            && let Some(setting) = unsafe { (lp.0 as *const POWERBROADCAST_SETTING).as_ref() }
            && setting.PowerSetting == ENERGY_SAVER && setting.DataLength == 4 {
            let value = unsafe { setting.Data.as_ptr().cast::<u32>().read_unaligned() };
            // Both STANDARD and HIGH_SAVINGS are Energy Saver modes, including on AC.
            ENERGY_SAVING.set(Some(value != 0));
        }
        // Never enter GPUI from the window procedure or block the message pump.
        let subscription = unsafe { &*(data as *const Subscription) };
        let _ = subscription.changed.try_send(());
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

pub(super) fn observe(window: &Window, cx: &mut Context<super::Panel>) {
    let Some(raw) = super::window_hwnd(window) else {
        return;
    };
    let hwnd = HWND(raw as *mut _);
    let (changed, events) = async_channel::bounded(1);
    let (snapshot, invalidations) = async_channel::bounded(1);
    let mut subscription = Box::new(Subscription {
        changed: changed.clone(),
        snapshot,
        power: Vec::new(),
        effects: None,
        motion: None,
        settings: UISettings::new().ok(),
    });
    unsafe {
        let data = (&mut *subscription as *mut Subscription) as usize;
        if !SetWindowSubclass(hwnd, Some(appearance_message), SUBCLASS_ID, data).as_bool() {
            return;
        }
        if let Some(settings) = &subscription.settings {
            let motion = changed.clone();
            subscription.effects = settings.AdvancedEffectsEnabledChanged(&TypedEventHandler::new(move |_, _| {
                let _ = changed.try_send(());
                Ok(())
            })).ok();
            subscription.motion = settings.AnimationsEnabledChanged(&TypedEventHandler::new(move |_, _| {
                let _ = motion.try_send(());
                Ok(())
            })).ok();
        }
        // Windows 11 24H2 introduced ENERGY_SAVER_STATUS. Older releases send POWER_SAVING_STATUS.
        for guid in [ENERGY_SAVER, BATTERY_SAVER] {
            if let Ok(handle) =
                RegisterPowerSettingNotification(HANDLE(hwnd.0), &guid, DEVICE_NOTIFY_WINDOW_HANDLE)
            {
                subscription.power.push(handle);
            }
        }
        let _ = Box::into_raw(subscription); // released on WM_NCDESTROY
    }
    cx.spawn(async move |panel, cx| {
        while invalidations.recv().await.is_ok() {
            if panel.update(cx, |panel, cx| panel.invalidate_snapshot(cx)).is_err() { break; }
        }
    }).detach();
    cx.spawn_in(window, async move |panel, cx| {
        while events.recv().await.is_ok() {
            if panel
                .update_in(cx, |_, window, cx| {
                    super::refresh_accent();
                    super::refresh_window_effects(window);
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}
