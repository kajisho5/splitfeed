//! このプロセスのメモリと CPU の使用量。

use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ProcessUsage {
    /// 使っているメモリ（OS が数えた常駐分）。
    pub memory_bytes: u64,
    /// CPU の使用率。1コアを使い切ると 100。前回測ってからの平均。
    pub cpu_percent: f32,
}

pub struct ProcessSampler {
    system: System,
    pid: Pid,
}

impl ProcessSampler {
    /// 測る用意をする。この OS で測れなければ `None`。
    pub fn new() -> Option<Self> {
        let system = System::new().ok()?;
        Some(Self {
            system,
            pid: Pid::from_u32(std::process::id()),
        })
    }

    /// いまの値。CPU の使用率は、2回目に測ったときから意味のある値になる。
    pub fn sample(&mut self) -> Option<ProcessUsage> {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]),
            false,
            ProcessRefreshKind::nothing().with_memory().with_cpu(),
        );
        let process = self.system.process(self.pid)?;
        Some(ProcessUsage {
            memory_bytes: process.memory(),
            cpu_percent: process.cpu_usage(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_uses_some_memory() {
        let mut sampler = ProcessSampler::new().expect("this OS is supported");
        let usage = sampler.sample().expect("this process exists");
        assert!(usage.memory_bytes > 0);
        assert!(usage.cpu_percent >= 0.0);
    }
}
