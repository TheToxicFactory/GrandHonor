#pragma once
#include <chrono>
#include <cmath>
#include <dwmapi.h>
#include <shellscalingapi.h>
#include <winrt/Microsoft.UI.Composition.h>

namespace gh {
// DWM normally casts a shadow around the entire HWND, ignoring its clip.
// While clipped, give DWM a matching frame with no backing bitmap, input,
// activation or taskbar entry. It carries only the real system shadow.
struct RevealShadow {
    HWND frame{};

    static LRESULT CALLBACK proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
        if (msg == WM_NCCALCSIZE)
            return 0;
        if (msg == WM_NCHITTEST)
            return HTTRANSPARENT;
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    static void corners(HWND hwnd, DWM_WINDOW_CORNER_PREFERENCE value) {
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &value, sizeof(value));
    }
    void follow(HWND panel, RECT bounds) {
        if (!frame) {
            WNDCLASSW wc{};
            wc.hInstance = GetModuleHandleW(nullptr);
            wc.lpfnWndProc = proc;
            wc.lpszClassName = L"GrandHonorRevealShadow";
            if (!RegisterClassW(&wc) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS)
                return;
            frame = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW |
                                       WS_EX_TRANSPARENT | WS_EX_TOPMOST,
                                   wc.lpszClassName, L"", WS_POPUP | WS_DLGFRAME, 0, 0, 0, 0,
                                   nullptr, nullptr, wc.hInstance, nullptr);
            if (!frame)
                return;
            BOOL disabled = TRUE;
            COLORREF border = DWMWA_COLOR_NONE;
            DwmSetWindowAttribute(frame, DWMWA_TRANSITIONS_FORCEDISABLED, &disabled, sizeof(disabled));
            DwmSetWindowAttribute(frame, DWMWA_BORDER_COLOR, &border, sizeof(border));
            corners(frame, DWMWCP_ROUND);
        }
        SetWindowPos(frame, panel, bounds.left, bounds.top, bounds.right - bounds.left,
                     bounds.bottom - bounds.top, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER);
    }
    void reset() {
        if (frame) {
            DestroyWindow(frame);
            frame = nullptr;
        }
    }
    ~RevealShadow() { reset(); }
};

// Allocate the WinUI surface at its final size once. Resizing the swap chain on
// every frame exposes black, not-yet-presented pixels along two moving edges.
struct Reveal {
    using Clock = std::chrono::steady_clock;
    RECT full{}, tray{}, last{};
    RevealShadow shadow;
    POINT anchor{};
    double scale{1}, extent{}, opacity{}, from{}, fade{};
    Clock::time_point start{};
    double elapsed{}, previous_opacity{-1};
    bool closing{}, animated{};

    void prepare(int const *icon, bool compact) {
        if (icon)
            tray = {icon[0], icon[1], icon[2], icon[3]};
        POINT point{(tray.left + tray.right) / 2, (tray.top + tray.bottom) / 2};
        if (!icon) GetCursorPos(&point);
        auto monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        MONITORINFO info{sizeof(info)};
        check_bool(GetMonitorInfoW(monitor, &info));
        UINT dx = 96, dy = 96;
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &dx, &dy);
        scale = dx / 96.;
        auto work = info.rcWork;
        long margin = lround(12 * scale);
        InflateRect(&work, -margin, -margin);
        long width = std::min(work.right - work.left, lround((compact ? 340 : 820) * scale));
        long height = std::min(work.bottom - work.top, lround((compact ? 128 : 608) * scale));
        if (!icon)
            point = {work.right, work.bottom};
        long left = std::clamp(point.x - width / 2, work.left, work.right - width);
        long top = std::clamp(point.y - height / 2, work.top, work.bottom - height);
        full = {left, top, left + width, top + height};
        anchor = {std::clamp(point.x - left, 0L, width), std::clamp(point.y - top, 0L, height)};
        BOOL enabled{};
        animated = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &enabled, 0) && enabled;
    }
    void reverse() {
        closing = true;
        from = extent;
        fade = opacity;
        elapsed = 0;
        start = Clock::now();
    }
    bool step(HWND hwnd, Microsoft::UI::Composition::Visual const &content, bool first = false) {
        auto now = Clock::now();
        // A delayed layout must not skip the entire expansion in one jump.
        double delta = std::chrono::duration<double, std::milli>(now - start).count();
        start = now;
        // A closing topmost flyout must release the desktop on schedule even
        // when only the low-frequency occlusion watchdog is running.
        // Opening advances in real time. A 24 ms cap stretched the 260 ms reveal to twice
        // that whenever the compositor delivered frames slowly, which is exactly when the
        // wait is felt most; a stall still cannot skip the whole expansion in one frame.
        elapsed = first ? 0. : elapsed + (closing ? delta : std::min(delta, 100.));
        double ms = animated ? elapsed : 1000.;
        if (closing) {
            opacity = fade * std::pow(1 - std::min(1., ms / 135.), 2);
            double t = std::min(1., ms / 210.);
            // Smooth both ends in physical size, including a reversal mid-open.
            double remaining = (1 - t) * (1 - t) * (1 + 2 * t);
            extent = 1 - std::cbrt(1 - (1 - std::pow(1 - from, 3)) * remaining);
        } else {
            opacity = 1 - std::pow(1 - std::clamp((ms - 55) / 185., 0., 1.), 3);
            extent = std::min(1., ms / 260.);
        }
        // Update only the compositor visual. The XAML tree keeps its layout.
        if (first || opacity != previous_opacity) {
            content.Opacity(static_cast<float>(opacity));
            previous_opacity = opacity;
        }
        auto grow = [&](long span, double seed, double t) {
            return lround(span - (span - std::min(double(span), seed * scale)) * std::pow(1 - t, 3));
        };
        long w = full.right - full.left, h = full.bottom - full.top;
        long width = grow(w, 44, extent), height = grow(h, 20, std::max(0., (extent - .08) / .92));
        auto left = std::clamp(anchor.x - width / 2, 0L, w - width);
        auto top = std::clamp(anchor.y - height / 2, 0L, h - height);
        RECT next{left, top, left + width, top + height};
        if (!EqualRect(&last, &next)) {
            // Restore the unmodified DWM surface when fully open. On success
            // Windows owns the region and releases it on replacement or close.
            HRGN clip{};
            if (width != w || height != h) {
                int diameter = std::min<long>({width, height, lround(16 * scale)});
                clip = CreateRoundRectRgn(left, top, next.right + 1, next.bottom + 1, diameter, diameter);
                if (!clip)
                    throw_last_error();
            }
            if (clip && !shadow.frame)
                RevealShadow::corners(hwnd, DWMWCP_DONOTROUND);
            RECT bounds = next;
            OffsetRect(&bounds, full.left, full.top);
            // On exit shrink the shadow first. If Windows presents between calls,
            // the shadow must stay underneath the visible face, never outside it.
            if (clip && closing)
                shadow.follow(hwnd, bounds);
            if (!SetWindowRgn(hwnd, clip, TRUE)) {
                if (clip)
                    DeleteObject(clip);
                throw_hresult(E_FAIL);
            }
            if (clip && !first && !closing) {
                shadow.follow(hwnd, bounds);
            } else if (!clip) {
                RevealShadow::corners(hwnd, DWMWCP_ROUND);
                shadow.reset();
            }
            last = next;
        }
        return closing ? ms >= 210. : extent >= 1. && opacity == 1;
    }
};
} // namespace gh
