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

    #[test]
    fn stale_generation_or_revision_never_matches_an_action_table() {
        let request = PanelRequest { command: 4, generation: Some(7), revision: Some(12), telemetry: false };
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
