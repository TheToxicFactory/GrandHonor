//! Compact Fluent settings cards, choices and contextual controls.
use super::*;
use gpui::{Corner, Pixels, Point, anchored, deferred, point};

pub(super) fn is_card(item: &ControlItem) -> bool {
    item.kind
        .as_deref()
        .is_some_and(|kind| kind.starts_with("settings-card:"))
}

pub(super) fn level_tiles(
    item: &ControlItem,
    index: usize,
    ctx: &Ctx,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let palette = ctx.palette;
    let haptics = item.kind.as_deref() == Some("haptic-tiles");
    let bars = if haptics { 3 } else { 2 };
    let mut row = div().id(("levels", index)).flex().gap_2();
    for (index, option) in item
        .children
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let id = ("level", index);
        let selected = option.selected;
        let color = rgba(if selected {
            palette.accent_text
        } else {
            palette.text
        });
        let button = if let Some(command) = option.command.filter(|_| !ctx.busy) {
            let entity = cx.entity().downgrade();
            control(id, palette, move |_, cx| {
                let _ = entity.update(cx, |panel, cx| panel.request(command, cx));
            })
            .hover(move |el| {
                if selected {
                    el.opacity(0.94)
                } else {
                    el.bg(rgba(palette.group_hover))
                }
            })
            .active(move |el| el.opacity(0.82))
        } else {
            div().id(id).when(option.disabled, |el| el.opacity(0.45))
        };
        let filled = index + usize::from(haptics);
        let indicator = div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(2.5))
            .children((0..bars).map(|bar| {
                div()
                    .w(px(3.))
                    .h(px(7. + bar as f32 * 4.))
                    .rounded_full()
                    .bg(color)
                    .opacity(if bar < filled { 1. } else { 0.26 })
            }));
        row = row.child(
            palette
                .surface(button)
                .flex_1()
                .min_w_0()
                .min_h(px(48.))
                .rounded(px(palette.radius))
                .flex()
                .items_center()
                .gap_2()
                .px(px(11.))
                .py(px(8.))
                .when(selected, |el| el.bg(rgba(palette.accent)))
                .text_color(color)
                .child(indicator)
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(option.text.clone()),
                ),
        );
    }
    row
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PopupKind {
    Context,
    Choice,
}

pub(super) struct Popup {
    page: Vec<String>,
    card: String,
    kind: PopupKind,
    position: Point<Pixels>,
    trigger: Option<Bounds<Pixels>>,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
}

impl Popup {
    pub(super) fn on_page(&self, page: &[String]) -> bool {
        self.page == page
    }

    fn is(&self, card: &str, kind: PopupKind) -> bool {
        self.card == card && self.kind == kind
    }

    pub(super) fn slider_card(&self) -> Option<&str> {
        (self.kind == PopupKind::Context).then_some(self.card.as_str())
    }

}

pub(super) fn dismiss(panel: &mut Panel, window: &mut Window, cx: &mut Context<Panel>) {
    let Some(popup) = panel.popup.take() else { return };
    if popup.focus.contains_focused(window, cx) {
        window.focus(popup.previous_focus.as_ref().unwrap_or(&panel.focus));
    }
    cx.notify();
}

pub(super) fn slider_for_card<'a>(items: &'a [ControlItem], card: &str) -> Option<&'a ControlItem> {
    let card = find_page(items, card)?;
    find_child(card.children.as_deref()?, "card-context")?
        .children
        .as_deref()?
        .iter()
        .find(|item| matches!(item.kind.as_deref(), Some("slider" | "sdr-slider" | "brightness-slider")))
}

fn find_child<'a>(items: &'a [ControlItem], kind: &str) -> Option<&'a ControlItem> {
    items.iter().find(|item| item.kind.as_deref() == Some(kind))
}

pub(super) fn card_icon(kind: &str) -> &'static str {
    match kind {
        "refresh-rate" => "\u{e72c}",
        "update" => "\u{e8d6}",
        "display" => "\u{e7f4}",
        "hdr" => "\u{e9e9}",
        "screen-off-ac" => "\u{e7b5}",
        "screen-off-battery" => "\u{e823}",
        "brightness" => "\u{e706}",
        "color" => "\u{e790}",
        "eye" => "\u{e890}",
        "contrast" => "\u{e793}",
        "video" => "\u{e714}",
        "keyboard" => "\u{e765}",
        "time" => "\u{e916}",
        "volume" => "\u{e767}",
        "touchpad" => "\u{e7c9}",
        "driver" => "\u{e896}",
        "archive" => "\u{e8b7}",
        "startup" => "\u{e7f8}",
        "osd" => "\u{e7e7}",
        "restore" => "\u{e81c}",
        "language" => "\u{e8c1}",
        "transfer" => "\u{e8ab}",
        "quit" => "\u{e7e8}",
        "battery" => "\u{e83f}",
        "plug" => "\u{e95f}",
        "apps" => "\u{e71d}",
        "chart" => "\u{e9d2}",
        "moon" => "\u{e708}",
        _ => "\u{e713}",
    }
}

fn button_surface(
    button: Stateful<Div>,
    palette: Palette,
    enabled: bool,
    primary: bool,
) -> Stateful<Div> {
    let accent = rgba(palette.accent);
    button
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .min_h(px(30.))
        .max_w(px(192.))
        .px(px(9.))
        .bg(if primary {
            accent
        } else {
            rgba(palette.seg_track)
        })
        .border_color(rgba(palette.card_stroke))
        .rounded(px(4.))
        .text_size(px(12.))
        .when(primary, |el| el.text_color(rgba(palette.accent_text)))
        .when(enabled, |el| {
            el.hover(move |el| {
                el.bg(if primary {
                    accent.blend(rgba(0xffffff1a))
                } else {
                    rgba(palette.hover)
                })
            })
            .active(move |el| {
                el.bg(if primary {
                    accent.blend(rgba(0x0000001a))
                } else {
                    rgba(palette.accent_soft)
                })
            })
            .focus(move |el| el.border_color(rgba(palette.focus)))
        })
}

fn open(
    panel: &mut Panel,
    card: &str,
    kind: PopupKind,
    position: Point<Pixels>,
    trigger: Option<Bounds<Pixels>>,
    window: &mut Window,
    cx: &mut Context<Panel>,
) {
    let same_popup = panel.popup.as_ref().is_some_and(|popup| popup.is(card, kind));
    dismiss(panel, window, cx);
    if !same_popup {
        let focus = cx.focus_handle();
        let previous_focus = window.focused(cx);
        window.focus(&focus);
        panel.popup = Some(Popup {
            page: panel.path.clone(),
            card: card.to_string(),
            kind,
            position,
            trigger,
            focus,
            previous_focus,
        });
    }
    cx.notify();
}

fn popup_button(
    card: &str,
    kind: PopupKind,
    label: &str,
    enabled: bool,
    ctx: &Ctx,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let palette = ctx.palette;
    let id = match kind {
        PopupKind::Context => "more",
        PopupKind::Choice => "choice",
    };
    let bounds = std::rc::Rc::new(std::cell::Cell::<Option<Bounds<Pixels>>>::new(None));
    let measured = bounds.clone();
    let measure = gpui::canvas(move |rect, _, _| measured.set(Some(rect)), |_, _, _, _| {})
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .right_0();
    let button = if enabled {
        let entity = cx.entity().downgrade();
        let card = card.to_string();
        control(id, palette, move |window, cx| {
            let rect = bounds.get();
            let position = rect.map_or_else(|| window.mouse_position(), |rect| rect.bottom_right());
            let position = point(position.x, position.y + px(4.));
            let _ = entity.update(cx, |panel, cx| {
                open(panel, &card, kind, position, rect, window, cx)
            });
        })
    } else {
        div().id(id).border_1().opacity(0.45)
    };
    button_surface(button, palette, enabled, false)
        .relative()
        .child(measure)
        .when(kind == PopupKind::Context, |el| {
            let title =
                SharedString::from(t("Дополнительные параметры", "More settings", "更多设置"));
            let open = ctx.popup.is_some_and(|popup| popup.is(card, kind));
            el.w(px(32.))
                .px_0()
                .child(glyph("\u{e712}", 14.))
                .when(!open, |el| {
                    el.tooltip(move |_, cx| {
                        cx.new(|_| HelpTip {
                            text: title.clone(),
                            palette,
                        })
                        .into()
                    })
                })
        })
        .when(kind == PopupKind::Choice, |el| {
            el.child(div().min_w_0().truncate().child(label.to_string()))
                .child(div().flex_none().child(glyph("\u{e70d}", 10.)))
        })
}

fn choice_list(items: &[ControlItem], ctx: &Ctx, cx: &Context<Panel>) -> Div {
    let palette = ctx.palette;
    let mut list = div().flex().flex_col().gap(px(2.));
    for (index, item) in items.iter().enumerate() {
        let id = ("choice-item", index);
        let button = if let Some(command) = item.command.filter(|_| !ctx.busy) {
            let entity = cx.entity().downgrade();
            let confirm = item.kind.as_deref() == Some("choice-confirm");
            control(id, palette, move |window, cx| {
                let _ = entity.update(cx, |panel, cx| {
                    if !confirm {
                        dismiss(panel, window, cx);
                    }
                    panel.request(command, cx);
                });
            })
            .hover(move |el| el.bg(rgba(palette.hover)))
            .active(move |el| el.bg(rgba(palette.accent_soft)))
        } else {
            div().id(id).border_1().border_color(rgba(0)).opacity(0.45)
        };
        list = list.child(
            button
                .flex()
                .items_center()
                .gap(px(8.))
                .min_h(px(30.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(4.))
                .when(item.selected, |el| el.bg(rgba(palette.seg_track)))
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .text_color(rgba(palette.accent))
                        .when(item.selected, |el| el.child(glyph("\u{e73e}", 12.))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(13.)).child(item.text.clone()))
                        .when_some(item.help.clone(), |el, help| {
                            el.child(help_line(help, &item.text, palette.muted, palette))
                        }),
                ),
        );
    }
    list
}

fn render_popup(popup: &Popup, content: Div, ctx: &Ctx, cx: &Context<Panel>) -> AnyElement {
    let palette = ctx.palette;
    let trigger = popup.trigger;
    let body = div()
        .id("settings-popup")
        .occlude()
        .track_focus(&popup.focus)
        .tab_group()
        .tab_index(0)
        .tab_stop(false)
        .max_h(px(340.))
        .w(px(if popup.kind == PopupKind::Choice {
            254.
        } else {
            350.
        }))
        .overflow_y_scroll()
        .p(px(8.))
        .rounded(px(8.))
        .bg(rgba(palette.elevated))
        .border_1()
        .border_color(rgba(palette.card_stroke))
        .shadow_lg()
        .on_mouse_move(cx.listener(|panel, event: &gpui::MouseMoveEvent, _, cx| {
            if panel.slider_active && event.pressed_button == Some(gpui::MouseButton::Left) {
                panel.slider_move(event.position.x, cx);
            }
        }))
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|panel, _, _, cx| panel.slider_finish(cx)),
        )
        .on_mouse_down_out(
            cx.listener(move |panel, event: &gpui::MouseDownEvent, window, cx| {
                if !trigger.is_some_and(|rect| rect.contains(&event.position)) {
                    dismiss(panel, window, cx);
                }
            }),
        )
        .child(content)
        .with_system_motion(
            SharedString::from(format!("popup-{}-{}", popup.card, popup.kind == PopupKind::Choice)),
            Animation::new(Duration::from_millis(150)).with_easing(fluent_ease_out),
            |el, progress| el.opacity(progress).relative().top(px(-4. * (1. - progress))),
        );
    deferred(
        anchored()
            .anchor(Corner::TopRight)
            .position(popup.position)
            .snap_to_window_with_margin(px(10.))
            .child(body),
    )
    .with_priority(2)
    .into_any_element()
}

pub(super) fn render_card(
    item: &ControlItem,
    index: usize,
    prefix: &str,
    ctx: &Ctx,
    cx: &Context<Panel>,
) -> Div {
    let palette = ctx.palette;
    let children = item.children.as_deref().unwrap_or_default();
    let context = find_child(children, "card-context");
    let select = find_child(children, "card-choice");
    let mut card = palette.surface(div()).rounded(px(palette.radius));
    let id = ("settings-card", index);
    let whole_link = match children {
        [link] if link.kind.as_deref() == Some("card-link") => Some(link),
        _ => None,
    };
    let mut row = if let Some(link) = whole_link {
        let entity = cx.entity().downgrade();
        let name = link.text.clone();
        control(id, palette, move |_, cx| {
            let _ = entity.update(cx, |panel, cx| {
                panel.popup = None;
                panel.path.push(name.clone());
                cx.notify();
            });
        })
        .rounded(px(palette.radius))
        .hover(move |el| el.bg(rgba(palette.hover)))
        .active(move |el| el.bg(rgba(palette.accent_soft)))
    } else {
        div().id(id).border_1().border_color(rgba(0))
    }
    .flex()
    .items_center()
    .gap(px(12.))
    .min_h(px(53.))
    .px(px(13.))
    .py(px(8.))
    .child(
        div()
            .flex_none()
            .w(px(20.))
            .text_color(rgba(palette.muted))
            .child(glyph(
                card_icon(
                    item.kind
                        .as_deref()
                        .unwrap_or("")
                        .trim_start_matches("settings-card:"),
                ),
                17.,
            )),
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().text_size(px(13.5)).child(item.text.clone()))
            .when_some(item.help.clone(), |el, help| {
                el.child(help_line(help, &item.text, palette.muted, palette))
            }),
    );
    if let Some(link) = whole_link {
        let row = row
            .when_some(link.badge.clone(), |el, badge| {
                el.child(badge_pill(badge, false, palette))
            })
            .child(div().flex_none().child(glyph("\u{e76c}", 12.)));
        return card.child(row);
    }
    for (index, child) in children.iter().enumerate() {
        let kind = child.kind.as_deref();
        if !matches!(
            kind,
            Some("switch" | "card-action" | "card-primary" | "card-danger" | "card-link")
        ) {
            continue;
        }
        let id = ("card-control", index);
        let is_link = kind == Some("card-link");
        let enabled = is_link || child.command.is_some_and(|_| !ctx.busy);
        let button = if enabled {
            let entity = cx.entity().downgrade();
            let command = child.command;
            let name = child.text.clone();
            control(id, palette, move |_, cx| {
                let _ = entity.update(cx, |panel, cx| {
                    if is_link {
                        panel.popup = None;
                        panel.path.push(name.clone());
                        cx.notify();
                    } else if let Some(command) = command {
                        panel.request(command, cx);
                    }
                });
            })
        } else {
            div().id(id).border_1().opacity(0.45)
        };
        row = row.child(if kind == Some("switch") {
            let animate = ctx
                .motion
                .flipped
                .contains(&format!("{prefix}/{}/{}", item.text, child.text));
            button
                .flex_none()
                .rounded(px(4.))
                .p(px(3.))
                .when(enabled, |el| {
                    el.hover(move |el| el.bg(rgba(palette.hover)))
                        .active(move |el| el.bg(rgba(palette.accent_soft)))
                })
                .child(render_switch(
                    child.selected,
                    animate,
                    format!("switch-{}-{}", item.text, ctx.generation).into(),
                    palette,
                ))
        } else {
            button_surface(button, palette, enabled, kind == Some("card-primary"))
                .when(kind == Some("card-danger"), |el| {
                    el.text_color(rgba(palette.danger))
                })
                .when_some(child.help.clone(), |el, help| {
                    let text = SharedString::from(help);
                    el.tooltip(move |_, cx| {
                        cx.new(|_| HelpTip {
                            text: text.clone(),
                            palette,
                        })
                        .into()
                    })
                })
                .child(child.text.clone())
        });
    }
    if let Some(select) = select {
        let options = select.children.as_deref().unwrap_or_default();
        let label = select.badge.as_deref().or_else(|| {
            options
                .iter()
                .find(|option| option.selected)
                .map(|option| option.text.as_str())
        });
        row = row.child(popup_button(
            &item.text,
            PopupKind::Choice,
            label.unwrap_or("—"),
            options.iter().any(|option| option.command.is_some()),
            ctx,
            cx,
        ));
        if let Some(popup) = ctx
            .popup
            .filter(|popup| popup.is(&item.text, PopupKind::Choice))
        {
            card = card.child(render_popup(popup, choice_list(options, ctx, cx), ctx, cx));
        }
    }
    if let Some(context) = context {
        let name = item.text.clone();
        row = row
            .child(popup_button(
                &item.text,
                PopupKind::Context,
                "",
                true,
                ctx,
                cx,
            ))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |panel, event: &gpui::MouseDownEvent, window, cx| {
                    open(
                        panel,
                        &name,
                        PopupKind::Context,
                        event.position,
                        None,
                        window,
                        cx,
                    )
                }),
            );
        if let Some(popup) = ctx
            .popup
            .filter(|popup| popup.is(&item.text, PopupKind::Context))
        {
            let body = div().flex().flex_col().gap(px(3.)).child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .px(px(4.))
                    .pb(px(4.))
                    .child(context.text.clone()),
            );
            let prefix = format!("{prefix}/{}/{}", item.text, context.text);
            let compact_ctx = Ctx {
                in_popup: true,
                ..ctx.clone()
            };
            let body = render_children(
                body,
                context.children.as_deref().unwrap_or_default(),
                &prefix,
                &compact_ctx,
                cx,
            );
            card = card.child(render_popup(popup, body, ctx, cx));
        }
    }
    card.child(row)
}
