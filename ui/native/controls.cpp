#include "common.h"
#include <cmath>
#include <memory>
#include <string_view>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>

namespace gh {
namespace {
namespace automation = x::Automation;

x::Media::Brush brush(wchar_t const *name) {
    auto resources = x::Application::Current().Resources();
    auto key = box_value(name);
    if (resources.HasKey(key)) {
        return resources.Lookup(key).try_as<x::Media::Brush>();
    }
    return nullptr;
}

c::TextBlock label(hstring const &text, bool secondary = false) {
    c::TextBlock view;
    view.Text(text);
    view.TextWrapping(x::TextWrapping::WrapWholeWords);
    if (secondary) {
        view.FontSize(12);
        if (auto ink = brush(L"TextFillColorSecondaryBrush"))
            view.Foreground(ink);
    }
    return view;
}

void describe(x::FrameworkElement const &view, hstring const &name, hstring const &help) {
    if (!name.empty())
        automation::AutomationProperties::SetName(view, name);
    if (!help.empty())
        automation::AutomationProperties::SetHelpText(view, help);
}

c::FontIcon glyph(wchar_t const *value) {
    c::FontIcon icon;
    icon.FontFamily(x::Media::FontFamily(L"Segoe Fluent Icons"));
    icon.Glyph(value);
    icon.FontSize(16);
    return icon;
}

wchar_t const *card_glyph(std::wstring_view kind) {
    struct Icon {
        std::wstring_view kind;
        wchar_t const *glyph;
    };
    static constexpr Icon icons[] = {
        {L"refresh-rate", L"\uE72C"},
        {L"update", L"\uE8D6"},
        {L"display", L"\uE7F4"},
        {L"hdr", L"\uE9E9"},
        {L"screen-off-ac", L"\uE7B5"},
        {L"screen-off-battery", L"\uE823"},
        {L"brightness", L"\uE706"},
        {L"color", L"\uE790"},
        {L"eye", L"\uE890"},
        {L"contrast", L"\uE793"},
        {L"video", L"\uE714"},
        {L"keyboard", L"\uE765"},
        {L"time", L"\uE916"},
        {L"volume", L"\uE767"},
        {L"touchpad", L"\uE7C9"},
        {L"driver", L"\uE896"},
        {L"archive", L"\uE8B7"},
        {L"startup", L"\uE7F8"},
        {L"osd", L"\uE7E7"},
        {L"restore", L"\uE81C"},
        {L"language", L"\uE8C1"},
        {L"transfer", L"\uE8AB"},
        {L"quit", L"\uE7E8"},
        {L"battery", L"\uE83F"},
        {L"plug", L"\uE95F"},
        {L"apps", L"\uE71D"},
        {L"chart", L"\uE9D2"},
        {L"moon", L"\uE708"},
        {L"profile-balanced", L"\uEC49"},
        {L"profile-performance", L"\uE945"},
    };
    for (auto const &icon : icons)
        if (icon.kind == kind)
            return icon.glyph;
    return L"\uE713";
}

void append(c::Panel const &panel, x::FrameworkElement const &child) {
    if (child)
        panel.Children().Append(child);
}

c::Grid row() {
    c::Grid view;
    c::ColumnDefinition main;
    main.Width(x::GridLength{1, x::GridUnitType::Star});
    view.ColumnDefinitions().Append(main);
    c::ColumnDefinition trailing;
    trailing.Width(x::GridLength{1, x::GridUnitType::Auto});
    view.ColumnDefinitions().Append(trailing);
    view.ColumnSpacing(12);
    return view;
}

x::FrameworkElement heading(Json const &item) {
    c::StackPanel view;
    view.Spacing(3);
    view.Margin(x::Thickness{0, 6, 0, 0});
    auto title = label(str(item));
    title.FontWeight(Windows::UI::Text::FontWeight{600});
    automation::AutomationProperties::SetHeadingLevel(title,
                                                      automation::Peers::AutomationHeadingLevel::Level2);
    view.Children().Append(title);
    auto help = str(item, L"help");
    if (!help.empty())
        view.Children().Append(label(help, true));
    auto badge = str(item, L"badge");
    if (!badge.empty()) {
        auto value = label(badge, true);
        value.MaxWidth(180);
        view.Children().Append(value);
    }
    return view;
}

c::Grid summary(Json const &item, wchar_t const *leading = nullptr, wchar_t const *trailing = nullptr,
                bool on_accent = false) {
    auto view = row();
    c::StackPanel words;
    words.Spacing(3);
    words.VerticalAlignment(x::VerticalAlignment::Center);
    auto text = str(item);
    auto help = str(item, L"help");
    auto badge = str(item, L"badge");
    if (!text.empty())
        words.Children().Append(label(text));
    if (!help.empty()) {
        auto detail = label(help, !on_accent);
        detail.FontSize(12);
        words.Children().Append(detail);
    }
    if (leading) {
        auto icon = glyph(leading);
        icon.HorizontalAlignment(x::HorizontalAlignment::Left);
        icon.VerticalAlignment(x::VerticalAlignment::Center);
        words.Margin(x::Thickness{30, 0, 0, 0});
        view.Children().Append(icon);
    }
    view.Children().Append(words);
    c::StackPanel end;
    end.Spacing(6);
    end.Orientation(c::Orientation::Horizontal);
    end.VerticalAlignment(x::VerticalAlignment::Center);
    if (!badge.empty()) {
        auto status = label(badge, true);
        status.MaxWidth(144);
        end.Children().Append(status);
    }
    if (trailing)
        end.Children().Append(glyph(trailing));
    if (end.Children().Size()) {
        c::Grid::SetColumn(end, 1);
        view.Children().Append(end);
    }
    return view;
}

c::Border surface(x::FrameworkElement const &content) {
    c::Border view;
    view.CornerRadius(x::CornerRadius{6, 6, 6, 6});
    view.Padding(x::Thickness{12, 8, 12, 8});
    if (auto fill = brush(L"CardBackgroundFillColorDefaultBrush"))
        view.Background(fill);
    if (auto stroke = brush(L"CardStrokeColorDefaultBrush")) {
        view.BorderBrush(stroke);
        view.BorderThickness(x::Thickness{1, 1, 1, 1});
    }
    view.Child(content);
    return view;
}

void action_style(c::Button const &button, hstring const &kind) {
    if (kind == L"primary" || kind == L"cta" || kind == L"card-primary") {
        auto resources = x::Application::Current().Resources();
        auto key = box_value(L"AccentButtonStyle");
        if (resources.HasKey(key))
            button.Style(resources.Lookup(key).as<x::Style>());
    } else if (kind == L"danger" || kind == L"card-danger") {
        if (auto ink = brush(L"SystemFillColorCriticalBrush"))
            button.Foreground(ink);
    }
}

bool available(Json const &item) {
    return !flag(item, L"disabled") && command(item).has_value();
}

c::Button action_button(Json const &item, Actions const &actions, bool compact = false,
                        wchar_t const *profile_icon = nullptr) {
    c::Button button;
    auto kind = str(item, L"kind");
    auto text = str(item);
    auto help = str(item, L"help");
    bool selected = flag(item, L"selected");
    button.HorizontalAlignment(compact ? x::HorizontalAlignment::Left : x::HorizontalAlignment::Stretch);
    button.HorizontalContentAlignment(x::HorizontalAlignment::Stretch);
    button.Content(compact
                       ? label(text).as<x::FrameworkElement>()
                       : summary(item, profile_icon, selected ? L"\uE73E" : nullptr,
                                 profile_icon && selected).as<x::FrameworkElement>());
    button.IsEnabled(available(item));
    describe(button, text, help);
    if (compact && !help.empty())
        c::ToolTipService::SetToolTip(button, box_value(help));
    if (selected) {
        automation::AutomationProperties::SetItemStatus(
            button, tr(actions.language, L"Выбрано", L"Selected", L"已选择"));
    }
    if (profile_icon && selected)
        action_style(button, L"primary");
    else
        action_style(button, kind);
    if (auto id = command(item); id && actions.send && available(item)) {
        button.Click([actions, id = *id](auto const &, auto const &) { actions.send(id); });
    }
    return button;
}

c::Button page_button(Json const &page, Actions const &actions, Json const &display,
                      wchar_t const *icon = nullptr) {
    c::Button button;
    button.HorizontalAlignment(x::HorizontalAlignment::Stretch);
    button.HorizontalContentAlignment(x::HorizontalAlignment::Stretch);
    button.Content(summary(display, icon, L"\uE76C"));
    button.IsEnabled(!flag(page, L"disabled") && static_cast<bool>(actions.navigate));
    describe(button, str(display), str(display, L"help"));
    if (actions.navigate)
        button.Click([actions, page](auto const &, auto const &) { actions.navigate(page); });
    return button;
}

c::ToggleSwitch switch_control(Json const &item, Actions const &actions, bool compact) {
    c::ToggleSwitch toggle;
    auto name = str(item);
    auto help = str(item, L"help");
    toggle.IsOn(flag(item, L"selected"));
    toggle.IsEnabled(available(item));
    toggle.OnContent(box_value(tr(actions.language, L"Вкл.", L"On", L"开")));
    toggle.OffContent(box_value(tr(actions.language, L"Выкл.", L"Off", L"关")));
    if (compact) {
        toggle.MinWidth(0);
        if (!help.empty())
            c::ToolTipService::SetToolTip(toggle, box_value(help));
    } else {
        toggle.Header(summary(item));
    }
    describe(toggle, name, help);
    if (auto id = command(item); id && actions.send && available(item)) {
        if (actions.bind_switch)
            actions.bind_switch(*id, toggle);
        toggle.Toggled([actions, id = *id](auto const &, auto const &) { actions.send(id); });
    }
    return toggle;
}

x::FrameworkElement choice(Json const &item, Actions const &actions, hstring name) {
    c::DropDownButton button;
    auto items = children(item);
    if (auto title = str(item); !title.empty())
        name = title;
    auto current = str(item, L"badge");
    auto selected =
        std::find_if(items.begin(), items.end(), [](auto const &value) { return flag(value, L"selected"); });
    if (current.empty() && selected != items.end())
        current = str(*selected);
    if (current.empty())
        current = tr(actions.language, L"Выбрать", L"Choose", L"选择");
    button.Content(label(current));
    button.MaxWidth(220);
    describe(button, name, current);
    button.IsEnabled(std::any_of(items.begin(), items.end(), available));
    c::MenuFlyout menu;
    menu.Opening([items = std::move(items), send = actions.send](auto const &sender, auto const &) {
        auto entries = sender.template as<c::MenuFlyout>().Items();
        if (entries.Size())
            return;
        for (auto const &option : items) {
            c::RadioMenuFlyoutItem entry;
            entry.Text(str(option));
            entry.IsChecked(flag(option, L"selected"));
            entry.IsEnabled(available(option));
            describe(entry, str(option), str(option, L"help"));
            if (auto id = command(option); id && send && available(option))
                entry.Click([send, id = *id](auto const &, auto const &) { send(id); });
            entries.Append(entry);
        }
    });
    button.Flyout(menu);
    return button;
}

x::FrameworkElement slider(Json const &item, Actions const &actions, hstring accessible_name = {});

c::ScrollViewer context_content(Json const &item, Actions const &actions, bool live) {
    c::StackPanel block;
    block.Spacing(6);
    hstring preceding_title;
    auto entries = children(item);
    for (auto const &child : entries) {
        if (live && !str(child, L"badge").empty() && !command(child) && str(child, L"kind").empty())
            continue;
        if (str(child, L"kind") == L"brightness-slider") {
            auto levels = children(child);
            auto current = std::find_if(levels.begin(), levels.end(),
                                        [](auto const &v) { return flag(v, L"selected"); });
            append(block, actions.brightness_slider(
                              current == levels.end() ? -1 : static_cast<int>(current - levels.begin())));
        } else if (str(child, L"kind") == L"sdr-slider") {
            append(block, actions.sdr_slider(child));
        } else if (str(child, L"kind") == L"slider") {
            append(block, slider(child, actions, preceding_title));
        } else {
            append(block, render_control(child, actions));
            preceding_title = str(child);
        }
    }
    c::ScrollViewer scroll;
    scroll.MaxWidth(440);
    scroll.MaxHeight(420);
    scroll.Content(block);
    return scroll;
}

x::FrameworkElement context_button(Json const &item, Actions const &actions) {
    c::Button button;
    auto name = str(item);
    button.Content(glyph(L"\uE712"));
    describe(button, name, {});
    c::ToolTipService::SetToolTip(button, box_value(name));
    auto entries = children(item);
    bool live = std::any_of(entries.begin(), entries.end(),
                            [](auto const &e) { return str(e, L"kind") == L"brightness-slider"; });
    // Closing a flyout asked for the page with a foreground request, and a foreground reply
    // always rebuilds the page: that rebuild is the flash the whole window shows when a menu is
    // dismissed by a click. Ask again as a background request instead. A page nobody changed
    // comes back identical and is left alone; a level a slider in the menu really moved comes
    // back different and is rebuilt.
    c::Flyout flyout;
    bool sdr = std::any_of(entries.begin(), entries.end(),
                           [](auto const &e) { return str(e, L"kind") == L"sdr-slider"; });
    // The display slider receives readbacks even before its menu opens.
    if (live) {
        flyout.Content(context_content(item, actions, true));
    } else {
        flyout.Opening([item, actions](auto const &sender, auto const &) {
            auto menu = sender.template as<c::Flyout>();
            if (!menu.Content())
                menu.Content(context_content(item, actions, false));
        });
    }
    // A menu with a live slider writes its level straight to the host, so the page still names
    // the level it was built with. While such a menu is open a background refresh must not
    // rebuild the page under it: that rebuild would destroy the menu the user is dragging.
    flyout.Opened([actions, sdr, live](auto &&, auto &&) {
        if (sdr || live)
            actions.hold(true);
    });
    // One handler for both menus: a card that ever carries two sliders must not ask twice.
    flyout.Closed([actions, sdr, live](auto &&, auto &&) {
        if (sdr || live)
            actions.hold(false);
        actions.refresh();
    });
    button.Flyout(flyout);
    return button;
}

x::FrameworkElement settings_card(Json const &item, Actions const &actions, std::wstring_view kind) {
    auto items = children(item);
    auto icon = card_glyph(kind);
    if (items.size() == 1 && str(items.front(), L"kind") == L"card-link") {
        return page_button(items.front(), actions, item, icon);
    }
    c::StackPanel block;
    block.Spacing(8);
    auto card_header = row();
    card_header.RowDefinitions().Append(c::RowDefinition{});
    card_header.RowDefinitions().Append(c::RowDefinition{});
    card_header.RowDefinitions().GetAt(0).Height(x::GridLength{1, x::GridUnitType::Auto});
    card_header.RowDefinitions().GetAt(1).Height(x::GridLength{1, x::GridUnitType::Auto});
    card_header.Children().Append(summary(item, icon));
    block.Children().Append(card_header);
    auto name = str(item);
    c::StackPanel accessories;
    accessories.Orientation(c::Orientation::Horizontal);
    accessories.Spacing(6);
    for (auto const &child : items) {
        auto type = str(child, L"kind");
        if (type == L"card-choice")
            append(accessories, choice(child, actions, name));
        else if (type == L"card-context")
            append(accessories, context_button(child, actions));
        else if (type == L"switch")
            append(accessories, switch_control(child, actions, true));
        else if (type == L"card-action" || type == L"card-primary" || type == L"card-danger")
            append(accessories, action_button(child, actions, true));
        else
            append(block, render_control(child, actions));
    }
    if (accessories.Children().Size()) {
        accessories.HorizontalAlignment(x::HorizontalAlignment::Right);
        accessories.VerticalAlignment(x::VerticalAlignment::Center);
        c::Grid::SetColumn(accessories, 1);
        card_header.Children().Append(accessories);
        card_header.SizeChanged([weak = make_weak(accessories)](auto const &, auto const &args) {
            if (auto panel = weak.get()) {
                auto width = args.NewSize().Width;
                bool stack = width < (panel.Children().Size() > 1 ? 520 : 390);
                c::Grid::SetRow(panel, stack ? 1 : 0);
                c::Grid::SetColumn(panel, stack ? 0 : 1);
                panel.Margin(x::Thickness{0, stack ? 8.0 : 0.0, 0, 0});
                panel.Orientation(width < 335 && panel.Children().Size() > 1 ? c::Orientation::Vertical
                                                                             : c::Orientation::Horizontal);
            }
        });
    }
    return surface(block);
}

x::FrameworkElement selection(Json const &item, Actions const &actions, int columns) {
    c::RadioButtons list;
    list.MaxColumns(columns);
    list.HorizontalAlignment(x::HorizontalAlignment::Stretch);
    auto name = str(item);
    describe(list, name, str(item, L"help"));
    c::StackPanel block;
    block.Spacing(8);
    int current = -1;
    std::vector<std::optional<unsigned>> ids;
    for (auto const &option : children(item)) {
        if (!children(option).empty()) {
            append(block, render_control(option, actions));
            continue;
        }
        c::RadioButton button;
        button.Content(summary(option));
        button.IsEnabled(available(option));
        describe(button, str(option), str(option, L"help"));
        if (current < 0 && flag(option, L"selected"))
            current = static_cast<int>(ids.size());
        ids.push_back(available(option) ? command(option) : std::nullopt);
        list.Items().Append(button);
    }
    list.SelectedIndex(current);
    list.SelectionChanged([actions, ids = std::move(ids), current](auto const &source, auto const &) mutable {
        auto index = source.template as<c::RadioButtons>().SelectedIndex();
        if (index >= 0 && static_cast<size_t>(index) < ids.size() && index != current && ids[index]) {
            current = index;
            if (actions.send)
                actions.send(*ids[index]);
        }
    });
    block.Children().InsertAt(0, list);
    if (!name.empty())
        block.Children().InsertAt(0, heading(item));
    return block;
}

struct SliderInput {
    std::vector<std::optional<unsigned>> ids;
    int sent{-1};
    bool dragging{};
    bool queued{};
    Actions actions;
};

x::FrameworkElement slider(Json const &item, Actions const &actions, hstring accessible_name) {
    auto items = children(item);
    if (items.empty())
        return nullptr;
    auto state = std::make_shared<SliderInput>();
    state->actions = actions;
    int selected = 0;
    for (size_t index = 0; index < items.size(); ++index) {
        auto const &option = items[index];
        state->ids.push_back(available(option) ? command(option) : std::nullopt);
        if (flag(option, L"selected"))
            selected = static_cast<int>(index);
    }
    c::Slider view;
    view.Minimum(0);
    view.Maximum(static_cast<double>(items.size() - 1));
    view.StepFrequency(1);
    view.IsThumbToolTipEnabled(false);
    view.Value(selected);
    view.IsEnabled(items.size() > 1 && std::any_of(items.begin(), items.end(), available));
    state->sent = selected;
    auto name = str(item);
    if (name.empty())
        name = accessible_name;
    if (name.empty())
        name = tr(actions.language, L"Уровень", L"Level", L"级别");
    describe(view, name, str(item, L"help"));

    auto schedule = [state](c::Slider const &source) {
        if (state->queued || state->dragging)
            return;
        // A Slider may change Value before a handled PointerPressed bubbles from its thumb.
        // Queue the commit so mouse, keyboard and accessibility input run through one path.
        state->queued = source.DispatcherQueue().TryEnqueue([state, weak = make_weak(source)] {
            state->queued = false;
            auto view = weak.get();
            if (!view || !view.IsLoaded() || state->dragging)
                return;
            auto index = static_cast<int>(std::lround(view.Value()));
            if (index == state->sent || index < 0 || static_cast<size_t>(index) >= state->ids.size())
                return;
            if (state->ids[index] && state->actions.send) {
                state->sent = index;
                state->actions.send(*state->ids[index]);
            }
        });
    };
    view.ValueChanged(
        [schedule](auto const &source, auto const &) { schedule(source.template as<c::Slider>()); });
    view.AddHandler(x::UIElement::PointerPressedEvent(),
                    box_value(x::Input::PointerEventHandler{
                        [state](auto const &, auto const &) { state->dragging = true; }}),
                    true);
    x::Input::PointerEventHandler finish = [state, schedule](auto const &source, auto const &) {
        state->dragging = false;
        schedule(source.template as<c::Slider>());
    };
    auto handler = box_value(finish);
    view.AddHandler(x::UIElement::PointerReleasedEvent(), handler, true);
    view.AddHandler(x::UIElement::PointerCaptureLostEvent(), handler, true);
    view.AddHandler(x::UIElement::PointerCanceledEvent(),
                    box_value(x::Input::PointerEventHandler{
                        [state](auto const &source, auto const &) {
                            // A queued capture-loss callback will see the last committed value.
                            state->dragging = true;
                            source.template as<c::Slider>().Value(state->sent);
                            state->dragging = false;
                        }}),
                    true);
    c::StackPanel block;
    block.Children().Append(view);
    auto first = str(items.front());
    auto last = str(items.back());
    if (!first.empty() || !last.empty()) {
        auto stops = row();
        stops.Children().Append(label(first, true));
        auto end = label(last, true);
        c::Grid::SetColumn(end, 1);
        stops.Children().Append(end);
        block.Children().Append(stops);
    }
    return block;
}

// Applying the current profile is a real command too. Native buttons expose
// Invoke to keyboard and automation and only mark the host-confirmed selection.
x::FrameworkElement profiles(Json const &item, Actions const &actions) {
    c::StackPanel block;
    block.Spacing(8);
    block.Children().Append(heading(item));
    c::Grid line{nullptr};
    for (auto const &option : children(item)) {
        auto kind = str(option, L"kind");
        if (!kind.starts_with(L"profile-") || !children(option).empty()) {
            line = nullptr;
            append(block, render_control(option, actions));
            continue;
        }
        auto button = action_button(option, actions, false, card_glyph(kind));
        button.VerticalAlignment(x::VerticalAlignment::Stretch);
        if (!line) {
            line = row();
            line.ColumnDefinitions().GetAt(1).Width({1, x::GridUnitType::Star});
            block.Children().Append(line);
            line.Children().Append(button);
        } else {
            c::Grid::SetColumn(button, 1);
            line.Children().Append(button);
            line = nullptr;
        }
    }
    return block;
}

x::FrameworkElement tiles(Json const &item, Actions const &actions) {
    c::StackPanel block;
    block.Spacing(6);
    auto items = children(item);
    for (size_t index = 0; index < items.size(); index += 2) {
        auto line = row();
        line.ColumnDefinitions().GetAt(1).Width(x::GridLength{1, x::GridUnitType::Star});
        append(line, render_control(items[index], actions));
        if (index + 1 < items.size()) {
            if (auto second = render_control(items[index + 1], actions)) {
                c::Grid::SetColumn(second, 1);
                append(line, second);
            }
        }
        block.Children().Append(line);
    }
    return block;
}
} // namespace

x::FrameworkElement render_control(Json const &item, Actions const &actions) {
    auto type = str(item, L"kind");
    auto kind = std::wstring_view(type);
    auto text = str(item);
    if (kind == L"metric-pins" || kind == L"metric" || kind == L"pin")
        return nullptr;
    if (kind.starts_with(L"settings-card:"))
        return settings_card(item, actions, kind.substr(14));
    if (kind == L"switch")
        return surface(switch_control(item, actions, false));
    if (kind == L"card-choice")
        return choice(item, actions, text);
    if (kind == L"card-context")
        return context_button(item, actions);
    if (kind == L"slider") {
        auto stops = children(item);
        if ((stops.size() == 21 || stops.size() == 28) && std::wstring_view(str(stops.front(), L"kind")).starts_with(L"video-hdr-"))
            return actions.sdr_slider(item);
        return slider(item, actions);
    }
    if (kind == L"row-2" || kind == L"group-grid")
        return tiles(item, actions);
    if (kind == L"profile-tiles")
        return profiles(item, actions);
    if (kind == L"segment" || kind == L"backlight-tiles" || kind == L"haptic-tiles")
        return selection(item, actions, 4);
    if (kind == L"grid-hours")
        return selection(item, actions, 6);
    if (kind == L"banner") {
        c::InfoBar info;
        info.Title(text);
        info.Message(str(item, L"help"));
        if (auto badge = str(item, L"badge"); !badge.empty())
            info.Content(label(badge, true));
        info.IsClosable(false);
        info.IsOpen(true);
        return info;
    }
    auto nested = children(item);
    if (!nested.empty()) {
        if (!text.empty())
            return page_button(item, actions, item);
        c::StackPanel block;
        block.Spacing(6);
        for (auto const &child : nested)
            append(block, render_control(child, actions));
        return block;
    }
    if (command(item) || flag(item, L"disabled") || kind == L"card-action" || kind == L"card-primary" ||
        kind == L"card-danger" || kind == L"danger" || kind == L"cta" || kind == L"primary")
        return action_button(item, actions);
    if (kind == L"stat" || kind == L"driver" || kind == L"driver-update")
        return surface(summary(item));
    if (!text.empty())
        return heading(item);
    return nullptr;
}
} // namespace gh
