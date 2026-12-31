//! Zero-overhead startup phase profiler shared by ConiLibrary and ConiReader.
//!
//! The profiler is disabled by default in release builds and enabled in debug
//! builds, via `VPLIB_PROFILE_STARTUP=1`, or via the `--profile-startup` CLI
//! flag. Disabled probes only perform a single relaxed atomic load.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Startup milestone identifiers (see `docs/v2.1/TECH_SPEC.md` §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StartupPhase {
    /// `T0`: process entry.
    T0,
    /// `T1`: OS window created and ready.
    T1,
    /// `T2`: first valid frame presented (CPU first frame or 3D skeleton).
    T2,
    /// `T3`: background wgpu pipeline ready and hot-swap completed.
    T3,
    /// `T_IPC_ACTIVATE`: `ActivateBook` sent -> reader window visible + first frame.
    IpcActivate,
}

impl StartupPhase {
    pub const ALL: [StartupPhase; 5] = [
        StartupPhase::T0,
        StartupPhase::T1,
        StartupPhase::T2,
        StartupPhase::T3,
        StartupPhase::IpcActivate,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::T0 => "T0",
            Self::T1 => "T1",
            Self::T2 => "T2",
            Self::T3 => "T3",
            Self::IpcActivate => "T_IPC_ACTIVATE",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::T0 => 0,
            Self::T1 => 1,
            Self::T2 => 2,
            Self::T3 => 3,
            Self::IpcActivate => 4,
        }
    }
}

/// Recorded timestamps and derived durations for one process run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartupReport {
    pub t0_ms: Option<u128>,
    pub t1_ms: Option<u128>,
    pub t2_ms: Option<u128>,
    pub t3_ms: Option<u128>,
    pub ipc_activate_ms: Option<u128>,
    /// `T0 -> T1`.
    pub window_ready_ms: Option<u128>,
    /// `T1 -> T2`.
    pub first_frame_ms: Option<u128>,
    /// `T0 -> T2` (total cold start).
    pub cold_start_ms: Option<u128>,
    /// `T2 -> T3` (async GPU hot swap).
    pub gpu_swap_ms: Option<u128>,
}

impl StartupReport {
    /// Multi-line human-readable report printed when profiling is enabled.
    pub fn format_lines(&self) -> Vec<String> {
        let fmt = |value: Option<u128>| value.map(|v| format!("{v}ms")).unwrap_or_else(|| "n/a".to_owned());
        vec![
            format!(
                "[StartupProfiler] T0->T1={} T1->T2={} T2->T3={}",
                fmt(self.window_ready_ms),
                fmt(self.first_frame_ms),
                fmt(self.gpu_swap_ms),
            ),
            format!(
                "[StartupProfiler] T0->T2={} T0={} T1={} T2={} T3={} T_IPC_ACTIVATE={}",
                fmt(self.cold_start_ms),
                fmt(self.t0_ms),
                fmt(self.t1_ms),
                fmt(self.t2_ms),
                fmt(self.t3_ms),
                fmt(self.ipc_activate_ms),
            ),
        ]
    }
}

/// Probe storing monotonic timestamps for the startup milestones.
#[derive(Debug, Clone)]
pub struct StartupProfiler {
    enabled: bool,
    origin: Instant,
    marks: [Option<Instant>; 5],
}

impl StartupProfiler {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            origin: Instant::now(),
            marks: [None; 5],
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Records a phase timestamp. The first mark for a phase wins except for
    /// `IpcActivate`, which always keeps the most recent activation latency.
    pub fn mark(&mut self, phase: StartupPhase) -> Option<Duration> {
        if !self.enabled {
            return None;
        }
        self.mark_at(phase, Instant::now())
    }

    /// Records a phase at an explicit instant (useful when `T0` is captured
    /// before the profiler itself is constructed, and for deterministic tests).
    pub fn mark_at(&mut self, phase: StartupPhase, at: Instant) -> Option<Duration> {
        if !self.enabled {
            return None;
        }
        let index = phase.index();
        if phase == StartupPhase::IpcActivate || self.marks[index].is_none() {
            self.marks[index] = Some(at);
        }
        Some(at.saturating_duration_since(self.origin))
    }

    /// Duration between two phases using their recorded timestamps.
    pub fn elapsed_between(&self, start: StartupPhase, end: StartupPhase) -> Option<Duration> {
        let start = self.marks[start.index()]?;
        let end = self.marks[end.index()]?;
        Some(end.saturating_duration_since(start))
    }

    pub fn elapsed_since(&self, phase: StartupPhase) -> Option<Duration> {
        let at = self.marks[phase.index()]?;
        Some(Instant::now().saturating_duration_since(at))
    }

    pub fn timestamp_ms(&self, phase: StartupPhase) -> Option<u128> {
        let at = self.marks[phase.index()]?;
        Some(at.saturating_duration_since(self.origin).as_millis())
    }

    fn duration_ms(&self, start: StartupPhase, end: StartupPhase) -> Option<u128> {
        self.elapsed_between(start, end).map(|d| d.as_millis())
    }

    pub fn report(&self) -> StartupReport {
        StartupReport {
            t0_ms: self.timestamp_ms(StartupPhase::T0),
            t1_ms: self.timestamp_ms(StartupPhase::T1),
            t2_ms: self.timestamp_ms(StartupPhase::T2),
            t3_ms: self.timestamp_ms(StartupPhase::T3),
            ipc_activate_ms: self.timestamp_ms(StartupPhase::IpcActivate),
            window_ready_ms: self.duration_ms(StartupPhase::T0, StartupPhase::T1),
            first_frame_ms: self.duration_ms(StartupPhase::T1, StartupPhase::T2),
            cold_start_ms: self.duration_ms(StartupPhase::T0, StartupPhase::T2),
            gpu_swap_ms: self.duration_ms(StartupPhase::T2, StartupPhase::T3),
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static GLOBAL: OnceLock<Mutex<StartupProfiler>> = OnceLock::new();

fn global() -> &'static Mutex<StartupProfiler> {
    GLOBAL.get_or_init(|| Mutex::new(StartupProfiler::new(ENABLED.load(Ordering::Relaxed))))
}

/// Returns true when `--profile-startup` is present in the given arguments.
pub fn args_request_profile<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .any(|arg| arg.as_ref().trim() == "--profile-startup")
}

/// Returns true when `VPLIB_PROFILE_STARTUP` asks for profiling (`1`, `true`, `on`).
pub fn env_requests_profile() -> bool {
    std::env::var("VPLIB_PROFILE_STARTUP")
        .map(|value| {
            let value = value.trim().to_ascii_lowercase();
            matches!(value.as_str(), "1" | "true" | "yes" | "on")
        })
        .unwrap_or(false)
}

/// Enables/disables the global probe and resets recorded timestamps.
pub fn init(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
    if let Ok(mut profiler) = global().lock() {
        *profiler = StartupProfiler::new(enabled);
    }
}

/// Initializes the global probe from `cfg!(debug_assertions)`, the
/// `VPLIB_PROFILE_STARTUP` environment variable and process arguments.
/// Returns whether profiling is enabled.
pub fn init_from_env_and_args() -> bool {
    let enabled = cfg!(debug_assertions) || env_requests_profile() || args_request_profile(std::env::args());
    init(enabled);
    enabled
}

/// Initializes the global probe for a host whose argument list has already
/// been normalized (for example `main(args)` without argv[0]).
pub fn init_for_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let enabled = cfg!(debug_assertions) || env_requests_profile() || args_request_profile(args);
    init(enabled);
    enabled
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Records a phase on the global profiler. A no-op with a single atomic load
/// when profiling is disabled.
pub fn mark(phase: StartupPhase) -> Option<Duration> {
    if !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    global().lock().ok().and_then(|mut profiler| profiler.mark(phase))
}

/// Records phase `T0` anchored to the given instant (process start).
pub fn mark_t0(at: Instant) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(mut profiler) = global().lock() {
        if !profiler.is_enabled() {
            *profiler = StartupProfiler::new(true);
        }
        profiler.mark_at(StartupPhase::T0, at);
    }
}

/// Captures the current global report. Returns `None` when disabled.
pub fn report() -> Option<StartupReport> {
    if !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    let profiler = global().lock().ok()?;
    if !profiler.is_enabled() {
        return None;
    }
    Some(profiler.report())
}

/// Prints the global report through `eprintln!` when profiling is enabled.
pub fn print_report() {
    if let Some(report) = report() {
        for line in report.format_lines() {
            eprintln!("{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_profiler_has_zero_overhead_noop_semantics() {
        let mut profiler = StartupProfiler::new(false);
        assert!(!profiler.is_enabled());
        assert!(profiler.mark(StartupPhase::T0).is_none());
        assert!(profiler.elapsed_between(StartupPhase::T0, StartupPhase::T1).is_none());
        let report = profiler.report();
        assert_eq!(report, StartupReport::default());
    }

    #[test]
    fn multi_phase_differences_are_accurate() {
        let base = Instant::now();
        let mut profiler = StartupProfiler::new(true);
        profiler.origin = base;
        profiler.mark_at(StartupPhase::T0, base);
        profiler.mark_at(StartupPhase::T1, base + Duration::from_millis(12));
        profiler.mark_at(StartupPhase::T2, base + Duration::from_millis(27));
        profiler.mark_at(StartupPhase::T3, base + Duration::from_millis(200));
        profiler.mark_at(StartupPhase::IpcActivate, base + Duration::from_millis(42));

        assert_eq!(
            profiler.elapsed_between(StartupPhase::T0, StartupPhase::T1),
            Some(Duration::from_millis(12))
        );
        assert_eq!(
            profiler.elapsed_between(StartupPhase::T1, StartupPhase::T2),
            Some(Duration::from_millis(15))
        );
        let report = profiler.report();
        assert_eq!(report.t0_ms, Some(0));
        assert_eq!(report.t1_ms, Some(12));
        assert_eq!(report.t2_ms, Some(27));
        assert_eq!(report.t3_ms, Some(200));
        assert_eq!(report.ipc_activate_ms, Some(42));
        assert_eq!(report.window_ready_ms, Some(12));
        assert_eq!(report.first_frame_ms, Some(15));
        assert_eq!(report.cold_start_ms, Some(27));
        assert_eq!(report.gpu_swap_ms, Some(173));
        let lines = report.format_lines();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("T0->"));
        assert!(lines[1].contains("T0->T2=27ms"));
    }

    #[test]
    fn first_mark_wins_but_ipc_activation_tracks_latest() {
        let base = Instant::now();
        let mut profiler = StartupProfiler::new(true);
        profiler.origin = base;
        profiler.mark_at(StartupPhase::T1, base);
        profiler.mark_at(StartupPhase::T1, base + Duration::from_millis(99));
        assert_eq!(profiler.timestamp_ms(StartupPhase::T1), Some(0));

        profiler.mark_at(StartupPhase::IpcActivate, base + Duration::from_millis(10));
        profiler.mark_at(StartupPhase::IpcActivate, base + Duration::from_millis(33));
        assert_eq!(profiler.timestamp_ms(StartupPhase::IpcActivate), Some(33));
    }

    #[test]
    fn env_and_cli_enablement_detection() {
        assert!(args_request_profile(["--prewarm", "--profile-startup"]));
        assert!(!args_request_profile(["--prewarm", "--profile-startup=0"]));
        assert_eq!(StartupPhase::IpcActivate.label(), "T_IPC_ACTIVATE");
    }
}
