#pragma once
#define NOMINMAX
#include <windows.h>
#undef GetCurrentTime
#include <algorithm>
#include <functional>
#include <optional>
#include <vector>
#include <winrt/Microsoft.UI.Dispatching.h>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.UI.h>
namespace gh {
using namespace winrt;
namespace x = Microsoft::UI::Xaml;
namespace c = x::Controls;
using Json = Windows::Data::Json::JsonObject;
inline bool has(Json const &j, wchar_t const *key, Windows::Data::Json::JsonValueType type) {
    return j && j.HasKey(key) && j.GetNamedValue(key).ValueType() == type;
}
inline hstring str(Json const &j, wchar_t const *key = L"text") {
    return has(j, key, Windows::Data::Json::JsonValueType::String) ? j.GetNamedString(key) : hstring{};
}
inline bool flag(Json const &j, wchar_t const *key) {
    return has(j, key, Windows::Data::Json::JsonValueType::Boolean) && j.GetNamedBoolean(key);
}
inline double numeric(Json const &j, wchar_t const *key, double fallback = -1) {
    return has(j, key, Windows::Data::Json::JsonValueType::Number) ? j.GetNamedNumber(key) : fallback;
}
inline std::optional<unsigned> command(Json const &j, wchar_t const *key = L"command") {
    auto n = numeric(j, key);
    if (n < 1 || n >= UINT_MAX)
        return {};
    return static_cast<unsigned>(n);
}
inline std::vector<Json> children(Json const &j, wchar_t const *key = L"children") {
    std::vector<Json> out;
    if (!has(j, key, Windows::Data::Json::JsonValueType::Array))
        return out;
    auto a = j.GetNamedArray(key);
    if (a)
        for (auto const &v : a)
            out.push_back(v.GetObject());
    return out;
}
inline hstring tr(hstring const &language, wchar_t const *ru, wchar_t const *en, wchar_t const *zh) {
    return language == L"ru" ? ru : language == L"zh" ? zh : en;
}
constexpr unsigned brightness = 0xfffffe00;
constexpr unsigned sdr_white = 0xfffffc00; // SDR_WHITE_BASE: steps 0..100
constexpr unsigned video_hdr = sdr_white + 128;
constexpr bool live_level(unsigned id) {
    return (id >= sdr_white && id <= sdr_white + 100) || (id >= video_hdr && id < video_hdr + 133);
}
struct Actions {
    hstring language;
    std::function<void(unsigned)> send;
    std::function<void(Json const &)> navigate;
    std::function<x::FrameworkElement(int)> brightness_slider;
    std::function<x::FrameworkElement(Json const &)> sdr_slider;
    std::function<void(bool)> hold;    // a menu is open: leave the page alone
    std::function<void()> refresh;      // a menu closed: ask again, rebuild only what differs
    std::function<void(unsigned, c::ToggleSwitch const &)> bind_switch;
};
x::FrameworkElement render_control(Json const &item, Actions const &actions);
struct Sensors {
    x::FrameworkElement view{nullptr};
    std::function<void(Json const &)> update;
};
Sensors make_sensors(Json const &pins, Actions const &actions);
} // namespace gh
