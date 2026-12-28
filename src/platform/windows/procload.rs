//! Per-process CPU / memory counters on Windows. Limited-query rights are
//! enough for our own user's processes; the rest are skipped.

use super::proc::{open_limited, parent_map};
use crate::load::ProcSample;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetProcessTimes;

pub fn list() -> Vec<ProcSample> {
    parent_map().into_iter().filter_map(|(pid, ppid)| sample(pid, ppid)).collect()
}

fn sample(pid: u32, ppid: u32) -> Option<ProcSample> {
    let h = open_limited(pid)?;
    let (mut created, mut exited, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: the handle is open for the whole call and all four are valid out-pointers.
    unsafe { GetProcessTimes(h.0, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;

    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let mut mem = PROCESS_MEMORY_COUNTERS_EX { cb: size, ..Default::default() };
    // SAFETY: the EX struct extends PROCESS_MEMORY_COUNTERS; `size` tells the
    // call which of the two it is filling.
    unsafe { GetProcessMemoryInfo(h.0, &mut mem as *mut _ as *mut PROCESS_MEMORY_COUNTERS, size) }.ok()?;

    Some(ProcSample {
        pid,
        ppid,
        start: ticks(created),
        cpu_ns: (ticks(kernel) + ticks(user)) * 100,
        mem: mem.PrivateUsage as u64,
    })
}

/// FILETIME as a count of 100 ns units.
fn ticks(t: FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}

/// Windows has no supported API for another process's environment; detached
/// processes are recognised by the owner seen in an earlier sample instead.
pub fn env_session_id(_pid: u32) -> Option<String> {
    None
}

/// Install folders say nothing here (node.exe sits in Program Files too), so
/// only the IDEs we already know count.
pub fn is_shared_app(exe: &std::path::Path) -> bool {
    super::host::window_per_folder(&exe.to_string_lossy())
}

/// Nor for its command line, so interpreters show as just `node`.
pub fn script_name(_pid: u32) -> Option<String> {
    None
}
