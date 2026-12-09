//! Keeps the always-running host as small as possible.
//!
//! - `enter_efficiency_mode` asks Windows for EcoQoS: the scheduler prefers efficient cores and
//!   low clocks for this process. Task Manager shows it as "Efficiency mode". Event handling
//!   (Fn keys, touchpad, power events) still runs immediately; it is only scheduled economically.
//!   It is lifted while the panel is open, and never passed on to the panel: a person is waiting.
//! - `ensure_normal_priority` undoes the below-normal class of a scheduled-task start (task
//!   priority 7, the default), which the panel would inherit and open tens of seconds late.
//! - `trim_working_set` returns pages that are not in use to Windows. It is called once the host
//!   has started and every time the panel closes, so idle RAM stays at the minimum.

use std::ffi::c_void;

const PROCESS_POWER_THROTTLING: i32 = 4; // ProcessPowerThrottling
const PROCESS_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;

#[repr(C)]
struct PowerThrottlingState {
    version: u32,
    control_mask: u32,
    state_mask: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn SetProcessInformation(
        process: *mut c_void,
        class: i32,
        info: *const c_void,
        size: u32,
    ) -> i32;
    fn GetPriorityClass(process: *mut c_void) -> u32;
    fn SetPriorityClass(process: *mut c_void, class: u32) -> i32;
    fn K32EmptyWorkingSet(process: *mut c_void) -> i32;
}

pub fn enter_efficiency_mode() {
    set_throttling(unsafe { GetCurrentProcess() }, true);
}

pub fn leave_efficiency_mode() {
    set_throttling(unsafe { GetCurrentProcess() }, false);
}

/// Full speed for a process somebody is waiting for; `process` needs set-information access.
pub fn full_speed(process: *mut c_void) {
    set_throttling(process, false);
}

pub fn ensure_normal_priority() {
    const NORMAL_PRIORITY_CLASS: u32 = 0x20;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
    const IDLE_PRIORITY_CLASS: u32 = 0x40;
    unsafe {
        if [BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS].contains(&GetPriorityClass(GetCurrentProcess())) {
            let _ = SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS);
        }
    }
}

fn set_throttling(process: *mut c_void, throttled: bool) {
    let state = PowerThrottlingState {
        version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        control_mask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        state_mask: if throttled { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    };
    unsafe {
        let _ = SetProcessInformation(
            process,
            PROCESS_POWER_THROTTLING,
            &state as *const _ as *const c_void,
            size_of::<PowerThrottlingState>() as u32,
        );
    }
}

pub fn trim_working_set() {
    unsafe {
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}
