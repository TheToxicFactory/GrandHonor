#include "common.h"
#include "photo.h"
#include "motion.h"
#include "runtime.h"
#include <commctrl.h>
#include <dwmapi.h>
#include <map>
#include <array>
#include <cmath>
#include <memory>
#include <microsoft.ui.xaml.window.h>
#include <winrt/Microsoft.UI.Windowing.h>
#include <winrt/Microsoft.UI.Composition.h>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <winrt/Microsoft.UI.Xaml.Markup.h>
#include <winrt/Microsoft.UI.Xaml.XamlTypeInfo.h>
#include <winrt/Windows.System.h>
#include <winrt/Windows.UI.Xaml.Interop.h>

extern "C" char *gh_exchange(unsigned);
extern "C" void gh_free_reply(char *);
extern "C" char *gh_load_state();
extern "C" void gh_save_state(char const *);

namespace gh {
constexpr GUID energy_saver{0x550e8400, 0xe29b, 0x41d4, {0xa7, 0x16, 0x44, 0x66, 0x55, 0x44, 0x00, 0x00}};
constexpr UINT refresh_message = WM_APP + 0x471;
constexpr UINT layout_message = WM_APP + 0x473;
constexpr UINT suspend_message = WM_APP + 0x472;
constexpr UINT_PTR tick = 11, motion = 12, activation = 13, initial_reply = 14, drain_timeout = 15;
constexpr unsigned sample = UINT_MAX;

static c::TextBlock label(hstring const &text, double size = 14) {
    c::TextBlock t;
    t.Text(text);
    t.FontSize(size);
    t.TextTrimming(x::TextTrimming::CharacterEllipsis);
    t.VerticalAlignment(x::VerticalAlignment::Center);
    return t;
}
static c::FontIcon glyph(wchar_t const *code) {
    c::FontIcon icon;
    icon.Glyph(code);
    icon.FontSize(16);
    return icon;
}
static c::Button tool(wchar_t const *code) {
    c::Button b;
    b.Content(glyph(code));
    b.Style(x::Application::Current().Resources().Lookup(box_value(L"SubtleButtonStyle")).as<x::Style>());
    return b;
}
static void describe(x::FrameworkElement const &e, hstring const &text) {
    x::Automation::AutomationProperties::SetName(e, text);
    c::ToolTipService::SetToolTip(e, box_value(text));
}
static void row(c::Grid const &grid, x::GridUnitType unit) {
    c::RowDefinition r;
    r.Height({1, unit});
    grid.RowDefinitions().Append(r);
}
static wchar_t const *symbol(hstring const &kind) {
    if (kind == L"battery")
        return L"\uE945";
    if (kind == L"display")
        return L"\uE7F4";
    if (kind == L"keyboard")
        return L"\uE765";
    if (kind == L"touchpad")
        return L"\uEFA5";
    if (kind == L"drivers")
        return L"\uE896";
    return L"\uE713";
}
static Json find_child(Json const &parent, hstring const &name, hstring const &kind) {
    for (auto const &item : children(parent)) {
        if (str(item) == name && str(item, L"kind") == kind)
            return item;
        if (auto found = find_child(item, name, kind))
            return found;
    }
    return nullptr;
}
struct Panel : std::enable_shared_from_this<Panel> {
    x::Window window;
    HWND hwnd{};
    Reveal reveal;
    event_token rendering{};
    Reveal::Clock::time_point last_frame{};
    Microsoft::UI::Composition::Visual content_visual{nullptr};
    unsigned preparing{};
    Windows::Foundation::IAsyncAction first_commit{nullptr};
    bool capture{}, shown{}, active{}, finished{}, busy{}, writing{}, dirty{}, hidden{}, failed{};
    // The host asked for a tab by name: that wins over a remembered position.
    bool explicit_tab{};
    // A refresh nobody asked for: it must not dim controls or rebuild an unchanged page.
    bool quiet{}, job_beat{};
    c::ToggleSwitch video_switch{nullptr};
    // The SDR slider is held by the pointer; a menu that a rebuild would destroy is open.
    bool sliding{}, holding{};
    // The page now on screen (without readings), and the last live sensor sample.
    hstring rendered;
    Json live{nullptr};
    std::optional<unsigned> queued;
    // Coalesce each slider independently. Switching fields must keep the last drag.
    std::map<unsigned, unsigned> levels;
    bool level_in_flight{};
    unsigned pop_level() {
        auto first = levels.begin();
        auto id = first->second;
        levels.erase(first);
        return id;
    }
    ULONGLONG last_write{}; // GetTickCount64() of the last command that changes the host's state
    hstring tab, language, notice;
    bool notice_error{};
    Json snapshot{nullptr};
    std::vector<Json> path;
    std::map<std::wstring, double> offsets;
    c::Grid surface, root, body, header, footer;
    c::NavigationView nav{nullptr};
    c::ScrollViewer scroll;
    c::StackPanel page, tools, quick;
    c::Button home{nullptr}, refresh{nullptr}, close{nullptr}, previous{nullptr};
    c::TextBlock heading{nullptr}, status{nullptr};
    // An animated ring while the host runs a long job, and one in the page while the first
    // reply is still on its way.
    c::ProgressRing job{nullptr}, loading{nullptr};
    Sensors sensors;
    unsigned generation{};
    bool compact{}, syncing{}, tracking{};
    c::Slider level{nullptr};
    c::TextBlock percent{nullptr};
    c::Button dim{nullptr};
    x::FrameworkElement brightness_control(int initial) {
        c::StackPanel block;
        c::Grid line;
        auto title = local(L"Яркость экрана", L"Display brightness", L"屏幕亮度");
        auto sun = glyph(L"\uE706");
        sun.HorizontalAlignment(x::HorizontalAlignment::Left);
        line.Children().Append(sun);
        auto name = label(title);
        name.Margin({28, 0, 65, 0});
        line.Children().Append(name);
        percent = label(L"—");
        percent.HorizontalAlignment(x::HorizontalAlignment::Right);
        line.Children().Append(percent);
        block.Children().Append(line);
        level = c::Slider();
        describe(level, title);
        level.Maximum(100);
        level.StepFrequency(1);
        level.SmallChange(5);
        level.IsThumbToolTipEnabled(false);
        level.Value(std::max(initial, 0));
        level.IsEnabled(initial >= 0);
        if (initial >= 0)
            percent.Text(to_hstring(initial) + L"%");
        level.ValueChanged([this](auto const &sender, auto const &args) {
            if (syncing || sender != level)
                return;
            auto value = static_cast<unsigned>(lround(args.NewValue()));
            percent.Text(to_hstring(value) + L"%");
            request(brightness + value);
        });
        level.AddHandler(
            x::UIElement::PointerPressedEvent(),
            box_value(x::Input::PointerEventHandler{[this](auto &&, auto &&) { tracking = true; }}), true);
        auto end = box_value(x::Input::PointerEventHandler{[this](auto &&, auto &&) {
            if (tracking) {
                tracking = false;
                request(brightness + 101);
            }
        }});
        level.AddHandler(x::UIElement::PointerReleasedEvent(), end, true);
        level.AddHandler(x::UIElement::PointerCaptureLostEvent(), end, true);
        level.AddHandler(x::UIElement::PointerCanceledEvent(), end, true);
        block.Children().Append(level);
        return block;
    }
    void compact_content() {
        c::StackPanel stack;
        stack.Padding({18, 16, 18, 12});
        stack.Spacing(8);
        stack.Children().Append(brightness_control(-1));
        c::StackPanel buttons;
        buttons.Orientation(c::Orientation::Horizontal);
        buttons.Spacing(6);
        dim = c::Button();
        dim.Click([this](auto &&, auto &&) { request(brightness + 102); });
        buttons.Children().Append(dim);
        c::Button eye;
        eye.Content(box_value(local(L"Защита зрения", L"Eye comfort", L"护眼")));
        eye.Click([this](auto &&, auto &&) { request(brightness + 103); });
        buttons.Children().Append(eye);
        auto display = tool(L"\uE713");
        describe(display, local(L"Экран", L"Display", L"显示"));
        display.Click([this](auto &&, auto &&) { request(brightness + 104); });
        buttons.Children().Append(display);
        stack.Children().Append(buttons);
        root.Children().Append(stack);
    }
    c::StackPanel reference{nullptr};
    std::array<int, 6> hdrSteps{9,10,10,10,10,15};
    std::vector<x::Media::SolidColorBrush> patches;
    std::unique_ptr<Photo> photo;
    void paint_reference() {
        if (photo) {
            if (photo->paint(hdrSteps)) return;
            photo.reset();
            reference.Children().Clear();
            show_reference(false);
        }
        // Same linear-light curve as the browser. Compress highlights for the SDR panel.
        const double peak = (150 + 50 * hdrSteps[0]) / 203.0;
        size_t index = 0;
        auto patch = [&](double r, double g, double b) {
            const double y = .2126*r + .7152*g + .0722*b;
            const float light = hdr_light(float(y),float(peak),hdrSteps);
            const float chroma = hdr_chroma(float(r),float(g),float(b),float(y),light,float(peak),
                                            float(.1*hdrSteps[3]*light/std::max(y,.00001)));
            auto channel = [&](double c) {
                double v = std::clamp(light+(c-y)*chroma,0.,peak);
                v = v/(1.+v);
                return static_cast<uint8_t>(std::lround(255*(v<=.0031308 ? 12.92*v : 1.055*std::pow(v,1./2.4)-.055)));
            };
            patches.at(index++).Color(Windows::UI::Color{255,channel(r),channel(g),channel(b)});
        };
        for (double v : {0.,.003,.009,.02,.045,.09,.18,.32,.5,.68,.83,1.}) patch(v,v,v);
        patch(.25,.095,.055); patch(.72,.39,.255); patch(.85,.08,.04);
        patch(.95,.44,.035); patch(.12,.48,.12); patch(.02,.43,.48);
        patch(.05,.16,.74); patch(.42,.10,.55);
    }
    void show_reference(bool tryPhoto = true) {
        if (tryPhoto) {
            const bool hdr=flag(snapshot,L"hdrActive");
            c::SwapChainPanel scene;
            scene.Width(960);
            scene.Height(332);
            photo=make_photo(scene,hdr);
            if (photo) {
                auto title=hdr ? local(L"Шанхай · HDR",L"Shanghai · HDR",L"上海 · HDR")
                               : local(L"Шанхай · Предпросмотр SDR",L"Shanghai · SDR preview",L"上海 · SDR 预览");
                reference.Children().Append(label(title,13));
                c::Viewbox box;
                box.MaxHeight(164);
                box.Child(scene);
                box.IsHitTestVisible(false);
                reference.Children().Append(box);
                reference.Visibility(x::Visibility::Visible);
                return;
            }
        }
        reference.Children().Append(label(local(L"Образец SDR · Тени, полутона и света", L"SDR preview · Shadows, midtones and highlights", L"SDR 预览 · 阴影、中间调和高光"), 13));
        for (int count : {12,8}) {
            c::Grid strip;
            strip.Height(count == 12 ? 30 : 22);
            strip.CornerRadius({5,5,5,5});
            for (int i=0; i<count; ++i) {
                strip.ColumnDefinitions().Append(c::ColumnDefinition{});
                c::Border tile;
                tile.Background(patches.emplace_back());
                c::Grid::SetColumn(tile,i);
                strip.Children().Append(tile);
            }
            reference.Children().Append(strip);
        }
        reference.Visibility(x::Visibility::Visible);
    }
    x::FrameworkElement sdr_control(Json const &item) {
        auto stops = children(item);
        int selected = 0;
        for (size_t i = 0; i < stops.size(); ++i)
            if (flag(stops[i], L"selected"))
                selected = static_cast<int>(i);
        unsigned base = sdr_white;
        if ((stops.size() == 21 || stops.size() == 28)) {
            auto kind = str(stops.front(), L"kind");
            if (kind.size() != 11 || kind[10] < L'0' || kind[10] > L'5') return nullptr;
            base = video_hdr + (kind[10] == L'5' ? 112 : 21 * (kind[10] - L'0'));
            hdrSteps[kind[10] - L'0'] = selected;
            if (base == video_hdr && !photo && patches.empty()) show_reference();
        }
        auto nits = [this, base, stops](int step) {
            if (base != sdr_white) return str(stops.at(step));
            return to_hstring(80 + step * 4) + local(L" нит", L" nits", L" 尼特");
        };
        c::StackPanel block;
        auto value = label(nits(selected), 14);
        c::Slider view;
        view.Minimum(0);
        view.Maximum(base == sdr_white ? 100 : static_cast<double>(stops.size() - 1));
        view.StepFrequency(1);
        view.Width(280);
        view.IsThumbToolTipEnabled(false);
        view.Value(selected);
        x::Automation::AutomationProperties::SetName(
            view, base != sdr_white ? str(stops.front(), L"help") : local(L"Яркость обычного изображения", L"SDR content brightness", L"SDR 内容亮度"));
        view.ValueChanged([this, value, nits, base](auto const &, auto const &args) {
            int step = static_cast<int>(std::lround(args.NewValue()));
            value.Text(nits(step));
            if (base != sdr_white && (photo || !patches.empty())) {
                hdrSteps[(base-video_hdr)/21] = step;
                paint_reference();
            }
            // Preserve command IDs for the original 400..1400 nit range.
            if (base == video_hdr)
                step = step < 5 ? 105 + step : step < 26 ? step - 5 : 110 + step - 26;
            request(base + step);
        });
        view.AddHandler(x::UIElement::PointerPressedEvent(),
                        box_value(x::Input::PointerEventHandler{[this](auto &&, auto &&) { sliding = true; }}), true);
        auto end = box_value(x::Input::PointerEventHandler{[this](auto &&, auto &&) { sliding = false; }});
        view.AddHandler(x::UIElement::PointerReleasedEvent(), end, true);
        view.AddHandler(x::UIElement::PointerCaptureLostEvent(), end, true);
        view.AddHandler(x::UIElement::PointerCanceledEvent(), end, true);
        block.Children().Append(value);
        block.Children().Append(view);
        return block;
    }
    void brightness_reply(Json const &result) {
        if (!shown && compact) {
            language = str(result, L"language");
            if (!language.empty())
                root.Language(language);
            compact_content();
            show();
        }
        if (!level || tracking || queued)
            return;
        int value = static_cast<int>(numeric(result, L"level"));
        syncing = true;
        if (value >= 0)
            level.Value(value);
        level.IsEnabled(value >= 0 || !compact);
        percent.Text(value >= 0 ? to_hstring(value) + L"%" : hstring{L"—"});
        if (dim) {
            bool restore = flag(result, L"restore");
            dim.Content(box_value(restore ? local(L"Восстановить", L"Restore", L"恢复")
                                          : local(L"Приглушить", L"Dim", L"调暗")));
            dim.IsEnabled(restore || value > 15);
        }
        syncing = false;
    }
    bool selecting{};
    HPOWERNOTIFY power{};
    bool saving{true};
    int wheel{};
    void material() {
        // A power or theme change can replace Acrylic while the first frame is
        // pending. A commit for the old backdrop says nothing about its replacement.
        if (preparing) {
            first_commit = nullptr;
            preparing = 1;
        }
        BOOL dark = root.ActualTheme() == x::ElementTheme::Dark;
        DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(dark));
        // WinUI owns transparency, activation, contrast and theme. Windows 11
        // also has Standard savings on AC, independent of the battery flag.
        if (saving) {
            auto resources = x::Application::Current().Resources();
            auto key = box_value(L"SolidBackgroundFillColorBaseBrush");
            if (resources.HasKey(key))
                surface.Background(resources.Lookup(key).as<x::Media::Brush>());
            window.SystemBackdrop(nullptr);
        } else {
            if (!window.SystemBackdrop())
                window.SystemBackdrop(x::Media::DesktopAcrylicBackdrop());
            surface.Background(nullptr);
        }
    }
    hstring local(wchar_t const *ru, wchar_t const *en, wchar_t const *zh) const {
        return tr(language, ru, en, zh);
    }
    std::wstring key() const {
        std::wstring result(tab);
        for (auto const &item : path) {
            result += L"/";
            result += str(item).c_str();
        }
        return result;
    }
    // A remembered position waits for the first layout that can scroll there: the first render
    // can run before the page has its height, and a change request then has nothing to move.
    std::optional<double> pending_offset;
    void remember_scroll() {
        // A position that is still waiting for its layout must not be replaced by the zero the
        // page starts at.
        if (!path.empty() && (!pending_offset || scroll.VerticalOffset() > 0))
            offsets[key()] = scroll.VerticalOffset();
    }
    void apply_scroll(double offset) {
        scroll.UpdateLayout();
        if (offset > 0 && scroll.ScrollableHeight() <= 0) {
            pending_offset = offset;
            return;
        }
        pending_offset.reset();
        scroll.ChangeView(nullptr, box_value(offset).as<Windows::Foundation::IReference<double>>(), nullptr,
                          true);
    }
    void apply_pending_scroll() {
        if (!pending_offset || scroll.ScrollableHeight() <= 0)
            return;
        auto offset = *pending_offset;
        pending_offset.reset();
        scroll.ChangeView(nullptr, box_value(offset).as<Windows::Foundation::IReference<double>>(), nullptr,
                          true);
    }
    // The position is kept by the panel itself, so a restored session needs no new exchange
    // with the host and the host's settings file stays out of a process without its rights.
    void save_state() {
        remember_scroll();
        if (!snapshot || !flag(snapshot, L"restoreState"))
            return;
        Windows::Data::Json::JsonObject state;
        state.Insert(L"tab", Windows::Data::Json::JsonValue::CreateStringValue(tab));
        Windows::Data::Json::JsonArray trail;
        for (size_t i = 1; i < path.size(); ++i) {
            Windows::Data::Json::JsonObject crumb;
            crumb.Insert(L"text", Windows::Data::Json::JsonValue::CreateStringValue(str(path[i])));
            crumb.Insert(L"kind", Windows::Data::Json::JsonValue::CreateStringValue(str(path[i], L"kind")));
            trail.Append(crumb);
        }
        state.Insert(L"path", trail);
        Windows::Data::Json::JsonObject positions;
        for (auto const &[name, offset] : offsets)
            positions.Insert(hstring(name), Windows::Data::Json::JsonValue::CreateNumberValue(offset));
        state.Insert(L"offsets", positions);
        gh_save_state(to_string(state.Stringify()).c_str());
    }
    void restore_state() {
        std::unique_ptr<char, decltype(&gh_free_reply)> saved(gh_load_state(), gh_free_reply);
        if (!saved)
            return;
        Json state{nullptr};
        try {
            state = Json::Parse(to_hstring(saved.get()));
        } catch (...) {
            return;
        }
        auto next = str(state, L"tab");
        if (next.empty())
            return;
        std::vector<Json> trail{nullptr};
        for (auto const &item : children(state, L"path")) {
            auto name = str(item);
            auto kind = str(item, L"kind");
            if (name.empty() || kind.empty())
                break;
            Windows::Data::Json::JsonObject crumb;
            crumb.Insert(L"text", Windows::Data::Json::JsonValue::CreateStringValue(name));
            crumb.Insert(L"kind", Windows::Data::Json::JsonValue::CreateStringValue(kind));
            trail.push_back(crumb);
        }
        if (has(state, L"offsets", Windows::Data::Json::JsonValueType::Object)) {
            for (auto const &entry : state.GetNamedObject(L"offsets")) {
                if (entry.Value().ValueType() == Windows::Data::Json::JsonValueType::Number)
                    offsets[std::wstring(entry.Key().c_str())] = entry.Value().GetNumber();
            }
        }
        // `select` resolves these names against the page that just arrived and drops
        // whatever no longer exists, so a renamed card falls back instead of failing.
        tab = next;
        path = trail;
    }
    void back() {
        if (path.size() > 1) {
            remember_scroll();
            path.pop_back();
            render();
        } else
            dismiss();
    }
    void setup(int const *tray) {
        compact = tab == L"brightness";
        reveal.prepare(tray, compact);
        check_hresult(window.as<IWindowNative>()->get_WindowHandle(&hwnd));
        window.Title(L"GrandHonor");
        auto app = window.AppWindow();
        app.IsShownInSwitchers(false);
        auto presenter = Microsoft::UI::Windowing::OverlappedPresenter::Create();
        // A tray flyout gives focus to the clicked app immediately, but must
        // remain above it until the last frame. Never reactivate on dismissal.
        presenter.IsAlwaysOnTop(true);
        presenter.IsResizable(false);
        presenter.IsMaximizable(false);
        presenter.IsMinimizable(false);
        presenter.SetBorderAndTitleBar(false, false);
        app.SetPresenter(presenter);
        // Suppress only the DWM outline. Keep the compositor shadow and accessibility frame.
        HIGHCONTRASTW contrast{sizeof(contrast)};
        if (SystemParametersInfoW(SPI_GETHIGHCONTRAST, sizeof(contrast), &contrast, 0) &&
            !(contrast.dwFlags & HCF_HIGHCONTRASTON)) {
            COLORREF border = DWMWA_COLOR_NONE;
            DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border, sizeof(border));
        }
        int corner = DWMWCP_ROUND;
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner, sizeof(corner));
        BOOL no_system_motion = TRUE;
        DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &no_system_motion, sizeof(BOOL));
        check_bool(SetWindowSubclass(hwnd, proc, 1, reinterpret_cast<DWORD_PTR>(this)));
        check_bool(SetWindowPos(hwnd, nullptr, 0, 0, 0, 0,
                                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE));
        power = RegisterPowerSettingNotification(hwnd, &energy_saver, DEVICE_NOTIFY_WINDOW_HANDLE);
        if (!power) {
            SYSTEM_POWER_STATUS state{};
            saving = !GetSystemPowerStatus(&state) || state.SystemStatusFlag != 0;
        }
        // Fade only controls. The opaque energy-saver surface must cover every exposed pixel.
        surface.Children().Append(root);
        material();
        root.ActualThemeChanged([this](auto &&, auto &&) {
            if (finished)
                return;
            material();
            if (snapshot && !tracking) {
                remember_scroll();
                render();
            }
        });
        if (compact) {
            SetPropW(hwnd, L"GrandHonor.Panel.Brightness", reinterpret_cast<HANDLE>(1));
            root.KeyDown([this](auto &&, x::Input::KeyRoutedEventArgs const &e) {
                if (e.Key() == Windows::System::VirtualKey::Escape) {
                    e.Handled(true);
                    dismiss();
                }
            });
            start_session();
            return;
        }
        // The brightness flyout never needs the main navigation or its button styles.
        nav = c::NavigationView();
        home = tool(L"");
        refresh = tool(L"\uE72C");
        close = tool(L"\uE8BB");
        previous = tool(L"\uE72B");
        heading = label(L"", 28);
        status = label(L"", 12);
        row(root, x::GridUnitType::Star);
        row(root, x::GridUnitType::Auto);
        nav.IsSettingsVisible(false);
        nav.IsBackButtonVisible(c::NavigationViewBackButtonVisible::Collapsed);
        nav.PaneDisplayMode(c::NavigationViewPaneDisplayMode::Auto);
        nav.ExpandedModeThresholdWidth(680);
        nav.CompactModeThresholdWidth(460);
        nav.OpenPaneLength(215);
        nav.IsTitleBarAutoPaddingEnabled(false);
        nav.IsPaneToggleButtonVisible(true);
        nav.BackRequested([this](auto &&, auto &&) { back(); });
        nav.SelectionChanged([this](auto &&, c::NavigationViewSelectionChangedEventArgs const &args) {
            if (selecting || !args.SelectedItem())
                return;
            auto item = args.SelectedItem().try_as<c::NavigationViewItem>();
            if (selecting || !item || !item.Tag())
                return;
            auto next = unbox_value<hstring>(item.Tag());
            if (next == tab)
                return;
            remember_scroll();
            tab = next;
            path.clear();
            select();
            render();
        });
        root.Children().Append(nav);
        row(body, x::GridUnitType::Auto);
        row(body, x::GridUnitType::Auto);
        row(body, x::GridUnitType::Star);
        header.Margin({20, 12, 12, 10});
        heading.Margin({0, 0, 94, 0});
        header.Children().Append(heading);
        // The NavigationView back button hides in the pane at this size, so sub-pages get
        // their own, next to the title.
        previous.HorizontalAlignment(x::HorizontalAlignment::Left);
        previous.Visibility(x::Visibility::Collapsed);
        previous.Click([this](auto &&, auto &&) { back(); });
        header.Children().Append(previous);
        tools.Orientation(c::Orientation::Horizontal);
        tools.HorizontalAlignment(x::HorizontalAlignment::Right);
        job = c::ProgressRing();
        job.Width(16);
        job.Height(16);
        job.IsIndeterminate(true);
        job.VerticalAlignment(x::VerticalAlignment::Center);
        job.Margin({0, 0, 8, 0});
        job.Visibility(x::Visibility::Collapsed);
        tools.Children().Append(job);
        tools.Children().Append(refresh);
        tools.Children().Append(close);
        refresh.Click([this](auto &&, auto &&) {
            if (!scroll.IsHitTestVisible())
                return;
            notice = L"";
            request(0);
        });
        close.Click([this](auto &&, auto &&) { dismiss(); });
        header.Children().Append(tools);
        body.Children().Append(header);
        page.Padding({20, 4, 20, 24});
        page.Spacing(5);
        scroll.Content(page);
        // Keep the focused switch and the rest of the page in their normal visual
        // state while the host replaces command IDs. Pointer blocking alone does
        // not stop Space/Enter on a control that already owns keyboard focus.
        scroll.PreviewKeyDown([this](auto &&, x::Input::KeyRoutedEventArgs const &e) {
            if (!scroll.IsHitTestVisible() && e.Key() != Windows::System::VirtualKey::Escape)
                e.Handled(true);
        });
        scroll.HorizontalScrollBarVisibility(c::ScrollBarVisibility::Disabled);
        scroll.VerticalScrollBarVisibility(c::ScrollBarVisibility::Auto);
        reference = c::StackPanel{};
        reference.Spacing(4);
        reference.Margin({20,0,20,8});
        c::Grid::SetRow(reference, 1);
        body.Children().Append(reference);
        c::Grid::SetRow(scroll, 2);
        body.Children().Append(scroll);
        // The page gets its height only after a layout pass: apply a remembered position then.
        scroll.LayoutUpdated([this](auto &&, auto &&) { apply_pending_scroll(); });
        nav.Content(body);
        footer.Padding({16, 5, 12, 5});
        home.Margin({0, 0, 180, 0});
        home.HorizontalAlignment(x::HorizontalAlignment::Left);
        home.Content(status);
        home.Click([this](auto &&, auto &&) {
            remember_scroll();
            tab = L"battery";
            path.clear();
            select();
            navigation();
            render();
        });
        footer.Children().Append(home);
        quick.Orientation(c::Orientation::Horizontal);
        quick.Spacing(6);
        quick.HorizontalAlignment(x::HorizontalAlignment::Right);
        footer.Children().Append(quick);
        c::Grid::SetRow(footer, 1);
        root.Children().Append(footer);
        root.KeyDown([this](auto &&, x::Input::KeyRoutedEventArgs const &e) {
            if (e.Key() == Windows::System::VirtualKey::Escape) {
                e.Handled(true);
                back();
            }
        });
        start_session();
    }

    void select() {
        auto tabs = children(snapshot, L"items");
        if (tabs.empty())
            throw hresult_invalid_argument();
        auto it =
            std::find_if(tabs.begin(), tabs.end(), [&](auto const &v) { return str(v, L"kind") == tab; });
        Json current = it == tabs.end() ? tabs.front() : *it;
        tab = str(current, L"kind");
        std::vector<Json> next{current};
        for (size_t i = 1; i < path.size(); ++i) {
            current = find_child(current, str(path[i]), str(path[i], L"kind"));
            if (!current)
                break;
            next.push_back(current);
        }
        path = std::move(next);
    }
    void navigation() {
        selecting = true;
        nav.MenuItems().Clear();
        nav.FooterMenuItems().Clear();
        nav.PaneTitle(L"GrandHonor");
        auto identity = str(snapshot, L"subtitle");
        std::wstring lines{identity};
        if (auto bios = lines.rfind(L" · BIOS "); bios != std::wstring::npos)
            lines.replace(bios, 3, L"\n");
        auto subtitle = label(hstring{lines}, 12);
        subtitle.TextWrapping(x::TextWrapping::WrapWholeWords);
        subtitle.MaxLines(3);
        subtitle.Margin({16, 8, 6, 12});
        describe(subtitle, identity);
        nav.PaneFooter(subtitle);
        for (auto const &item : children(snapshot, L"items")) {
            auto kind = str(item, L"kind");
            c::NavigationViewItem entry;
            entry.Tag(box_value(kind));
            entry.Content(box_value(str(item)));
            entry.Icon(glyph(symbol(kind)));
            auto list = kind == L"settings" ? nav.FooterMenuItems() : nav.MenuItems();
            list.Append(entry);
            if (kind == tab)
                nav.SelectedItem(entry);
        }
        selecting = false;
    }
    void quick_button(wchar_t const *field, hstring const &title) {
        auto id = command(snapshot, field);
        c::Button b;
        b.Content(box_value(title));
        b.Padding({10, 3, 10, 3});
        b.IsEnabled(id.has_value() && scroll.IsHitTestVisible() && scroll.IsEnabled());
        if (id)
            b.Click([this, id](auto &&, auto &&) {
                if (scroll.IsHitTestVisible() && scroll.IsEnabled())
                    request(*id);
            });
        quick.Children().Append(b);
    }
    // Age of a sensor sample in 100 ns ticks (its stamp counts from year 1).
    double sample_age(Json const &t) {
        FILETIME now{};
        GetSystemTimePreciseAsFileTime(&now);
        ULARGE_INTEGER ticks{};
        ticks.LowPart = now.dwLowDateTime;
        ticks.HighPart = now.dwHighDateTime;
        return double(ticks.QuadPart + 504911232000000000ULL) - numeric(t, L"sampledTicks");
    }
    void readings(Json const &t) {
        if (sensors.update)
            sensors.update(t);
        auto age = sample_age(t);
        if (age < 0 || age >= 30000000) {
            status.Text(L"—");
            return;
        }
        std::wstring line;
        auto append = [&](wchar_t const *field, wchar_t const *unit) {
            double value = numeric(t, field);
            if (value < 0)
                return;
            if (!line.empty())
                line += L"  ·  ";
            line += std::to_wstring(lround(value)) + unit;
        };
        append(L"batteryPercent", L"%");
        append(L"cpuTemp", L" °C");
        append(L"cpuWatts", local(L" Вт", L" W", L" W").c_str());
        append(L"fan1Rpm", local(L" об/мин", L" RPM", L" 转/分").c_str());
        status.Text(line.empty() ? L"—" : line.c_str());
    }
    void render() {
        ++generation;
        video_switch = nullptr;
        heading.Text(str(path.back()));
        describe(home, local(L"Питание", L"Power", L"电源"));
        describe(refresh, str(snapshot, L"refresh"));
        describe(close, local(L"Закрыть", L"Close", L"关闭"));
        describe(previous, local(L"Назад", L"Back", L"返回"));
        previous.Visibility(path.size() > 1 ? x::Visibility::Visible : x::Visibility::Collapsed);
        heading.Margin({path.size() > 1 ? 44.0 : 0.0, 0, 94, 0});
        sensors = {};
        level = nullptr;
        tracking = false;
        sliding = holding = false;
        page.Children().Clear();
        reference.Visibility(x::Visibility::Collapsed);
        photo.reset();
        reference.Children().Clear();
        patches.clear();
        if (!notice.empty()) {
            c::InfoBar bar;
            bar.Message(notice);
            bar.Severity(notice_error ? c::InfoBarSeverity::Error : c::InfoBarSeverity::Informational);
            bar.CloseButtonClick([this, g = generation](auto &&, auto &&) {
                if (generation == g)
                    notice = L"";
            });
            bar.IsOpen(true);
            page.Children().Append(bar);
        }
        Actions actions{language,
                        [this, g = generation](unsigned id) {
                            if (g == generation && scroll.IsHitTestVisible())
                                request(id);
                        },
                        [this, g = generation](Json const &item) {
                            if (g != generation || !scroll.IsHitTestVisible())
                                return;
                            remember_scroll();
                            path.push_back(item);
                            // A retained card's link captures the old submenu. Resolve
                            // its controls and command IDs from the latest reply.
                            if (video_switch && str(item, L"kind") == L"card-link")
                                select();
                            render();
                        },
                        [this](int value) { return brightness_control(value); },
                        [this](Json const &item) { return sdr_control(item); },
                        [this, g = generation](bool open) {
                            if (g == generation)
                                holding = open;
                        },
                        [this, g = generation] {
                            if (g == generation)
                                request(0, true);
                        },
                        [this](unsigned id, c::ToggleSwitch const &control) {
                            if (video_card(id))
                                video_switch = control;
                        }};
        for (auto const &item : children(path.back())) {
            if (str(item, L"kind") == L"metric-pins") {
                sensors = make_sensors(item, actions);
                page.Children().Append(sensors.view);
            } else if (auto view = render_control(item, actions))
                page.Children().Append(view);
        }
        if (photo || !patches.empty()) paint_reference();
        if (path.size() == 1 && tab == L"settings") {
            auto about = label(L"GrandHonor  " GH_VERSION L"  ·  MIT", 12);
            about.HorizontalAlignment(x::HorizontalAlignment::Center);
            page.Children().Append(about);
        }
        quick.Children().Clear();
        if (snapshot.HasKey(L"hdrActive") &&
            snapshot.GetNamedValue(L"hdrActive").ValueType() == Windows::Data::Json::JsonValueType::Boolean)
            quick_button(L"hdrCommand", flag(snapshot, L"hdrActive")
                                            ? local(L"HDR вкл.", L"HDR on", L"HDR 开")
                                            : local(L"HDR выкл.", L"HDR off", L"HDR 关"));
        auto hz = numeric(snapshot, L"refreshHz", 0);
        if (hz > 0)
            quick_button(L"rateCommand", to_hstring(static_cast<int>(hz)) + local(L" Гц", L" Hz", L" Hz"));
        readings(snapshot.GetNamedObject(L"telemetry"));
        // The initial page already starts at zero. Let XAML arrange it once at its final size.
        if (!shown)
            return;
        apply_scroll(offsets[key()]);
    }

    struct Work {
        std::weak_ptr<Panel> owner;
        Microsoft::UI::Dispatching::DispatcherQueue queue;
        unsigned id;
    };
    static void CALLBACK exchange(PTP_CALLBACK_INSTANCE, void *data) noexcept {
        std::unique_ptr<Work> work(static_cast<Work *>(data));
        std::unique_ptr<char, decltype(&gh_free_reply)> reply(gh_exchange(work->id), gh_free_reply);
        try {
            auto text = reply ? to_hstring(reply.get()) : hstring{};
            if (!work->queue.TryEnqueue([weak = work->owner, id = work->id, text] {
                if (auto panel = weak.lock()) {
                    try {
                        panel->received(id, text);
                    } catch (hresult_error const &e) {
                        fprintf(stderr, "WinUI: %s\n", to_string(e.message()).c_str());
                        panel->fail(e.code());
                    } catch (...) {
                        panel->fail(to_hresult());
                    }
                }
            })) {
                if (auto panel = work->owner.lock())
                    PostMessageW(panel->hwnd, suspend_message, 0, 0);
            }
        } catch (...) {
            if (auto panel = work->owner.lock())
                PostMessageW(panel->hwnd, suspend_message, 0, 0);
        }
    }
    static Json find_video(Json const &display, unsigned id) {
        if (!id || str(display, L"kind") != L"display")
            return nullptr;
        for (auto const &card : children(display)) {
            if (str(card, L"kind") != L"settings-card:video")
                continue;
            auto items = children(card);
            if (items.size() == 2 && str(items[0], L"kind") == L"switch" &&
                command(items[0]) == id && str(items[1], L"kind") == L"card-link")
                return card;
        }
        return nullptr;
    }
    Json video_card(unsigned id) const {
        return path.size() == 1 ? find_video(path.front(), id) : Json{nullptr};
    }
    bool keep_video_page(unsigned id, Json const &next) const {
        if (!video_switch || scroll.IsHitTestVisible() || !video_card(id) ||
            !notice.empty() || !str(next, L"notice").empty())
            return false;
        // Only the visible tab and the shell are retained. Other tabs are
        // resolved from the new snapshot when selected.
        for (auto key : {L"language", L"subtitle", L"refresh", L"back", L"hdrActive",
                         L"hdrCommand", L"refreshHz", L"rateCommand"}) {
            if (snapshot.HasKey(key) != next.HasKey(key) ||
                (next.HasKey(key) && snapshot.GetNamedValue(key).Stringify() != next.GetNamedValue(key).Stringify()))
                return false;
        }
        auto before = children(snapshot, L"items"), after = children(next, L"items");
        if (before.size() != after.size())
            return false;
        Json display{nullptr};
        for (size_t i = 0; i < after.size(); ++i) {
            if (str(before[i]) != str(after[i]) || str(before[i], L"kind") != str(after[i], L"kind"))
                return false;
            if (str(after[i], L"kind") == L"display")
                display = after[i];
        }
        auto card = find_video(display, id);
        if (!card)
            return false;
        auto fresh = children(card);
        if (flag(fresh[0], L"selected") != video_switch.IsOn())
            return false;
        // Compare a detached copy, allowing only the confirmed switch value
        // and the unopened video submenu to differ. Never mutate live controls.
        auto expected = Json::Parse(path.front().Stringify());
        auto old = children(find_video(expected, id));
        old[0].SetNamedValue(L"selected", fresh[0].GetNamedValue(L"selected"));
        old[1].SetNamedValue(L"children", fresh[1].GetNamedValue(L"children"));
        return expected.Stringify() == display.Stringify();
    }
    void request(unsigned id, bool background = false) {
        if (finished || reveal.closing)
            return;
        if (compact && id == 0)
            id = brightness + 101;
        // A full reply replaces command IDs. Disable the old choices until
        // their replacements arrive, including while waiting behind a sample.
        // The brightness slider uses stable IDs and must keep tracking input.
        if (busy && live_level(id)) {
            levels[id < video_hdr ? 0u : id >= video_hdr + 112 ? 6u : id >= video_hdr + 105 ? 1u : 1u + (id - video_hdr) / 21u] = id;
            return;
        }
        // A background page would rebuild the open menu away; it follows when the menu closes.
        if (holding && background && id == 0) {
            dirty = true;
            return;
        }
        if (!background && !compact && shown && id < sdr_white && (!busy || (id && !queued && !writing))) {
            if (video_card(id))
                scroll.IsHitTestVisible(false);
            else {
                scroll.IsEnabled(false);
                refresh.IsEnabled(false);
                for (auto const &child : quick.Children())
                    child.as<c::Button>().IsEnabled(false);
            }
        }
        if (busy) {
            if (id >= brightness && id <= brightness + 100)
                queued = id;
            else if (id == 0 || id == brightness + 101)
                dirty = true;
            else if (id != sample && !queued && (!writing || compact))
                queued = id;
            return;
        }
        quiet = background;
        send_request(id);
    }
    // Writing the colour profile or SDR white makes Windows shuffle activation for a moment.
    // That alone must not close the panel: only the user's own click, Alt, Win or Tab does.
    bool activation_churn() const {
        if (sliding)
            return true; // The held button is our own drag, not a click elsewhere.
        if (!last_write || GetTickCount64() - last_write > 1500)
            return false;
        for (int key : {VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_MENU, VK_LWIN, VK_RWIN, VK_TAB}) {
            if (GetAsyncKeyState(key) < 0)
                return false;
        }
        return true;
    }
    void send_request(unsigned id) {
        busy = true;
        // Reading back the slider may be slow. Only pending changes need to
        // hold the flyout open when the user has already switched windows.
        // An SDR step keeps its number and the page, so clicks made meanwhile are still taken.
        bool step = live_level(id);
        level_in_flight = step;
        writing = id != 0 && id != sample && id != brightness + 101 && !step;
        if (writing || step)
            last_write = GetTickCount64();
        auto work = std::make_unique<Work>(Work{weak_from_this(), window.DispatcherQueue(), id});
        if (!TrySubmitThreadpoolCallback(exchange, work.get(), nullptr)) {
            fail(HRESULT_FROM_WIN32(GetLastError()));
            return;
        }
        work.release();
    }
    void received(unsigned id, hstring const &text) {
        if (finished)
            return;
        busy = writing = level_in_flight = false;
        if (reveal.closing) {
            // Complete an already accepted final slider value without
            // rebuilding or reactivating the dismissing window.
            if (!text.empty() && !levels.empty()) {
                auto next = pop_level();
                send_request(next);
            } else if (!text.empty() && queued && (*queued >= sdr_white || id == sample)) {
                auto next = *queued;
                queued.reset();
                send_request(next);
            } else {
                queued.reset();
                if (hidden)
                    finish();
            }
            return;
        }
        if (text.empty()) {
            finish();
            return;
        }
        auto result = Json::Parse(text);
        if (live_level(id)) {
            // A late driver reply must never reactivate us over another application.
            if (active && !sliding && !belongs(GetForegroundWindow()))
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            auto const &reply = result;
            if (reply.HasKey(L"error") &&
                reply.GetNamedValue(L"error").ValueType() == Windows::Data::Json::JsonValueType::String) {
                // Windows refused the level: show the reason and the level that really applies.
                holding = false;
                levels.erase(id < video_hdr ? 0u : id >= video_hdr + 112 ? 6u : id >= video_hdr + 105 ? 1u : 1u + (id - video_hdr) / 21u);
                if (!queued)
                    queued = 0;
            }
        } else if (id >= brightness && id <= brightness + 104) {
            if (id <= brightness + 102)
                brightness_reply(result);

        } else if (id == sample) {
            live = result;
            snapshot.SetNamedValue(L"telemetry", result.as<Windows::Data::Json::IJsonValue>());
            readings(result);
        } else {
            // A full reply carries cached readings without loads, memory or watts: keep the
            // live ones on screen instead of blanking them until the next sample.
            // `status` is the tooltip text with temperatures and fan speeds; this window never shows it.
            Json page_only;
            for (auto const &field : result) {
                auto key = field.Key();
                if (key != L"telemetry" && key != L"status")
                    page_only.SetNamedValue(key, field.Value());
            }
            auto signature = page_only.Stringify();
            bool unchanged = id == 0 && quiet && shown && signature == rendered;
            bool keep_video = id != 0 && keep_video_page(id, result);
            if (live && sample_age(live) < 30000000)
                result.SetNamedValue(L"telemetry", live.as<Windows::Data::Json::IJsonValue>());
            if (!unchanged)
                remember_scroll();
            snapshot = result;
            // A long host job (driver scan, update check) keeps a ring in the header until it ends.
            if (job)
                job.Visibility(flag(snapshot, L"jobRunning") ? x::Visibility::Visible : x::Visibility::Collapsed);
            // Background refreshes can follow an action immediately. The host
            // delivers its notice once, so keep it until acknowledged or superseded.
            auto message = str(snapshot, L"notice");
            if (id != 0 || !message.empty()) {
                notice = message;
                notice_error = flag(snapshot, L"noticeIsError");
            }
            language = str(snapshot, L"language");
            if (!language.empty())
                root.Language(language);
            // The first page of a session may reopen where the last one was closed.
            if (rendered.empty() && !explicit_tab && flag(snapshot, L"restoreState"))
                restore_state();
            select();
            // The refreshed table may reuse an old number for another action.
            // Never replay it. Tell the user and retain any host diagnostic.
            if (id == 0 && !unchanged && queued && *queued != 0 && *queued < sdr_white) {
                queued.reset();
                auto warning = local(L"Страница обновилась. Действие не выполнено. Повторите попытку.",
                                     L"The page changed. Your action was not applied. Try again.",
                                     L"页面已更新，操作未执行。请重试。");
                if (notice.empty())
                    notice = warning;
                else if (std::wstring_view(notice).find(std::wstring_view(warning)) == std::wstring_view::npos)
                    notice = warning + L" " + notice;
                notice_error = true;
                offsets[key()] = 0;
            }
            scroll.IsEnabled(true);
            scroll.IsHitTestVisible(true);
            if (unchanged || keep_video) {
                rendered = signature;
                readings(snapshot.GetNamedObject(L"telemetry"));
            } else {
                rendered = signature;
                navigation();
                render();
            }
            refresh.IsEnabled(true);
            if (!shown) {
                show();
                // The host answers the first page from cache: ask for live readings at once.
                if (!compact && !queued)
                    queued = sample;
            }
            if (!queued && id != 0 && !compact)
                queued = sample; // Readings follow an action at once.
        }
        if (!levels.empty()) {
            auto next = pop_level();
            request(next);
        } else if (queued) {
            auto next = *queued;
            queued.reset();
            request(next);
        } else if (dirty) {
            dirty = false;
            request(level && tracking ? brightness + 101 : 0, true);
        }
        if (!compact)
            SetTimer(hwnd, tick, tab == L"battery" && path.size() == 1 ? 500 : 1000, nullptr);
    }
    void start_session() {
        window.Content(surface);
        content_visual = x::Hosting::ElementCompositionPreview::GetElementVisual(root);
        if (reveal.animated) {
            // Let XAML present normally, but expose no pixels until the compositor
            // has committed the first full-size surface. Cloaking can defer painting.
            RevealShadow::corners(hwnd, DWMWCP_DONOTROUND);
            auto empty = CreateRectRgn(0, 0, 0, 0);
            if (!empty || !SetWindowRgn(hwnd, empty, TRUE)) {
                if (empty)
                    DeleteObject(empty);
                throw_hresult(E_FAIL);
            }
            content_visual.Opacity(0);
            preparing = 1;
        }
        const auto &r = reveal.full;
        check_bool(SetWindowPos(hwnd, nullptr, r.left, r.top, r.right - r.left, r.bottom - r.top,
                                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER));
        if (compact) {
            // The brightness flyout is built from its reply: stay hidden until it arrives.
            check_bool(SetTimer(hwnd, initial_reply, 5000, nullptr) != 0);
            request(0);
            return;
        }
        // The panel opens at once with a ring in the page area; the first reply replaces it.
        // A visible window also lets a second tray click focus this panel instead of starting
        // another one, and no watchdog hides a slow answer behind a window nobody sees.
        loading = c::ProgressRing();
        loading.Width(40);
        loading.Height(40);
        loading.IsIndeterminate(true);
        loading.HorizontalAlignment(x::HorizontalAlignment::Center);
        loading.Margin({0, 48, 0, 0});
        page.Children().Append(loading);
        show();
        // A host that never answers must not leave a spinner forever: retire the session so the
        // next tray click starts a fresh one. A normal first reply arrives in well under a second.
        check_bool(SetTimer(hwnd, initial_reply, 30000, nullptr) != 0);
        request(0);
    }
    void show() {
        KillTimer(hwnd, initial_reply);
        shown = true;
        if (!preparing)
            reveal.step(hwnd, content_visual, true);
        material();
        window.Activate();
        if (!finished && !capture) {
            SetForegroundWindow(hwnd);
            SetTimer(hwnd, activation, 550, nullptr);
        }
        // Wait for layout and a commit containing the actual controls. A
        // background-only frame is never sufficient to remove the empty region.
        if (!finished && preparing) {
            reveal.start = Reveal::Clock::now();
            start_motion();
        }
    }
    void start_motion() {
        if (!rendering.value) {
            rendering = x::Media::CompositionTarget::Rendering(
                [weak = weak_from_this()](auto &&, auto &&) noexcept {
                    if (auto panel = weak.lock()) {
                        try {
                            panel->last_frame = Reveal::Clock::now();
                            panel->advance();
                        }
                        catch (...) { panel->fail(to_hresult()); }
                    }
                });
        }
        // Occluded XAML surfaces may stop getting frames. Never strand a closing window.
        last_frame = Reveal::Clock::now();
        if (!SetTimer(hwnd, motion, 80, nullptr)) fail(HRESULT_FROM_WIN32(ERROR_NOT_ENOUGH_MEMORY));
    }
    void stop_motion() {
        KillTimer(hwnd, motion);
        if (rendering.value) {
            x::Media::CompositionTarget::Rendering(rendering);
            rendering = {};
        }
    }
    void advance() {
        if (finished || !rendering.value)
            return;
        if (preparing) {
            if (preparing++ == 1) {
                surface.UpdateLayout();
                return;
            }
            if (!first_commit) {
                auto visual = x::Hosting::ElementCompositionPreview::GetElementVisual(surface);
                first_commit = visual.Compositor().RequestCommitAsync();
                return;
            }
            // A slow compositor used to expose a black surface after 500 ms.
            // Only a completed commit may reveal pixels. Retire a stuck session
            // so the next tray click can create a fresh window.
            auto commit_status = first_commit.Status();
            if (commit_status == Windows::Foundation::AsyncStatus::Started) {
                if (Reveal::Clock::now() - reveal.start > std::chrono::seconds(5))
                    fail(HRESULT_FROM_WIN32(ERROR_TIMEOUT));
                return;
            }
            if (commit_status != Windows::Foundation::AsyncStatus::Completed) {
                fail(E_FAIL);
                return;
            }
            first_commit = nullptr;
            DwmFlush();
            preparing = 0;
            reveal.step(hwnd, content_visual, true);
            return;
        }
        if (!reveal.step(hwnd, content_visual))
            return;
        stop_motion();
        if (reveal.closing)
            hide_after_motion();
    }
    void dismiss() {
        if (finished || reveal.closing)
            return;
        SetPropW(hwnd, L"GrandHonor.Panel.Closing", reinterpret_cast<HANDLE>(1));
        KillTimer(hwnd, tick);
        KillTimer(hwnd, activation);
        reveal.reverse();
        // Keep the remaining exchange shorter than the host's reopen wait.
        if ((writing || level_in_flight || queued || !levels.empty()) && !SetTimer(hwnd, drain_timeout, 1100, nullptr)) {
            finish();
            return;
        }
        if (!shown || preparing || !reveal.animated) {
            hide_after_motion();
            return;
        }
        start_motion();
    }
    void hide_after_motion() {
        if (!writing && !level_in_flight && !queued && levels.empty()) {
            finish();
            return;
        }
        hidden = true;
        ShowWindow(hwnd, SW_HIDE);
        reveal.shadow.reset();
        stop_motion();
    }
    void finish() {
        if (finished)
            return;
        finished = true;
        // A session that never drew a page or failed must not overwrite the last good position.
        if (!failed && !rendered.empty())
            save_state();
        // Stop presenting before XAML tears down the backdrop. Otherwise the last
        // small clipped frame can briefly show the empty swap chain on close.
        ShowWindow(hwnd, SW_HIDE);
        reveal.shadow.reset();
        stop_motion();
        for (auto id : {tick, activation, initial_reply, drain_timeout})
            KillTimer(hwnd, id);
        if (power)
            UnregisterPowerSettingNotification(power);
        RemoveWindowSubclass(hwnd, proc, 1);
        window.Close();
    }
    void fail(hresult code) noexcept {
        failed = true;
        fprintf(stderr, "WinUI panel error 0x%08lx\n", static_cast<long>(code));
        try {
            finish();
        } catch (...) {
            PostQuitMessage(1);
        }
    }
    bool belongs(HWND other) const {
        DWORD pid{};
        GetWindowThreadProcessId(other, &pid);
        return pid == GetCurrentProcessId();
    }
    static LRESULT CALLBACK proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp, UINT_PTR,
                                 DWORD_PTR data) noexcept {
        auto &p = *reinterpret_cast<Panel *>(data);
        try {
            // The WinUI presenter retains a dialog frame even with HasBorder=false.
            // Let XAML fill those pixels. DWM still owns rounding and the outer shadow.
            if (msg == WM_NCCALCSIZE)
                return 0;
            if (msg == WM_POWERBROADCAST && wp == PBT_APMSUSPEND) {
                // A power broadcast can interrupt layout. Tear down on the next
                // dispatcher turn, outside the interrupted XAML call.
                PostMessageW(hwnd, suspend_message, 0, 0);
                return TRUE;
            }
            if (msg == WM_DPICHANGED || msg == WM_DISPLAYCHANGE) {
                PostMessageW(hwnd, layout_message, 0, 0);
            }
            if (msg == layout_message && !p.finished) {
                auto &r = p.reveal;
                int icon[] = {int(r.tray.left), int(r.tray.top), int(r.tray.right), int(r.tray.bottom)};
                r.prepare(IsRectEmpty(&r.tray) ? nullptr : icon, p.compact);
                r.previous_opacity = -1;
                r.last = {};
                r.shadow.reset();
                auto bounds = r.full;
                check_bool(SetWindowPos(hwnd, nullptr, bounds.left, bounds.top, bounds.right - bounds.left,
                    bounds.bottom - bounds.top, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER));
                return 0;
            }
            if (msg == suspend_message) {
                p.finish();
                return 0;
            }
            if (msg == WM_POWERBROADCAST && wp == PBT_POWERSETTINGCHANGE && lp) {
                auto setting = reinterpret_cast<POWERBROADCAST_SETTING const *>(lp);
                if (setting->PowerSetting == energy_saver && setting->DataLength == sizeof(DWORD)) {
                    DWORD mode{};
                    memcpy(&mode, setting->Data, sizeof(mode));
                    p.saving = mode != 0;
                    p.material();
                }
            }
            if (msg == WM_MOUSEWHEEL && p.compact && p.level && p.level.IsEnabled()) {
                p.wheel += GET_WHEEL_DELTA_WPARAM(wp);
                auto steps = p.wheel / WHEEL_DELTA;
                p.wheel %= WHEEL_DELTA;
                if (steps)
                    p.level.Value(std::clamp(p.level.Value() + steps * 5., 0., 100.));
                return 0;
            }
            if (msg == WM_CLOSE) {
                p.dismiss();
                return 0;
            }
            if (msg == refresh_message) {
                p.request(0, true);
                return 0;
            }
            if (msg == WM_ACTIVATE && !p.capture && p.shown) {
                if (LOWORD(wp) != WA_INACTIVE) {
                    p.active = true;
                    RemovePropW(hwnd, L"GrandHonor.Panel.ClosingFromTrayClick");
                } else if (p.active && !p.belongs(reinterpret_cast<HWND>(lp)) && !p.activation_churn()) {
                    POINT point{};
                    if (GetAsyncKeyState(VK_LBUTTON) < 0 && GetCursorPos(&point) &&
                        PtInRect(&p.reveal.tray, point))
                        SetPropW(hwnd, L"GrandHonor.Panel.ClosingFromTrayClick", reinterpret_cast<HANDLE>(1));
                    p.dismiss();
                }
            }
            if (msg == WM_TIMER && wp == drain_timeout) {
                p.finish();
                return 0;
            }
            // The brightness flyout waits hidden for its reply; the full panel waits on screen.
            if (msg == WM_TIMER && wp == initial_reply && (p.compact ? !p.shown : p.rendered.empty())) {
                p.fail(HRESULT_FROM_WIN32(ERROR_TIMEOUT));
                return 0;
            }
            if (msg == WM_TIMER && wp == motion) {
                // The watchdog must not insert an extra resize between two
                // healthy composition frames, especially on 120 Hz displays.
                if (Reveal::Clock::now() - p.last_frame >= std::chrono::milliseconds(65))
                    p.advance();
                return 0;
            }
            if (msg == WM_TIMER && wp == activation) {
                KillTimer(hwnd, activation);
                if (!p.belongs(GetForegroundWindow()))
                    p.dismiss();
                return 0;
            }
            if (msg == WM_TIMER && wp == tick && (p.snapshot || p.compact)) {
                if (!p.capture && !p.belongs(GetForegroundWindow()) && !p.activation_churn())
                    p.dismiss();
                else if (p.busy && p.snapshot)
                    p.readings(p.snapshot.GetNamedObject(L"telemetry"));
                else if (!p.busy && !p.compact) {
                    // While a job runs, page refreshes alternate with readings.
                    p.job_beat = !p.job_beat;
                    if (flag(p.snapshot, L"jobRunning") && p.job_beat)
                        p.request(0, true);
                    else
                        p.request(sample, true);
                }
                return 0;
            }
        } catch (...) {
            p.fail(to_hresult());
            return 0;
        }
        return DefSubclassProc(hwnd, msg, wp, lp);
    }
};

struct App : x::ApplicationT<App, x::Markup::IXamlMetadataProvider> {
    x::XamlTypeInfo::XamlControlsXamlMetaDataProvider provider;
    std::shared_ptr<Panel> panel;
    hstring tab;
    int const *tray;
    bool capture;
    App(wchar_t const *initial, int const *icon, bool keep) : tab(initial), tray(icon), capture(keep) {}
    auto GetXamlType(Windows::UI::Xaml::Interop::TypeName const &t) { return provider.GetXamlType(t); }
    auto GetXamlType(hstring const &t) { return provider.GetXamlType(t); }
    auto GetXmlnsDefinitions() { return provider.GetXmlnsDefinitions(); }
    void OnLaunched(x::LaunchActivatedEventArgs const &) {
        Resources().MergedDictionaries().Append(c::XamlControlsResources());
        panel = std::make_shared<Panel>();
        panel->tab = tab;
        panel->explicit_tab = !tab.empty();
        panel->capture = capture;
        panel->setup(tray);
    }
};
extern "C" int gh_window(wchar_t const *tab, int const *tray, bool capture) noexcept {
    try {
        Runtime runtime;
        if (!runtime.attach())
            return 1;
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        init_apartment(apartment_type::single_threaded);
        x::Application::Start([=](auto &&) { make<App>(tab, tray, capture); });
        return 0;
    } catch (...) {
        return to_hresult();
    }
}
} // namespace gh
