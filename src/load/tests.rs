use super::*;
use crate::state::Status;

fn session(id: &str, pid: u32, last_event_at: u64) -> SessionState {
    SessionState {
        version: 1,
        session_id: id.into(),
        agent: AgentId::Claude,
        repo_name: "alpha".into(),
        repo_root: Some("/r/alpha".into()),
        branch: None,
        bundle_id: None,
        cwd: "/r/alpha".into(),
        status: Status::Idle,
        status_since: 0,
        task_started_at: None,
        last_event_at,
        waiting: None,
        pid: Some(pid),
        window: None,
        background: false,
    }
}

fn p(pid: u32, ppid: u32, mem_mb: u64, cpu_ms: u64) -> ProcSample {
    ProcSample { pid, ppid, start: pid as u64, cpu_ns: cpu_ms * 1_000_000, mem: mem_mb * MB }
}

fn run(s: &mut Sampler, procs: &[ProcSample], states: &[SessionState], at: Instant) {
    s.sample(procs, states, at, |_| Origin::Unknown, |pid| format!("p{pid}"));
}

#[test]
fn a_session_sums_its_whole_tree() {
    let mut s = Sampler::default();
    let states = [session("aaa", 10, 1)];
    run(&mut s, &[p(10, 1, 300, 0), p(11, 10, 1, 0), p(12, 11, 700, 0), p(20, 1, 9000, 0)], &states, Instant::now());
    assert_eq!(s.loads().sessions["aaa"], Load { mem: 1001 * MB, cpu_pct: None });
    assert_eq!(s.loads().top_mem[0].name, "p20");
    assert_eq!(s.loads().top_mem[0].owner, None);
    assert_eq!(s.loads().top_mem[1].owner.as_deref(), Some("aaa"));
    assert!(s.loads().top_cpu.is_empty(), "no rate from one sample");
}

#[test]
fn nested_session_owns_its_own_subtree() {
    let mut s = Sampler::default();
    let states = [session("outer", 10, 1), session("inner", 12, 2)];
    run(&mut s, &[p(10, 1, 100, 0), p(12, 10, 200, 0), p(13, 12, 50, 0)], &states, Instant::now());
    assert_eq!(s.loads().sessions["outer"].mem, 100 * MB);
    assert_eq!(s.loads().sessions["inner"].mem, 250 * MB);
}

#[test]
fn cpu_is_the_rate_between_samples_and_counts_new_processes() {
    let mut s = Sampler::default();
    let states = [session("aaa", 10, 1)];
    let t0 = Instant::now();
    run(&mut s, &[p(10, 1, 1, 60_000)], &states, t0);
    run(&mut s, &[p(10, 1, 1, 61_000), p(11, 10, 1, 4_000)], &states, t0 + Duration::from_secs(2));
    let cpu = s.loads().sessions["aaa"].cpu_pct.unwrap();
    assert!((cpu - 250.0).abs() < 0.01, "{cpu}");
    assert_eq!(s.loads().top_cpu[0].name, "p11");
}

#[test]
fn a_detached_process_keeps_the_owner_it_was_seen_with() {
    let mut s = Sampler::default();
    let states = [session("aaa", 10, 1)];
    let t0 = Instant::now();
    run(&mut s, &[p(10, 1, 100, 0), p(11, 10, 1, 0), p(12, 11, 700, 0)], &states, t0);
    // The shell in between exits: reparented to launchd, or a dangling ppid.
    for ppid in [1, 11] {
        run(&mut s, &[p(10, 1, 100, 0), p(12, ppid, 700, 0)], &states, t0 + Duration::from_secs(10));
        assert_eq!(s.loads().sessions["aaa"].mem, 800 * MB);
    }
}

#[test]
fn a_process_detached_before_we_started_is_found_by_its_environment() {
    let mut s = Sampler::default();
    let states = [session("aaa", 10, 1)];
    let env = |pid| if pid == 12 { Origin::Session("aaa".into()) } else { Origin::Unknown };
    s.sample(&[p(10, 1, 100, 0), p(12, 1, 700, 0), p(13, 12, 5, 0)], &states, Instant::now(), env, |_| String::new());
    assert_eq!(s.loads().sessions["aaa"].mem, 805 * MB, "its children come along");
}

#[test]
fn an_app_launched_by_a_session_is_not_charged_to_it() {
    let mut s = Sampler::default();
    let states = [session("aaa", 10, 1)];
    let origin = |pid| match pid {
        20 => Origin::App,
        // Inherited from the app that a session launched, or set by a command
        // that a session left running inside the app.
        22 => Origin::Session("aaa".into()),
        _ => Origin::Unknown,
    };
    let t0 = Instant::now();
    let name = |_| String::new();
    // Seen under the session at first, then on its own.
    s.sample(&[p(10, 1, 100, 0), p(20, 10, 1800, 0)], &states, t0, origin, name);
    let later = [p(10, 1, 100, 0), p(20, 1, 1800, 0), p(21, 20, 50, 0), p(22, 20, 7, 0)];
    s.sample(&later, &states, t0 + Duration::from_secs(10), origin, name);
    assert_eq!(s.loads().sessions["aaa"].mem, 107 * MB);
}

#[test]
fn a_reused_pid_inherits_nothing() {
    let mut s = Sampler::default();
    let states = [session("aaa", 10, 1)];
    let t0 = Instant::now();
    run(&mut s, &[p(10, 1, 100, 0), p(12, 10, 700, 0)], &states, t0);
    let reused = ProcSample { start: 999, ..p(12, 1, 700, 0) };
    run(&mut s, &[p(10, 1, 100, 0), reused], &states, t0 + Duration::from_secs(10));
    assert_eq!(s.loads().sessions["aaa"].mem, 100 * MB);
    // A child older than the process now holding its parent's pid.
    let newer_parent = ProcSample { start: 500, ..p(10, 1, 100, 0) };
    let mut s = Sampler::default();
    run(&mut s, &[newer_parent, p(12, 10, 700, 0)], &states, t0);
    assert_eq!(s.loads().sessions["aaa"].mem, 100 * MB);
}

#[test]
fn the_newest_session_wins_a_shared_pid() {
    let mut s = Sampler::default();
    run(&mut s, &[p(10, 1, 100, 0)], &[session("new", 10, 9), session("old", 10, 1)], Instant::now());
    assert!(s.loads().sessions.contains_key("new") && !s.loads().sessions.contains_key("old"));
}

#[test]
fn wording() {
    let states = [session("aaaaaaaa", 10, 1)];
    let load = Load { mem: 1843 * MB, cpu_pct: Some(34.6) };
    let line = |owner: Option<&str>| {
        top_line(&TopProc { name: "node vite.js".into(), load, owner: owner.map(Into::into) }, &states)
    };
    assert_eq!(line(Some("aaaaaaaa")), "node vite.js \u{B7} 1.8 GB \u{B7} 35% \u{B7} alpha aaaaaa");
    assert_eq!(line(Some("bbbbbbbb")), "node vite.js \u{B7} 1.8 GB \u{B7} 35% \u{B7} ended session bbbbbb");
    assert_eq!(line(None), "node vite.js \u{B7} 1.8 GB \u{B7} 35%");
    assert_eq!(shorten(&"x".repeat(50)).chars().count(), MAX_NAME_CHARS);
}

#[test]
fn only_heavy_sessions_are_marked() {
    let label = |mem_mb: u64, cpu: f64| {
        let s = session("aaa", 10, 1);
        let mut row = crate::bar::build_row(&s, "/r/alpha", 0);
        let load = Load { mem: mem_mb * MB, cpu_pct: Some(cpu) };
        Loads { sessions: [("aaa".to_string(), load)].into(), ..Default::default() }.decorate(&mut row);
        row.label
    };
    assert!(label(767, 4.0).ends_with("767 MB"), "idle CPU is left out");
    assert!(label(767, 34.0).ends_with("767 MB \u{B7} 34%"));
    assert!(label(1536, 4.0).ends_with('\u{FE0E}'));
    assert!(label(100, 200.0).ends_with('\u{FE0E}'));
}

/// Against the real OS: a busy child of this test process must show up under
/// it, with memory and a plausible CPU rate.
#[test]
fn the_platform_reports_this_process() {
    let me = std::process::id();
    let find = || procload::list().into_iter().find(|p| p.pid == me).expect("own process listed");
    let before = find();
    assert_eq!(Some(before.ppid), proc::parent_pid(me));
    assert!(before.mem > 100 * 1024 && before.mem < 4096 * MB, "{}", before.mem);
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(300) {
        std::hint::black_box(0);
    }
    let after = find();
    assert_eq!(before.start, after.start);
    // Other test threads add to it and a busy machine takes away: wide bounds
    // that still catch a wrong time unit.
    let used_ms = (after.cpu_ns - before.cpu_ns) / 1_000_000;
    assert!((20..20_000).contains(&used_ms), "{used_ms} ms");
}

/// Live dump for a manual look:
/// `cargo test live_dump -- --ignored --nocapture`
#[test]
#[ignore = "prints this machine's processes"]
fn live_dump() {
    let states: Vec<_> = crate::state::load_all().into_iter().filter(|s| s.pid.is_some_and(proc::pid_alive)).collect();
    let mut s = Sampler::default();
    for _ in 0..2 {
        let t = Instant::now();
        s.tick(&states);
        println!("sample took {:?}", t.elapsed());
        std::thread::sleep(FIRST_INTERVAL);
    }
    let env = crate::bar::menu::Env { launch_at_login: false };
    for item in crate::bar::menu::build(states, crate::state::now_epoch(), &env, s.loads()).items {
        use crate::bar::menu::Item;
        match item {
            Item::Header(t) => println!("[{t}]"),
            Item::Text(t) => println!("  {t}"),
            Item::Session(s) => println!("  * {}", s.row.label),
            Item::Submenu { title, items } if title == "Top processes" => {
                println!("[{title} >]");
                items.iter().for_each(|i| if let Item::Text(t) | Item::Header(t) = i { println!("    {t}") });
            }
            _ => {}
        }
    }
}
