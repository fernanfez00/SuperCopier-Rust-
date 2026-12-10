//! CPU y memoria del propio proceso (para la barra de estado).

use std::time::Instant;

#[derive(Default)]
pub struct SysInfo {
    last: Option<(Instant, f64)>,
    pub cpu_percent: f32,
    pub ram_bytes: u64,
}

impl SysInfo {
    /// Toma una muestra (llamar como mucho una vez por segundo).
    pub fn sample(&mut self) {
        let Some((cpu_secs, ram)) = imp::read() else {
            return;
        };
        self.ram_bytes = ram;
        let now = Instant::now();
        if let Some((t0, c0)) = self.last {
            let dt = now.duration_since(t0).as_secs_f64();
            if dt > 0.2 {
                let cores = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(1) as f64;
                self.cpu_percent =
                    (((cpu_secs - c0) / dt / cores) * 100.0).clamp(0.0, 100.0) as f32;
                self.last = Some((now, cpu_secs));
            }
        } else {
            self.last = Some((now, cpu_secs));
        }
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    fn secs(f: &FILETIME) -> f64 {
        ((u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)) as f64 / 10_000_000.0
    }

    /// (segundos de CPU acumulados, memoria residente en bytes)
    pub fn read() -> Option<(f64, u64)> {
        // SAFETY: estructuras locales inicializadas; el pseudo-handle del proceso siempre es válido.
        unsafe {
            let h = GetCurrentProcess();
            let zero = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
            if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) == 0 {
                return None;
            }
            let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            if GetProcessMemoryInfo(h, &mut m, m.cb) == 0 {
                return None;
            }
            Some((secs(&k) + secs(&u), m.WorkingSetSize as u64))
        }
    }
}

#[cfg(all(not(windows), target_os = "linux"))]
mod imp {
    pub fn read() -> Option<(f64, u64)> {
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        // los campos tras el nombre (entre paréntesis): utime = 14, stime = 15 (1-based)
        let rest = stat.rsplit_once(')')?.1;
        let f: Vec<&str> = rest.split_whitespace().collect();
        let ticks: f64 = f.get(11)?.parse::<f64>().ok()? + f.get(12)?.parse::<f64>().ok()?;
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        Some((ticks / 100.0, pages * 4096))
    }
}

#[cfg(all(not(windows), not(target_os = "linux")))]
mod imp {
    pub fn read() -> Option<(f64, u64)> {
        None
    }
}
