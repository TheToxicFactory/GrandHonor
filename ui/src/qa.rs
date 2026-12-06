//! Opt-in geometry for the synthetic native interaction test. The normal host/pipe
//! process cannot enable it, and resource samples leave it disabled.
use gpui::{Bounds, Pixels, Window};
use serde::Serialize;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::OnceLock;

fn output() -> Option<&'static PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        if std::env::args_os().any(|arg| arg == "--pipe") { return None; }
        std::env::var_os("GRANDHONOR_UI_LAYOUT").filter(|value| !value.is_empty()).map(PathBuf::from)
    }).as_ref()
}

pub fn enabled() -> bool { output().is_some() }

#[derive(Default, Serialize)]
struct Frame {
    fixture: bool,
    serial: u64,
    path: Vec<String>,
    busy: bool,
    dragging: bool,
    controls: Vec<Control>,
}

#[derive(Serialize)]
struct Control { id: String, x: f32, y: f32, width: f32, height: f32, scale: f32 }

thread_local! { static FRAME: RefCell<Frame> = RefCell::new(Frame::default()); }

pub fn begin(path: &[String], busy: bool, dragging: bool) {
    if !enabled() { return; }
    FRAME.with_borrow_mut(|frame| {
        frame.fixture = true;
        frame.serial += 1;
        frame.path = path.to_vec();
        frame.busy = busy;
        frame.dragging = dragging;
        frame.controls.clear();
    });
}

pub fn control(id: String, bounds: Bounds<Pixels>, window: &Window) {
    if !enabled() { return; }
    let mask = window.content_mask().bounds;
    let x = f32::from(bounds.origin.x).max(f32::from(mask.origin.x));
    let y = f32::from(bounds.origin.y).max(f32::from(mask.origin.y));
    let right = f32::from(bounds.origin.x + bounds.size.width).min(f32::from(mask.origin.x + mask.size.width));
    let bottom = f32::from(bounds.origin.y + bounds.size.height).min(f32::from(mask.origin.y + mask.size.height));
    if right <= x || bottom <= y { return; }
    FRAME.with_borrow_mut(|frame| frame.controls.push(Control {
        id, x, y, width: right - x, height: bottom - y, scale: window.scale_factor(),
    }));
}

pub fn finish() {
    let Some(path) = output() else { return };
    FRAME.with_borrow(|frame| {
        if let Ok(bytes) = serde_json::to_vec(frame) {
            let temporary = path.with_extension("tmp");
            if std::fs::write(&temporary, bytes).is_ok() { let _ = std::fs::rename(temporary, path); }
        }
    });
}
