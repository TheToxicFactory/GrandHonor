#include "common.h"
#include <array>
#include <cmath>
#include <cwchar>
#include <memory>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Windows.UI.Text.h>

namespace gh {
namespace {
using Windows::Data::Json::JsonValueType;

struct Label {
    wchar_t const *ru;
    wchar_t const *en;
    wchar_t const *zh;

    hstring text(hstring const &language) const { return tr(language, ru, en, zh); }
};

struct ReadingSpec {
    wchar_t const *key;
    Label title;
    Label unit;
    int decimals{};
    double multiplier{1};
    wchar_t const *pin{};
};

constexpr Label degrees{L"°C", L"°C", L"°C"};
constexpr Label rpm{L"об/мин", L"rpm", L"转/分"};
constexpr Label watts{L"Вт", L"W", L"瓦"};

constexpr std::array readings{
    ReadingSpec{L"cpuTemp", {L"Процессор", L"CPU", L"处理器"}, degrees, 0, 1, L"cpu_temp"},
    ReadingSpec{L"batteryTemp", {L"Батарея", L"Battery", L"电池"}, degrees, 0, 1, L"battery_temp"},
    ReadingSpec{L"fan1Rpm", {L"Вентилятор 1", L"Fan 1", L"风扇 1"}, rpm, 0, 1, L"fan1"},
    ReadingSpec{L"fan2Rpm", {L"Вентилятор 2", L"Fan 2", L"风扇 2"}, rpm, 0, 1, L"fan2"},
    ReadingSpec{L"powerWatts", {L"Мощность батареи", L"Battery power", L"电池功率"}, watts, 1},
    ReadingSpec{L"cpuMhz", {L"Частота ЦП", L"CPU clock", L"CPU 频率"}, {L"ГГц", L"GHz", L"GHz"}, 2, 0.001},
    ReadingSpec{L"gpuMemoryMb",
                {L"Память графики", L"Graphics memory", L"显存"},
                {L"ГБ", L"GB", L"GB"},
                1,
                1.0 / 1024},
    ReadingSpec{L"coresWatts", {L"Ядра", L"Cores", L"核心"}, watts, 1},
    ReadingSpec{L"gpuWatts", {L"Графика", L"Graphics", L"图形"}, watts, 1},
    ReadingSpec{L"dramWatts", {L"Память", L"Memory", L"内存"}, watts, 1},
    ReadingSpec{L"cpuWatts", {L"Мощность ЦП", L"CPU power", L"CPU 功率"}, watts, 1, 1, L"cpu_watts"},
};

constexpr std::array load_keys{L"cpuLoad", L"gpuLoad", L"npuLoad", L"ramLoad"};
// Tray pin keys of the utilization blocks (the NPU has no tray icon).
constexpr std::array<wchar_t const *, 4> load_pins{L"cpu_load", L"gpu_load", nullptr, L"ram_load"};
constexpr std::array load_titles{
    Label{L"Загрузка процессора", L"CPU utilization", L"CPU 使用率"},
    Label{L"Загрузка графики", L"GPU utilization", L"GPU 使用率"},
    Label{L"NPU", L"NPU", L"NPU"},
    Label{L"Занято памяти", L"RAM in use", L"内存占用"},
};
constexpr std::array load_labels{
    Label{L"ЦП", L"CPU", L"CPU"},
    Label{L"ГП", L"GPU", L"GPU"},
    Label{L"NPU", L"NPU", L"NPU"},
    Label{L"ОЗУ", L"RAM", L"内存"},
};

std::optional<double> number(Json const &json, wchar_t const *key) {
    if (!json)
        return {};
    if (!json.HasKey(key))
        return {};
    auto value = json.GetNamedValue(key);
    if (!value || value.ValueType() != JsonValueType::Number)
        return {};
    double n = value.GetNumber();
    return std::isfinite(n) ? std::optional{n} : std::nullopt;
}

bool on_ac(Json const &json) {
    if (!json || !json.HasKey(L"acOnline"))
        return false;
    auto value = json.GetNamedValue(L"acOnline");
    return value && value.ValueType() == JsonValueType::Boolean && value.GetBoolean();
}

bool fresh(double sample_ticks) {
    FILETIME raw{};
    GetSystemTimePreciseAsFileTime(&raw);
    ULARGE_INTEGER time{};
    time.LowPart = raw.dwLowDateTime;
    time.HighPart = raw.dwHighDateTime;
    constexpr uint64_t dotnet_epoch_offset = 504911232000000000;
    double age = static_cast<double>(time.QuadPart + dotnet_epoch_offset) - sample_ticks;
    return age >= 0 && age < 30000000; // Both values use 100 ns ticks.
}

std::wstring format_number(double n, int decimals, hstring const &language) {
    wchar_t text[64]{};
    swprintf_s(text, L"%.*f", decimals, n);
    std::wstring result{text};
    if (language == L"ru")
        std::replace(result.begin(), result.end(), L'.', L',');
    return result;
}

void set_text(c::TextBlock const &target, hstring const &text) {
    if (target.Text() != text)
        target.Text(text);
}

c::TextBlock text_block(double size) {
    c::TextBlock text;
    text.FontSize(size);
    text.TextTrimming(x::TextTrimming::CharacterEllipsis);
    return text;
}

void use_card_resources(c::Border const &card) {
    auto resources = x::Application::Current().Resources();
    auto background = box_value(L"CardBackgroundFillColorDefaultBrush");
    auto stroke = box_value(L"CardStrokeColorDefaultBrush");
    if (resources.HasKey(background))
        card.Background(resources.Lookup(background).try_as<x::Media::Brush>());
    if (resources.HasKey(stroke))
        card.BorderBrush(resources.Lookup(stroke).try_as<x::Media::Brush>());
}

void set_columns(c::Grid const &grid, int count) {
    if (grid.ColumnDefinitions().Size() == static_cast<uint32_t>(count))
        return;
    grid.ColumnDefinitions().Clear();
    grid.RowDefinitions().Clear();
    for (int i = 0; i < count; ++i) {
        c::ColumnDefinition column;
        column.Width(x::GridLength{1, x::GridUnitType::Star});
        grid.ColumnDefinitions().Append(column);
    }
    int index = 0;
    for (auto const &element : grid.Children()) {
        if (index % count == 0)
            grid.RowDefinitions().Append(c::RowDefinition{});
        auto child = element.as<x::FrameworkElement>();
        c::Grid::SetColumn(child, index % count);
        c::Grid::SetRow(child, index / count);
        ++index;
    }
}

void adaptive_grid(c::Grid const &grid, int max_columns, double min_column_width) {
    grid.ColumnSpacing(8);
    grid.RowSpacing(8);
    set_columns(grid, max_columns);
    grid.SizeChanged([max_columns, min_column_width](Windows::Foundation::IInspectable const &sender,
                                                     x::SizeChangedEventArgs const &event) {
        int columns = std::clamp(static_cast<int>(event.NewSize().Width / min_column_width), 1, max_columns);
        set_columns(sender.as<c::Grid>(), columns);
    });
}

Json find_pin(Json const &pins, wchar_t const *key) {
    if (pins && key) {
        for (auto const &pin : children(pins)) {
            if (str(pin) == key)
                return pin;
        }
    }
    return nullptr;
}

constexpr std::array color_keys{L"cyan", L"green", L"purple", L"amber", L"coral", L"mono"};
constexpr std::array<uint32_t, 6> light_colors{0x0067c0, 0x0f7b0f, 0x6b4eff, 0x9d5d00, 0xc42b1c, 0x3a3a3e};
constexpr std::array<uint32_t, 6> dark_colors{0x56ccff, 0x6ccb5f, 0xc6adff, 0xffc933, 0xff8a80, 0xe2e2e6};

void color_marker(c::FontIcon const &marker, int color, x::ElementTheme theme) {
    HIGHCONTRASTW contrast{sizeof(contrast)};
    if (SystemParametersInfoW(SPI_GETHIGHCONTRAST, sizeof(contrast), &contrast, 0)
        && (contrast.dwFlags & HCF_HIGHCONTRASTON)) {
        marker.ClearValue(c::IconElement::ForegroundProperty());
        return;
    }
    auto rgb = theme == x::ElementTheme::Dark ? dark_colors[color] : light_colors[color];
    marker.Foreground(x::Media::SolidColorBrush{Windows::UI::Color{
        255,
        static_cast<uint8_t>(rgb >> 16),
        static_cast<uint8_t>(rgb >> 8),
        static_cast<uint8_t>(rgb),
    }});
}

void bind_action(c::MenuFlyoutItem const &item, Json const &data, Actions const &actions) {
    auto id = number(data, L"command");
    item.IsEnabled(id && *id >= 1 && *id < UINT_MAX && !flag(data, L"disabled") && actions.send);
    if (item.IsEnabled()) {
        item.Click(
            [send = actions.send, id = static_cast<unsigned>(*id)](auto const &, auto const &) { send(id); });
    }
}

template <typename Appender>
void append_pin_menu(Json const &metric, Actions const &actions, Appender append) {
    bool units = false;
    for (auto const &entry : children(metric)) {
        bool unit = std::wstring_view{str(entry, L"kind")}.starts_with(L"unit-");
        // The unit is its own radio group, set apart from the colours that follow.
        if (units != unit)
            append(c::MenuFlyoutSeparator{});
        units = unit;
        if (str(entry, L"kind") == L"pin") {
            c::ToggleMenuFlyoutItem item;
            item.Text(str(entry));
            item.IsChecked(flag(entry, L"selected"));
            bind_action(item, entry, actions);
            append(item);
        } else {
            c::RadioMenuFlyoutItem item;
            item.Text(str(entry));
            item.GroupName(unit ? str(metric) + L".unit" : str(metric));
            item.IsChecked(flag(entry, L"selected"));
            bind_action(item, entry, actions);
            append(item);
        }
    }
}

c::MenuFlyout pin_flyout(Json const &pin, Actions const &actions) {
    c::MenuFlyout flyout;
    // Construct the commands on first use. The sender owns the callback,
    // so capturing the flyout itself here would keep the menu alive.
    flyout.Opening([pin, actions](auto const &sender, auto const &) {
        auto menu = sender.template as<c::MenuFlyout>();
        if (!menu.Items().Size())
            append_pin_menu(pin, actions, [menu](auto const &item) { menu.Items().Append(item); });
    });
    return flyout;
}

// The colour dot and the "pinned" glyph that precede a reading's title.
void add_pin_marks(c::StackPanel const &header, x::FrameworkElement const &owner, Json const &pin,
                   Actions const &actions) {
    int color = -1;
    bool pinned = false;
    for (auto const &option : children(pin)) {
        if (!flag(option, L"selected"))
            continue;
        auto kind = str(option, L"kind");
        auto color_key = std::find(color_keys.begin(), color_keys.end(), kind);
        if (kind == L"pin")
            pinned = true;
        if (color_key != color_keys.end())
            color = static_cast<int>(color_key - color_keys.begin());
    }
    if (color >= 0) {
        c::FontIcon mark;
        mark.Glyph(L"\ue91f");
        mark.FontSize(8);
        color_marker(mark, color, owner.ActualTheme());
        owner.ActualThemeChanged([mark, color](auto const &sender, auto const &) {
            color_marker(mark, color, sender.ActualTheme());
        });
        header.Children().Append(mark);
    }
    if (pinned) {
        c::FontIcon mark;
        mark.Glyph(L"\ue718");
        mark.FontSize(12);
        x::Automation::AutomationProperties::SetName(
            mark, tr(actions.language, L"Закреплено в трее", L"Pinned in the tray", L"已固定到托盘"));
        header.Children().Append(mark);
    }
}

// Wraps a reading in a subtle button whose flyout is the pin menu (keyboard and touch reach it too).
c::Button pin_button(x::UIElement const &content, c::MenuFlyout const &flyout, hstring const &name) {
    c::Button menu;
    menu.Style(x::Application::Current().Resources().Lookup(box_value(L"SubtleButtonStyle")).as<x::Style>());
    menu.Padding({0, 0, 0, 0});
    menu.HorizontalAlignment(x::HorizontalAlignment::Stretch);
    menu.HorizontalContentAlignment(x::HorizontalAlignment::Stretch);
    menu.Content(content);
    menu.Flyout(flyout);
    x::Automation::AutomationProperties::SetName(menu, name);
    return menu;
}

struct Reading {
    c::TextBlock title{nullptr};
    c::TextBlock value{nullptr};
    c::TextBlock note{nullptr};
};

c::Border reading_card(Reading &reading, ReadingSpec const &spec, Json const &pin, Actions const &actions) {
    auto title = text_block(12);
    title.Text(spec.title.text(actions.language));
    auto value = text_block(22);
    auto note = text_block(12);
    note.TextWrapping(x::TextWrapping::WrapWholeWords);
    reading = {title, value, note};
    c::StackPanel header;
    header.Orientation(c::Orientation::Horizontal);
    header.Spacing(6);

    c::Border card;
    card.Padding(x::Thickness{12, 8, 12, 8});
    card.CornerRadius(x::CornerRadius{6, 6, 6, 6});
    card.BorderThickness(x::Thickness{1, 1, 1, 1});
    use_card_resources(card);
    if (pin) {
        card.ContextFlyout(pin_flyout(pin, actions));
        add_pin_marks(header, card, pin, actions);
    }
    header.Children().Append(title);
    c::StackPanel body;
    body.Spacing(2);
    body.Children().Append(header);
    body.Children().Append(value);
    body.Children().Append(note);
    if (pin) {
        card.Child(pin_button(body, card.ContextFlyout().as<c::MenuFlyout>(), spec.title.text(actions.language)));
    } else {
        card.Child(body);
    }
    return card;
}

struct Load {
    c::TextBlock value{nullptr};
    c::ProgressBar bar{nullptr};
};

x::FrameworkElement load_cell(Load &load, hstring const &label, hstring const &title, Json const &pin,
                              Actions const &actions) {
    c::StackPanel cell;
    cell.Spacing(4);
    c::StackPanel header;
    header.Orientation(c::Orientation::Horizontal);
    header.Spacing(6);
    auto name = text_block(12);
    name.Text(label);
    auto value = text_block(12);
    value.HorizontalAlignment(x::HorizontalAlignment::Right);
    c::MenuFlyout flyout{nullptr};
    if (pin) {
        flyout = pin_flyout(pin, actions);
        add_pin_marks(header, cell, pin, actions);
    }
    header.Children().Append(name);
    c::Grid line;
    line.Children().Append(header);
    line.Children().Append(value);
    c::ProgressBar bar;
    bar.Maximum(100);
    x::Automation::AutomationProperties::SetName(bar, label);
    load = {value, bar};
    cell.Children().Append(line);
    cell.Children().Append(bar);
    cell.Margin(x::Thickness{4, 2, 4, 2});
    if (!pin)
        return cell;
    cell.ContextFlyout(flyout);
    return pin_button(cell, flyout, title);
}

std::wstring percentage(double n, hstring const &language) {
    return format_number(n, 0, language) + L"%";
}

hstring battery_note(Json const &sample, hstring const &language) {
    if (on_ac(sample)) {
        auto prefix = tr(language, L"От сети", L"On AC", L"接通电源");
        auto percent = number(sample, L"batteryPercent");
        return percent ? hstring{std::wstring{prefix} + L" · " + percentage(*percent, language)} : prefix;
    }
    if (auto minutes = number(sample, L"timeLeftMin"); minutes && *minutes > 0 && *minutes < 100'000) {
        auto prefix = tr(language, L"Осталось", L"Left", L"剩余");
        int duration = static_cast<int>(*minutes);
        wchar_t time[32]{};
        swprintf_s(time, L" %d:%02d", duration / 60, duration % 60);
        return hstring{std::wstring{prefix} + time};
    }
    if (auto percent = number(sample, L"batteryPercent"))
        return hstring{percentage(*percent, language)};
    return L"";
}

constexpr size_t overview_count = 6;

struct SensorFields {
    std::array<Reading, readings.size()> cards;
    Json latest{nullptr};
    bool expanded{};
};

void update_readings(SensorFields const &fields, Json const &sample, bool live,
                     hstring const &language, size_t first = 0) {
    auto package = live ? number(sample, L"cpuWatts") : std::nullopt;
    auto count = fields.expanded ? readings.size() : overview_count;
    for (size_t i = first; i < count; ++i) {
        auto const &spec = readings[i];
        auto const &field = fields.cards[i];
        auto measure = live ? number(sample, spec.key) : std::nullopt;
        hstring note;
        if (i == 0 && package) {
            note = hstring{format_number(*package, 1, language) + L" " + std::wstring{watts.text(language)}};
        } else if (i == 1 && live) {
            note = battery_note(sample, language);
        } else if (i == 4) {
            // Positive = into the battery. Firmware reports exactly 0 while it holds the limit.
            bool ac = live && on_ac(sample);
            auto title = spec.title.text(language);
            std::wstring detail;
            if (measure && *measure > 0.05) {
                title = tr(language, L"Заряжается", L"Charging", L"正在充电");
            } else if (measure && *measure < -0.05) {
                title = tr(language, L"Разряжается", L"Discharging", L"正在放电");
                if (ac)
                    detail = tr(language, L"При подключённой сети", L"While on AC", L"已接通电源");
            } else if (measure && ac) {
                title = tr(language, L"Батарея в покое", L"Battery idle", L"电池闲置");
                detail = tr(language, L"Питание от сети", L"Running on AC", L"由电源供电");
                if (auto limit = str(sample, L"chargeLabel"); !limit.empty() && limit != L"—")
                    detail += std::wstring{L" · "} + std::wstring{limit};
            }
            set_text(field.title, title);
            if (measure) {
                if (detail.empty() && ac) {
                    if (auto charger = number(sample, L"chargerWatts"))
                        detail = std::wstring{tr(language, L"Блок питания: ", L"Charger: ", L"电源适配器：")} +
                                 format_number(*charger, 0, language) + L" " +
                                 std::wstring{watts.text(language)};
                } else if (detail.empty()) {
                    detail = battery_note(sample, language);
                }
                note = hstring{detail};
            }
        }
        hstring value = measure ? hstring{format_number(*measure * spec.multiplier, spec.decimals, language) +
                                          L" " + std::wstring{spec.unit.text(language)}}
                                : hstring{L"—"};
        set_text(field.value, value);
        set_text(field.note, note);
        field.note.Visibility(note.empty() ? x::Visibility::Collapsed : x::Visibility::Visible);
    }
}
} // namespace

Sensors make_sensors(Json const &pins, Actions const &actions) {
    c::StackPanel root;
    root.Spacing(8);
    c::Grid header;
    auto title = text_block(16);
    title.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
    title.Text(tr(actions.language, L"Датчики", L"Sensors", L"传感器"));
    title.VerticalAlignment(x::VerticalAlignment::Center);
    x::Automation::AutomationProperties::SetHeadingLevel(
        title, x::Automation::Peers::AutomationHeadingLevel::Level2);
    header.Children().Append(title);
    bool gigabytes = false;
    if (auto memory = find_pin(pins, L"ram_load")) {
        for (auto const &option : children(memory))
            gigabytes = gigabytes || (str(option, L"kind") == L"unit-gigabytes" && flag(option, L"selected"));
    }
    if (pins && !children(pins).empty()) {
        c::MenuFlyout flyout;
        flyout.Opening([pins, actions](auto const &sender, auto const &) {
            auto menu = sender.template as<c::MenuFlyout>();
            if (menu.Items().Size())
                return;
            for (auto const &spec : readings) {
                if (auto pin = find_pin(pins, spec.pin)) {
                    c::MenuFlyoutSubItem category;
                    category.Text(spec.title.text(actions.language));
                    append_pin_menu(pin, actions,
                                    [category](auto const &item) { category.Items().Append(item); });
                    menu.Items().Append(category);
                }
            }
            for (size_t i = 0; i < load_pins.size(); ++i) {
                if (auto pin = find_pin(pins, load_pins[i])) {
                    c::MenuFlyoutSubItem category;
                    category.Text(load_titles[i].text(actions.language));
                    append_pin_menu(pin, actions,
                                    [category](auto const &item) { category.Items().Append(item); });
                    menu.Items().Append(category);
                }
            }
        });
        c::Button options;
        c::FontIcon glyph;
        glyph.Glyph(L"\ue712");
        glyph.FontSize(14);
        options.HorizontalAlignment(x::HorizontalAlignment::Right);
        options.Content(glyph);
        options.Flyout(flyout);
        x::Automation::AutomationProperties::SetName(
            options, tr(actions.language, L"Настройки датчиков", L"Sensor settings", L"传感器设置"));
        header.Children().Append(options);
    }
    root.Children().Append(header);
    auto status = text_block(12);
    status.TextWrapping(x::TextWrapping::Wrap);
    root.Children().Append(status);

    auto fields = std::make_shared<SensorFields>();
    c::Grid overview;
    for (size_t i = 0; i < overview_count; ++i) {
        auto const &spec = readings[i];
        overview.Children().Append(reading_card(fields->cards[i], spec, find_pin(pins, spec.pin), actions));
    }
    adaptive_grid(overview, 3, 130);
    root.Children().Append(overview);

    std::array<Load, load_keys.size()> loads;
    c::Grid usage;
    for (size_t i = 0; i < loads.size(); ++i) {
        usage.Children().Append(
            load_cell(loads[i], load_labels[i].text(actions.language), load_titles[i].text(actions.language),
                      find_pin(pins, load_pins[i]), actions));
    }
    // "12,4 / 31,5 ГБ" beside the label and pin marks does not fit a quarter of the row.
    adaptive_grid(usage, gigabytes ? 2 : 4, 100);
    root.Children().Append(usage);
    c::Expander more;
    more.HorizontalAlignment(x::HorizontalAlignment::Stretch);
    more.HorizontalContentAlignment(x::HorizontalAlignment::Stretch);
    more.Header(box_value(tr(actions.language, L"Все датчики", L"All sensors", L"全部传感器")));
    // Collapsed readings need neither a XAML tree on launch nor updates at 2 Hz.
    // Recheck freshness when expanding between samples, including after a pause.
    std::weak_ptr<SensorFields> weak = fields;
    more.Expanding([weak, pins, actions](c::Expander const &sender, auto const &) {
        auto state = weak.lock();
        if (!state)
            return;
        if (!sender.Content()) {
            c::Grid details;
            for (size_t i = overview_count; i < readings.size(); ++i) {
                auto const &spec = readings[i];
                details.Children().Append(reading_card(state->cards[i], spec, find_pin(pins, spec.pin), actions));
            }
            adaptive_grid(details, 3, 150);
            sender.Content(details);
        }
        state->expanded = true;
        auto stamp = number(state->latest, L"sampledTicks");
        update_readings(*state, state->latest, stamp && fresh(*stamp), actions.language, overview_count);
    });
    more.Collapsed([weak](auto const &, auto const &) {
        if (auto state = weak.lock())
            state->expanded = false;
    });
    root.Children().Append(more);

    auto update = [fields, loads, status, gigabytes, language = actions.language,
                   last = 0.0, opening = true](Json const &sample) mutable {
        auto stamp = number(sample, L"sampledTicks");
        if (stamp && *stamp < last && fresh(last))
            return;
        if (stamp)
            last = *stamp;
        bool live = stamp && fresh(*stamp);
        // The first page carries cached values; the live sample is already on its way.
        // The empty fill made while building the page must not use up the flag.
        bool first = sample && (sample.Size() == 0 || std::exchange(opening, false));
        auto message = !sample ? tr(language, L"Нет связи", L"Disconnected", L"连接已断开")
                       : first ? tr(language, L"Чтение датчиков…", L"Reading sensors…", L"正在读取传感器…")
                       : stamp ? tr(language, L"Данные устарели", L"Out of date", L"数据已过期")
                               : tr(language, L"Датчики недоступны", L"Sensors unavailable", L"传感器不可用");
        status.Visibility(live ? x::Visibility::Collapsed : x::Visibility::Visible);
        if (!live)
            set_text(status, message);
        fields->latest = sample;
        update_readings(*fields, sample, live, language);
        for (size_t i = 0; i < loads.size(); ++i) {
            auto amount = live ? number(sample, load_keys[i]) : std::nullopt;
            double n = std::clamp(amount.value_or(0), 0.0, 100.0);
            set_text(loads[i].value, amount ? hstring{percentage(n, language)} : hstring{L"—"});
            if (loads[i].bar.Value() != n)
                loads[i].bar.Value(n);
        }
        auto used = live ? number(sample, L"ramUsedMb") : std::nullopt;
        auto total = live ? number(sample, L"ramTotalMb") : std::nullopt;
        if (gigabytes && used && total)
            set_text(loads[3].value, hstring{format_number(*used / 1024.0, 1, language) + L" / " +
                                             format_number(*total / 1024.0, 1, language) + L" " +
                                             std::wstring{tr(language, L"ГБ", L"GB", L"GB")}});
    };
    update(Json{});
    return {root, update};
}
} // namespace gh
