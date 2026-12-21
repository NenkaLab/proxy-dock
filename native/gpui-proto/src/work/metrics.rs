//! Process cost: memory (working set, private bytes) and the time since start.

use std::{sync::OnceLock, time::Instant};

static START: OnceLock<Instant> = OnceLock::new();

/// Call first thing in `main`.
pub fn mark_start() {
    START.get_or_init(Instant::now);
}

pub fn since_start_ms() -> f64 {
    START.get().map(|s| s.elapsed().as_secs_f64() * 1000.0).unwrap_or(0.0)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Memory {
    pub working_set_mb: f64,
    pub private_mb: f64,
}

#[cfg(windows)]
pub fn memory() -> Memory {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX},
        Threading::GetCurrentProcess,
    };
    let mut pmc: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the pseudo handle of this process and a correctly sized struct
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            pmc.cb,
        )
    };
    if ok == 0 {
        return Memory::default();
    }
    let mb = |b: usize| b as f64 / (1024.0 * 1024.0);
    Memory { working_set_mb: mb(pmc.WorkingSetSize), private_mb: mb(pmc.PrivateUsage) }
}

#[cfg(not(windows))]
pub fn memory() -> Memory {
    Memory::default()
}
