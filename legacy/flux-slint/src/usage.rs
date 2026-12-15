//! Flux'ın kendi kaynak kullanımı: ana süreç + tüm alt süreçleri (WebView2).
//! Sadece arayüz sorduğunda ölçer; arka planda hiçbir şey çalışmaz.

use std::collections::HashSet;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};


pub struct Usage {
    /// Tüm çekirdeklerin toplamına göre yüzde (0–100).
    pub cpu: f32,
    /// Çalışma kümesi (working set), MB.
    pub ram_mb: f64,
    pub processes: usize,
}

pub struct UsageMeter {
    sys: Option<System>,
    cores: f32,
}

impl UsageMeter {
    pub fn new() -> Self {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f32;
        Self { sys: System::new().ok(), cores }
    }

    pub fn sample(&mut self) -> Usage {
        let Some(sys) = self.sys.as_mut() else {
            return Usage { cpu: 0.0, ram_mb: 0.0, processes: 0 };
        };
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );

        let me = Pid::from_u32(std::process::id());
        let mut tree: HashSet<Pid> = HashSet::from([me]);
        // Ebeveyn zincirini takip ederek alt süreçleri bul.
        loop {
            let before = tree.len();
            for (pid, p) in sys.processes() {
                if let Some(parent) = p.parent() {
                    if tree.contains(&parent) {
                        tree.insert(*pid);
                    }
                }
            }
            if tree.len() == before {
                break;
            }
        }

        let mut cpu = 0.0;
        let mut ram = 0u64;
        for pid in &tree {
            if let Some(p) = sys.process(*pid) {
                cpu += p.cpu_usage();
                ram += p.memory();
            }
        }
        Usage {
            cpu: cpu / self.cores,
            ram_mb: ram as f64 / 1024.0 / 1024.0,
            processes: tree.len(),
        }
    }
}
