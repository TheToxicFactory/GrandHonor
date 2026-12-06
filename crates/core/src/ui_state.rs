//! Pure panel state/geometry contracts, shared by host and renderer and tested without Windows.

use crate::protocol::ControlItem;

/// Assign semantic keys after building a menu. Named ancestors and headings identify the
/// section, while a slider's numeric stop identifies its otherwise empty-labelled action.
/// Inserting/removing a different section cannot retarget a queued command by numeric id.
pub fn assign_control_keys(items: &mut [ControlItem]) {
    fn walk(items: &mut [ControlItem], prefix: &str) {
        let mut heading = String::new();
        for (index, item) in items.iter_mut().enumerate() {
            let kind = item.kind.as_deref().unwrap_or("");
            if item.children.is_none() && item.command.is_none() && !item.disabled
                && !item.text.is_empty() && kind.is_empty()
            {
                heading = item.text.clone();
            }
            let identity = if item.text.is_empty() {
                if item.children.is_some() {
                    format!("{heading}/{kind}")
                } else {
                    format!("stop:{index}")
                }
            } else {
                format!("{kind}:{}", item.text)
            };
            // A section belongs to the identity of every action, not only blank containers.
            // Indistinguishable siblings intentionally retain the same key: resolution below
            // refuses ambiguity instead of mapping a newly inserted sibling onto an old key.
            let key = format!("{prefix}/{}:{heading}/{}:{identity}", heading.len(), identity.len());
            // Explicit keys, when supplied by a specialized control, take precedence.
            if item.key.is_empty() {
                item.key = key;
            }
            if let Some(children) = &mut item.children {
                walk(children, &item.key);
            }
        }
    }
    walk(items, "");
}

pub fn command_key(items: &[ControlItem], command: u32) -> Option<String> {
    for item in items {
        if item.command == Some(command) {
            return Some(item.key.clone());
        }
        if let Some(key) = item.children.as_deref().and_then(|children| command_key(children, command)) {
            return Some(key);
        }
    }
    None
}

pub fn resolve_command(items: &[ControlItem], key: &str) -> Option<u32> {
    let item = find_control(items, key)?;
    (!item.disabled).then_some(item.command).flatten()
}

/// A key must name exactly one enabled path. Disabled ancestors and duplicate identities
/// cannot authorize commands even if a stale renderer still has their old callback.
pub fn find_control<'a>(items: &'a [ControlItem], key: &str) -> Option<&'a ControlItem> {
    fn walk<'a>(items: &'a [ControlItem], key: &str, disabled: bool,
                found: &mut Option<&'a ControlItem>, count: &mut usize) {
        for item in items {
            let disabled = disabled || item.disabled;
            if item.key == key {
                *count += 1;
                if !disabled { *found = Some(item); }
            }
            if let Some(children) = &item.children { walk(children, key, disabled, found, count); }
        }
    }
    let mut found = None;
    let mut count = 0;
    if key.is_empty() { return None; }
    walk(items, key, false, &mut found, &mut count);
    (count == 1).then_some(found).flatten()
}

/// Resolve one navigation step by identity. Unnamed layout containers are transparent;
/// named pages are separate levels. A caption shared with a heading or another device is
/// never an identity, and ambiguous page keys cannot select the first matching device.
pub fn find_page<'a>(items: &'a [ControlItem], key: &str) -> Option<&'a ControlItem> {
    fn walk<'a>(items: &'a [ControlItem], key: &str, disabled: bool,
                found: &mut Option<&'a ControlItem>, count: &mut usize) {
        for item in items {
            let disabled = disabled || item.disabled;
            if item.key == key && item.children.is_some() {
                *count += 1;
                if !disabled { *found = Some(item); }
            }
            if item.text.is_empty() && let Some(children) = &item.children {
                walk(children, key, disabled, found, count);
            }
        }
    }
    if key.is_empty() { return None; }
    let mut found = None;
    let mut count = 0;
    walk(items, key, false, &mut found, &mut count);
    (count == 1).then_some(found).flatten()
}

/// Keep the nearest existing ancestor after a snapshot change or an old rendered click.
/// This is also applied when navigating: an unchanged later poll need not send a snapshot
/// that could otherwise repair a path to a removed page.
pub fn retain_page_path(items: &[ControlItem], path: &mut Vec<String>) {
    let mut items = items;
    let mut valid = 0;
    for key in path.iter() {
        let Some(page) = find_page(items, key) else { break };
        valid += 1;
        items = page.children.as_deref().unwrap_or_default();
    }
    path.truncate(valid);
}

/// Only a command explicitly built inside a live slider can request the preview path.
/// Ordinary buttons must keep their normal state invalidation and full reconciliation.
pub fn live_slider_owner(items: &[ControlItem], command: u32) -> Option<String> {
    fn walk(items: &[ControlItem], command: u32, disabled: bool, found: &mut Vec<(String, String)>) {
        for item in items {
            let disabled = disabled || item.disabled;
            if let Some(children) = &item.children {
                if item.kind.as_deref() == Some("slider-live") && !disabled {
                    for child in children {
                        if !child.disabled && child.command == Some(command) {
                            found.push((item.key.clone(), child.key.clone()));
                        }
                    }
                }
                walk(children, command, disabled, found);
            }
        }
    }
    let mut found = Vec::new();
    walk(items, command, false, &mut found);
    let [(owner, key)] = found.as_slice() else { return None };
    find_control(items, owner)?;
    (resolve_command(items, key) == Some(command)).then(|| owner.clone())
}

/// Update just the confirmed live control in the cached snapshot. Its action table and
/// invalidation revision remain unchanged; unrelated concurrent changes stay detectable.
pub fn confirm_live_slider(items: &mut [ControlItem], owner: &str, command: u32) -> bool {
    for item in items {
        if item.key == owner && item.kind.as_deref() == Some("slider-live") {
            let Some(children) = &mut item.children else { return false };
            if !children.iter().any(|child| child.command == Some(command)) { return false; }
            for child in children {
                child.selected = child.command == Some(command);
                if child.selected { item.badge = child.badge.clone(); }
            }
            return true;
        }
        if let Some(children) = &mut item.children
            && confirm_live_slider(children, owner, command) { return true; }
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarEdge { Left, Top, Right, Bottom }

impl TaskbarEdge {
    pub fn from_code(code: u32) -> Self {
        match code { 0 => Self::Left, 1 => Self::Top, 2 => Self::Right, _ => Self::Bottom }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkArea {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement { pub x: f32, pub y: f32, pub width: f32, pub height: f32 }

/// Coordinates must all use the same units (logical pixels for the panel, physical for OSD).
/// Desired/minimum sizes never override the real work area, including negative-origin monitors.
pub fn place_at_edge(work: WorkArea, desired: (f32, f32), margin: f32, edge: TaskbarEdge,
                     anchor: Option<(f32, f32)>) -> Placement {
    let available_w = (work.right - work.left).max(1.0);
    let available_h = (work.bottom - work.top).max(1.0);
    let mx = margin.max(0.0).min((available_w - 1.0) / 2.0);
    let my = margin.max(0.0).min((available_h - 1.0) / 2.0);
    let width = desired.0.max(1.0).min(available_w - 2.0 * mx);
    let height = desired.1.max(1.0).min(available_h - 2.0 * my);
    let (ax, ay) = anchor.unwrap_or(((work.left + work.right) / 2.0, (work.top + work.bottom) / 2.0));
    let x = (ax - width / 2.0).clamp(work.left + mx, work.right - width - mx);
    let y = (ay - height / 2.0).clamp(work.top + my, work.bottom - height - my);
    match edge {
        TaskbarEdge::Left => Placement { x: work.left + mx, y, width, height },
        TaskbarEdge::Top => Placement { x, y: work.top + my, width, height },
        TaskbarEdge::Right => Placement { x: work.right - width - mx, y, width, height },
        TaskbarEdge::Bottom => Placement { x, y: work.bottom - height - my, width, height },
    }
}

pub fn infer_taskbar_edge(monitor: WorkArea, work: WorkArea) -> TaskbarEdge {
    [(work.top - monitor.top, TaskbarEdge::Top), (monitor.bottom - work.bottom, TaskbarEdge::Bottom),
     (work.left - monitor.left, TaskbarEdge::Left), (monitor.right - work.right, TaskbarEdge::Right)]
        .into_iter().filter(|(gap, _)| *gap > 0.0)
        .max_by(|a, b| a.0.total_cmp(&b.0)).map_or(TaskbarEdge::Bottom, |(_, edge)| edge)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{PanelRequest, PanelState, PanelUpdate};

    fn item(text: &str, kind: Option<&str>, command: Option<u32>, children: Option<Vec<ControlItem>>) -> ControlItem {
        ControlItem { key: String::new(), text: text.into(), kind: kind.map(str::to_string), command,
            children, help: None, badge: None, selected: false, disabled: false }
    }

    #[test]
    fn queued_command_survives_an_inserted_section_and_id_renumbering() {
        let controls = |first| vec![item("Power", Some("battery"), None, Some(vec![
            item("Mode", None, None, None), item("", Some("segment"), None, Some(vec![
                item("Saver", None, Some(first), None), item("Maximum", None, Some(first + 1), None)]))]))];
        let mut old = controls(1);
        assign_control_keys(&mut old);
        let queued = command_key(&old, 2).unwrap();
        let mut new = controls(7);
        new[0].children.as_mut().unwrap().insert(0, item("New setting", None, Some(1), None));
        assign_control_keys(&mut new);
        assert_eq!(resolve_command(&new, &queued), Some(8));
        // Never execute the new action that happens to inherit an old numeric id.
        assert_ne!(resolve_command(&new, &queued), Some(2));
        new[0].children.as_mut().unwrap().clear();
        assert_eq!(resolve_command(&new, &queued), None);
    }

    #[test]
    fn duplicate_choices_in_distinct_sections_and_slider_stops_have_distinct_keys() {
        let mut controls = vec![item("HDR", None, None, None), item("", Some("segment"), None,
            Some(vec![item("Off", None, Some(1), None)])), item("Eye comfort", None, None, None),
            item("", Some("segment"), None, Some(vec![item("Off", None, Some(2), None)])),
            item("", Some("slider"), None, Some(vec![item("", None, Some(3), None), item("", None, Some(4), None)]))];
        assign_control_keys(&mut controls);
        let keys: std::collections::HashSet<_> = (1..=4).map(|id| command_key(&controls, id).unwrap()).collect();
        assert_eq!(keys.len(), 4);
    }

    #[test]
    fn stale_render_key_survives_renumbering_but_never_selects_disabled_or_ambiguous_actions() {
        let mut old = vec![item("Audio", None, None, None), item("Check", None, Some(1), None),
            item("Display", None, None, None), item("Check", None, Some(2), None)];
        assign_control_keys(&mut old);
        let captured = command_key(&old, 2).unwrap();
        let mut new = vec![item("New section", None, None, None), item("Check", None, Some(2), None)];
        new.extend(old.clone());
        for item in &mut new[2..] { if let Some(id) = &mut item.command { *id += 10; } }
        assign_control_keys(&mut new);
        assert_eq!(resolve_command(&new, &captured), Some(12));
        new.last_mut().unwrap().disabled = true;
        assert_eq!(resolve_command(&new, &captured), None);
        new.last_mut().unwrap().disabled = false;
        new.push(new.last().unwrap().clone());
        assert_eq!(resolve_command(&new, &captured), None);
        let mut parent = item("Locked", None, None, Some(old));
        parent.disabled = true;
        assert_eq!(resolve_command(&[parent], &captured), None);
    }

    #[test]
    fn indistinguishable_inserted_sibling_is_rejected_instead_of_retargeting() {
        let mut old = vec![item("Run", None, Some(1), None)];
        assign_control_keys(&mut old);
        let captured = old[0].key.clone();
        let mut new = vec![item("Run", None, Some(2), None), item("Run", None, Some(3), None)];
        assign_control_keys(&mut new);
        assert_eq!(resolve_command(&new, &captured), None);
    }

    fn page(key: &str, text: &str, children: Vec<ControlItem>) -> ControlItem {
        let mut page = item(text, None, None, Some(children));
        page.key = key.to_string();
        page
    }

    #[test]
    fn duplicate_page_captions_keep_identity_after_reorder_rename_and_removal() {
        let first = page("device/a", "USB Input Device", vec![item("Restart A", None, Some(1), None)]);
        let second = page("device/b", "USB Input Device", vec![item("Restart B", None, Some(2), None)]);
        let mut items = vec![page("drivers", "Drivers", vec![first, second])];
        let mut path = vec!["drivers".to_string(), "device/b".to_string()];
        retain_page_path(&items, &mut path);
        assert_eq!(path, ["drivers", "device/b"]);
        let children = items[0].children.as_mut().unwrap();
        assert_eq!(find_page(children, &path[1]).unwrap().children.as_ref().unwrap()[0].command, Some(2));

        children.swap(0, 1);
        children[0].text = "Renamed device".to_string();
        assert_eq!(find_page(children, &path[1]).unwrap().text, "Renamed device");
        retain_page_path(&items, &mut path);
        assert_eq!(path, ["drivers", "device/b"]);

        // A click captured by the removed page's old rendering must stop at its real
        // parent, even if an unchanged poll never sends another snapshot to repair it.
        let stale_click_path = path.clone();
        items[0].children.as_mut().unwrap().remove(0);
        items[0].children.as_mut().unwrap().push(page("device/c", "USB Input Device", vec![]));
        path = stale_click_path;
        retain_page_path(&items, &mut path);
        assert_eq!(path, ["drivers"]);
        items.clear();
        retain_page_path(&items, &mut path);
        assert!(path.is_empty());
    }

    #[test]
    fn page_paths_cross_transparent_layouts_but_not_other_named_pages() {
        let nested = page("hours/from", "From", vec![item("23:00", None, None, None)]);
        let row = page("layout/row", "", vec![page("layout/segment", "", vec![nested])]);
        let heading = item("Plugged in", None, None, None);
        let preset = page("preset/ac", "Plugged in", vec![item("Mode", None, None, None)]);
        let items = vec![page("power", "Power", vec![heading, row, preset])];
        let children = items[0].children.as_ref().unwrap();
        assert_eq!(find_page(children, "hours/from").unwrap().text, "From");
        assert_eq!(find_page(children, "preset/ac").unwrap().text, "Plugged in");
        assert!(find_page(&items, "hours/from").is_none());
        let mut path = vec!["power".to_string(), "hours/from".to_string()];
        retain_page_path(&items, &mut path);
        assert_eq!(path, ["power", "hours/from"]);
    }

    #[test]
    fn ambiguous_and_disabled_page_paths_never_choose_the_first_device() {
        let device = page("device/a", "USB Input Device", vec![]);
        let row = page("layout", "", vec![device.clone()]);
        let mut items = vec![page("drivers", "Drivers", vec![device, row])];
        let children = items[0].children.as_mut().unwrap();
        assert!(find_page(children, "device/a").is_none());
        children.remove(0);
        // A layout's own matching key must not hide another match inside that layout.
        children[0].key = "device/a".into();
        assert!(find_page(children, "device/a").is_none());
        children[0].key = "layout".into();
        children[0].disabled = true;
        assert!(find_page(children, "device/a").is_none());
        let mut path = vec!["drivers".to_string(), "device/a".to_string()];
        retain_page_path(&items, &mut path);
        assert_eq!(path, ["drivers"]);
    }

    #[test]
    fn live_preview_only_confirms_the_whitelisted_slider_and_keeps_other_controls() {
        let mut first = item("80", None, Some(1), None);
        first.key = "white/80".into();
        first.selected = true;
        first.badge = Some("80 nits".into());
        let mut second = item("84", None, Some(2), None);
        second.key = "white/84".into();
        second.badge = Some("84 nits".into());
        let mut slider = page("white", "", vec![first, second]);
        slider.kind = Some("slider-live".into());
        let mut button = item("Erase", Some("danger"), Some(3), None);
        button.key = "erase".into();
        let mut items = vec![slider, button];
        let unchanged = items[1].clone();
        assert_eq!(live_slider_owner(&items, 2).as_deref(), Some("white"));
        assert_eq!(live_slider_owner(&items, 3), None);
        assert!(confirm_live_slider(&mut items, "white", 2));
        assert_eq!(items[0].badge.as_deref(), Some("84 nits"));
        assert!(!items[0].children.as_ref().unwrap()[0].selected);
        assert!(items[0].children.as_ref().unwrap()[1].selected);
        assert_eq!(serde_json::to_value(&items[1]).unwrap(), serde_json::to_value(&unchanged).unwrap());
        items[0].disabled = true;
        assert_eq!(live_slider_owner(&items, 2), None);
    }

    #[test]
    fn stale_generation_or_revision_never_matches_an_action_table() {
        let request = PanelRequest { command: 4, generation: Some(7), revision: Some(12), ..Default::default() };
        assert!(request.matches(7, 12));
        assert!(!request.matches(8, 12));
        assert!(!request.matches(7, 13));
        assert!(!PanelRequest { generation: None, ..request.clone() }.matches(7, 12));
        assert!(!PanelRequest { revision: None, ..request.clone() }.matches(7, 12));
        let json = serde_json::to_string(&request).unwrap();
        let parsed: PanelRequest = serde_json::from_str(&json).unwrap();
        assert!(parsed.matches(7, 12));
        let _: PanelUpdate = serde_json::from_str(r#"{"state":null,"telemetry":null}"#).unwrap();
        // Old fixtures remain readable; generation 0 means no versioned host was supplied.
        let old = r#"{"status":"","title":"GrandHonor","subtitle":"","refresh":"","back":"","telemetry":{"modeLabel":"","performanceActive":false,"hunterActive":false,"chargeLabel":"","backlightLabel":"","cpuTemp":null,"batteryTemp":null,"fan1Rpm":null,"fan1Target":null,"fan2Rpm":null,"fan2Target":null,"powerLabel":null},"items":[]}"#;
        let parsed: PanelState = serde_json::from_str(old).unwrap();
        assert_eq!((parsed.generation, parsed.revision), (0, 0));
    }

    #[test]
    fn high_dpi_small_work_area_keeps_every_edge_inside() {
        for scale in [1.0, 1.5, 2.0, 2.5, 3.0] {
            let work = WorkArea { left: 0.0, top: 0.0, right: 1920.0 / scale, bottom: 960.0 / scale };
            for edge in [TaskbarEdge::Left, TaskbarEdge::Top, TaskbarEdge::Right, TaskbarEdge::Bottom] {
                let p = place_at_edge(work, (860.0, 680.0), 12.0, edge, Some((9000.0, -9000.0)));
                assert!(p.x >= work.left && p.y >= work.top);
                assert!(p.x + p.width <= work.right + 0.01 && p.y + p.height <= work.bottom + 0.01);
            }
        }
    }

    #[test]
    fn top_taskbar_on_negative_origin_monitor_positions_notice_at_the_top() {
        let monitor = WorkArea { left: -1920.0, top: -200.0, right: 0.0, bottom: 880.0 };
        let work = WorkArea { top: -152.0, ..monitor };
        let edge = infer_taskbar_edge(monitor, work);
        assert_eq!(edge, TaskbarEdge::Top);
        let p = place_at_edge(work, (264.0, 68.0), 16.0, edge, None);
        assert_eq!(p.y, -136.0);
        assert_eq!(p.x + p.width / 2.0, -960.0);
    }
}
