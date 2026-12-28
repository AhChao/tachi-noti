//! Per-process CPU / memory counters via libproc, and the few facts we need
//! from a process's arguments and environment via sysctl. No subprocesses.

use crate::load::{ProcSample, SESSION_ENV};

/// Every process we may inspect (our own user's); others are skipped.
pub fn list() -> Vec<ProcSample> {
    all_pids().into_iter().filter_map(sample).collect()
}

fn all_pids() -> Vec<libc::pid_t> {
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    // Headroom for processes started between the two calls.
    let mut pids = vec![0 as libc::pid_t; count as usize + 64];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr() as *mut libc::c_void, bytes) };
    pids.truncate(n.max(0) as usize);
    pids.retain(|p| *p > 0);
    pids
}

fn sample(pid: libc::pid_t) -> Option<ProcSample> {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t)
    };
    if rc != 0 {
        return None;
    }
    Some(ProcSample {
        pid: pid as u32,
        // launchd (pid 1) is not ours to query, so its children end the walk.
        ppid: super::proc::parent_pid(pid as u32)?,
        start: info.ri_proc_start_abstime,
        cpu_ns: ticks_to_ns(info.ri_user_time + info.ri_system_time),
        mem: info.ri_phys_footprint,
    })
}

/// The kernel counts in Mach ticks: 1 ns on Intel, 125/3 ns on Apple silicon.
#[allow(deprecated)] // libc points to the mach2 crate; one call is not worth a dependency
fn ticks_to_ns(ticks: u64) -> u64 {
    static TIMEBASE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    let (numer, denom) = *TIMEBASE.get_or_init(|| {
        let mut tb = libc::mach_timebase_info { numer: 0, denom: 0 };
        unsafe { libc::mach_timebase_info(&mut tb) };
        if tb.denom == 0 { (1, 1) } else { (tb.numer, tb.denom) }
    });
    (ticks as u128 * numer as u128 / denom as u128) as u64
}

/// Session id in the process's environment. The OS hides the environment of
/// its own protected binaries (such as /bin/zsh), which then reads as None.
pub fn env_session_id(pid: u32) -> Option<String> {
    let raw = raw_args(pid)?;
    parse(&raw)?.1
}

/// An app installed for the whole machine. Browsers that test tools download
/// live elsewhere and stay with the session that runs them.
pub fn is_shared_app(exe: &std::path::Path) -> bool {
    ["/Applications", "/System/Applications"].iter().any(|dir| exe.starts_with(dir))
}

/// File name of the script an interpreter runs (`node …/vite.js` → `vite.js`).
pub fn script_name(pid: u32) -> Option<String> {
    let raw = raw_args(pid)?;
    parse(&raw)?.0
}

fn raw_args(pid: u32) -> Option<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut len: libc::size_t = 0;
    let mut call = |buf: *mut libc::c_void, len: &mut libc::size_t| unsafe {
        libc::sysctl(mib.as_mut_ptr(), mib.len() as libc::c_uint, buf, len, std::ptr::null_mut(), 0)
    };
    if call(std::ptr::null_mut(), &mut len) != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    if call(buf.as_mut_ptr() as *mut libc::c_void, &mut len) != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

/// Layout: argc (i32), executable path, NUL padding, argv[argc], environment,
/// all NUL-terminated. Only the two facts we show ever leave this function.
fn parse(raw: &[u8]) -> Option<(Option<String>, Option<String>)> {
    let argc = i32::from_ne_bytes(raw.get(..4)?.try_into().ok()?).max(0) as usize;
    let rest = &raw[4..];
    let path_end = rest.iter().position(|b| *b == 0)?;
    let args_at = path_end + rest[path_end..].iter().position(|b| *b != 0)?;
    let mut strings = rest[args_at..].split(|b| *b == 0);

    let argv: Vec<&[u8]> = strings.by_ref().take(argc).collect();
    let script = argv
        .iter()
        .skip(1)
        .find(|a| !a.is_empty() && !a.starts_with(b"-"))
        .map(|a| crate::platform::path_basename(&String::from_utf8_lossy(a)).to_string());

    let session = strings
        .take_while(|s| !s.is_empty())
        .find_map(|s| s.strip_prefix(SESSION_ENV.as_bytes())?.strip_prefix(b"="))
        .map(|v| String::from_utf8_lossy(v).into_owned())
        .filter(|v| !v.is_empty());
    Some((script, session))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(argc: i32, body: &[u8]) -> Vec<u8> {
        [&argc.to_ne_bytes()[..], body].concat()
    }

    #[test]
    fn parses_script_and_session_id() {
        let r = raw(3, b"/bin/node\0\0\0\0node\0--flag\0/r/bin/vite.js\0A=1\0CLAUDE_CODE_SESSION_ID=abc\0Z=2\0");
        assert_eq!(parse(&r), Some((Some("vite.js".into()), Some("abc".into()))));
    }

    #[test]
    fn an_argument_is_not_mistaken_for_the_environment() {
        let r = raw(2, b"/bin/x\0\0x\0CLAUDE_CODE_SESSION_ID=fake\0PATH=/bin\0");
        assert_eq!(parse(&r).unwrap().1, None);
    }

    #[test]
    fn truncated_data_is_rejected_or_empty() {
        assert_eq!(parse(b"ab"), None);
        assert_eq!(parse(&raw(1, b"/bin/x")), None);
        assert_eq!(parse(&raw(5, b"/bin/x\0x\0")), Some((None, None)));
    }

    #[test]
    fn reads_the_session_id_of_a_real_child() {
        // This test binary re-run as a child that lists tests and exits would
        // race; `sleep` is SIP-protected. So copy it out of the protected path.
        let dir = std::env::temp_dir().join(format!("tachi-noti-procload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("napper");
        std::fs::copy("/bin/sleep", &exe).unwrap();
        let mut child = std::process::Command::new(&exe).arg("30").env(SESSION_ENV, "sess-1").spawn().unwrap();
        let got = env_session_id(child.id());
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::remove_dir(&dir);
        assert_eq!(got.as_deref(), Some("sess-1"));
    }
}
