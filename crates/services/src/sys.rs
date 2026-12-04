//! Machine-global CPU, memory, temperature and I/O statistics from procfs/sysfs.
//!
//! No processes are spawned. `Sampler::fast` (1 s) covers CPU, frequency and memory;
//! `Sampler::slow` (5 s) covers temperatures and disk/network throughput.
//! Throughput counts **physical** devices only (those with a `device` link), so partitions,
//! loop/dm/zram, bridges, veth pairs and VPN tunnels do not double-count bytes.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemInfo {
    /// All values in KiB.
    pub total: u64,
    pub free: u64,
    pub available: u64,
    pub buffers: u64,
    pub cached: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

impl MemInfo {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }

    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { self.used() as f32 / self.total as f32 }
    }

    pub fn swap_used(&self) -> u64 {
        self.swap_total.saturating_sub(self.swap_free)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sensor {
    pub name: String,
    pub path: PathBuf,
    pub celsius: f32,
}

#[derive(Debug, Clone, Default)]
pub struct SysStats {
    /// Aggregate usage 0..1.
    pub cpu: f32,
    pub per_core: Vec<f32>,
    pub cpu_history: VecDeque<f32>,
    /// Current frequency as a fraction of max, 0..1.
    pub freq_history: VecDeque<f32>,
    pub freq_mhz: u32,
    pub freq_max_mhz: u32,
    pub governor: String,
    pub governors: Vec<String>,
    pub cpu_model: String,
    pub threads: usize,
    pub mem: MemInfo,
    pub sensors: Vec<Sensor>,
    /// Temperature of the selected sensor.
    pub temp: Option<f32>,
    /// Bytes per second over the last slow interval.
    pub disk_read: f64,
    pub disk_write: f64,
    pub net_rx: f64,
    pub net_tx: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Io {
    disk_read: u64,
    disk_write: u64,
    net_rx: u64,
    net_tx: u64,
}

pub struct Sampler {
    root: PathBuf,
    history: usize,
    prev_cpu: Vec<(u64, u64)>,
    last_io: Option<(Instant, Io)>,
    /// Configured sensor name, or `None` for automatic choice.
    pub sensor: Option<String>,
}

impl Sampler {
    /// `history` = number of samples kept for the graphs.
    pub fn new(history: usize) -> Self {
        Self::with_root("/", history)
    }

    /// Reads from `root` instead of `/` (tests).
    pub fn with_root(root: impl Into<PathBuf>, history: usize) -> Self {
        Self { root: root.into(), history: history.max(2), prev_cpu: Vec::new(), last_io: None, sensor: None }
    }

    fn read(&self, p: &str) -> Option<String> {
        fs::read_to_string(self.root.join(p.trim_start_matches('/'))).ok()
    }

    /// Static facts; call once.
    pub fn init(&mut self, s: &mut SysStats) {
        if let Some(info) = self.read("/proc/cpuinfo") {
            s.cpu_model = info
                .lines()
                .find_map(|l| l.strip_prefix("model name").and_then(|r| r.split_once(':')).map(|(_, v)| v.trim().to_owned()))
                .unwrap_or_default();
            s.threads = info.lines().filter(|l| l.starts_with("processor")).count();
        }
        let cpufreq = "/sys/devices/system/cpu/cpu0/cpufreq";
        s.freq_max_mhz = self.read(&format!("{cpufreq}/scaling_max_freq")).and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0) / 1000;
        s.governors = self
            .read(&format!("{cpufreq}/scaling_available_governors"))
            .map(|v| v.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
        self.fast(s);
        self.slow(s);
    }

    pub fn fast(&mut self, s: &mut SysStats) {
        if let Some(text) = self.read("/proc/stat") {
            let cur = parse_proc_stat(&text);
            if self.prev_cpu.len() == cur.len() {
                let usage: Vec<f32> = cur.iter().zip(&self.prev_cpu).map(|(c, p)| usage(*p, *c)).collect();
                s.cpu = usage[0];
                s.per_core = usage[1..].to_vec();
                push(&mut s.cpu_history, s.cpu, self.history);
            }
            self.prev_cpu = cur;
        }
        let cpufreq = "/sys/devices/system/cpu/cpu0/cpufreq";
        if let Some(f) = self.read(&format!("{cpufreq}/scaling_cur_freq")).and_then(|v| v.trim().parse::<u32>().ok()) {
            s.freq_mhz = f / 1000;
            let frac = if s.freq_max_mhz > 0 { s.freq_mhz as f32 / s.freq_max_mhz as f32 } else { 0.0 };
            push(&mut s.freq_history, frac.min(1.0), self.history);
        }
        if let Some(g) = self.read(&format!("{cpufreq}/scaling_governor")) {
            s.governor = g.trim().to_owned();
        }
        if let Some(text) = self.read("/proc/meminfo") {
            s.mem = parse_meminfo(&text);
        }
    }

    pub fn slow(&mut self, s: &mut SysStats) {
        s.sensors = self.scan_sensors();
        s.temp = pick_sensor(&s.sensors, self.sensor.as_deref()).map(|i| s.sensors[i].celsius);

        let disks = self.physical("sys/block");
        let nets = self.physical("sys/class/net");
        let io = match (self.read("/proc/diskstats"), self.read("/proc/net/dev")) {
            (Some(d), Some(n)) => {
                let (r, w) = parse_diskstats(&d, &disks);
                let (rx, tx) = parse_net_dev(&n, &nets);
                Io { disk_read: r, disk_write: w, net_rx: rx, net_tx: tx }
            }
            _ => Io::default(),
        };
        let now = Instant::now();
        if let Some((t, prev)) = self.last_io {
            let dt = now.duration_since(t).as_secs_f64().max(0.001);
            let rate = |a: u64, b: u64| a.saturating_sub(b) as f64 / dt;
            s.disk_read = rate(io.disk_read, prev.disk_read);
            s.disk_write = rate(io.disk_write, prev.disk_write);
            s.net_rx = rate(io.net_rx, prev.net_rx);
            s.net_tx = rate(io.net_tx, prev.net_tx);
        }
        self.last_io = Some((now, io));
    }

    /// Names under `dir` that have a `device` link (physical hardware).
    fn physical(&self, dir: &str) -> HashSet<String> {
        let Ok(rd) = fs::read_dir(self.root.join(dir)) else { return HashSet::new() };
        rd.flatten()
            .filter(|e| e.path().join("device").exists())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect()
    }

    fn scan_sensors(&self) -> Vec<Sensor> {
        let mut out = Vec::new();
        let Ok(rd) = fs::read_dir(self.root.join("sys/class/hwmon")) else { return out };
        for hw in rd.flatten() {
            let dir = hw.path();
            let chip = fs::read_to_string(dir.join("name")).map(|s| s.trim().to_owned()).unwrap_or_default();
            let Ok(files) = fs::read_dir(&dir) else { continue };
            for f in files.flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                let Some(stem) = name.strip_suffix("_input").filter(|s| s.starts_with("temp")) else { continue };
                let Some(milli) = fs::read_to_string(f.path()).ok().and_then(|v| v.trim().parse::<i64>().ok()) else { continue };
                let label = fs::read_to_string(dir.join(format!("{stem}_label")))
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_else(|_| chip.clone());
                out.push(Sensor { name: label, path: f.path(), celsius: milli as f32 / 1000.0 });
            }
        }
        out.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        out
    }
}

/// Index of the configured sensor, else the first CPU-ish one (`core`, `tctl`, `tdie`), else 0.
pub fn pick_sensor(sensors: &[Sensor], wanted: Option<&str>) -> Option<usize> {
    if sensors.is_empty() {
        return None;
    }
    if let Some(w) = wanted.filter(|w| *w != "auto")
        && let Some(i) = sensors.iter().position(|s| s.name == w)
    {
        return Some(i);
    }
    let cpuish = |s: &Sensor| {
        let n = s.name.to_lowercase();
        n.contains("core") || n.contains("tctl") || n.contains("tdie") || n.contains("package")
    };
    Some(sensors.iter().position(cpuish).unwrap_or(0))
}

fn push(q: &mut VecDeque<f32>, v: f32, cap: usize) {
    q.push_back(v);
    while q.len() > cap {
        q.pop_front();
    }
}

fn usage(prev: (u64, u64), cur: (u64, u64)) -> f32 {
    let total = cur.0.saturating_sub(prev.0);
    let idle = cur.1.saturating_sub(prev.1);
    if total == 0 { 0.0 } else { (total - idle.min(total)) as f32 / total as f32 }
}

/// `(total, idle)` jiffies for `cpu` then `cpu0..N`. Idle includes iowait.
pub fn parse_proc_stat(text: &str) -> Vec<(u64, u64)> {
    text.lines()
        .filter(|l| l.starts_with("cpu"))
        .map(|l| {
            let v: Vec<u64> = l.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
            // user nice system idle iowait irq softirq steal (guest* are already in user/nice)
            let total: u64 = v.iter().take(8).sum();
            let idle = v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0);
            (total, idle)
        })
        .collect()
}

pub fn parse_meminfo(text: &str) -> MemInfo {
    let mut m = MemInfo::default();
    for l in text.lines() {
        let Some((k, v)) = l.split_once(':') else { continue };
        let v: u64 = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
        match k {
            "MemTotal" => m.total = v,
            "MemFree" => m.free = v,
            "MemAvailable" => m.available = v,
            "Buffers" => m.buffers = v,
            "Cached" => m.cached = v,
            "SwapTotal" => m.swap_total = v,
            "SwapFree" => m.swap_free = v,
            _ => {}
        }
    }
    m
}

/// Bytes read/written by `disks`. Sector counts are always 512 B units.
pub fn parse_diskstats(text: &str, disks: &HashSet<String>) -> (u64, u64) {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 10 && disks.contains(f[2])).then(|| {
                let n = |i: usize| f[i].parse::<u64>().unwrap_or(0);
                (n(5) * 512, n(9) * 512)
            })
        })
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

/// Bytes received/sent by `nets`.
pub fn parse_net_dev(text: &str, nets: &HashSet<String>) -> (u64, u64) {
    text.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            if !nets.contains(name.trim()) {
                return None;
            }
            let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            Some((*f.first()?, *f.get(8)?))
        })
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

/// Natural order: digit runs compare numerically ("Core 2" < "Core 10").
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn chunks(s: &str) -> Vec<(bool, &str)> {
        let mut out = Vec::new();
        let mut start = 0;
        let b = s.as_bytes();
        for i in 1..=b.len() {
            if i == b.len() || b[i].is_ascii_digit() != b[start].is_ascii_digit() {
                out.push((b[start].is_ascii_digit(), &s[start..i]));
                start = i;
            }
        }
        out
    }
    let (ca, cb) = (chunks(a), chunks(b));
    for (x, y) in ca.iter().zip(&cb) {
        let ord = match (x.0, y.0) {
            (true, true) => x.1.parse::<u64>().unwrap_or(0).cmp(&y.1.parse::<u64>().unwrap_or(0)),
            _ => x.1.cmp(y.1),
        };
        if ord.is_ne() {
            return ord;
        }
    }
    ca.len().cmp(&cb.len())
}

/// Human-readable byte rate.
pub fn format_rate(bps: f64) -> String {
    format!("{}/s", format_bytes(bps))
}

pub fn format_bytes(b: f64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b;
    let mut i = 0;
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{v:.0} {}", U[i]) } else { format!("{v:.1} {}", U[i]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_stat() {
        let t = "cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 50 0 50 350 50 0 0 0 0 0\nintr 1 2\n";
        let v = parse_proc_stat(t);
        assert_eq!(v, vec![(1000, 800), (500, 400)]);
        assert!((usage((1000, 800), (1100, 850)) - 0.5).abs() < 1e-6);
        assert_eq!(usage((1, 1), (1, 1)), 0.0);
    }

    #[test]
    fn meminfo() {
        let m = parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\nSwapTotal: 50 kB\nSwapFree: 20 kB\n");
        assert_eq!(m.used(), 600);
        assert_eq!(m.swap_used(), 30);
        assert!((m.used_fraction() - 0.6).abs() < 1e-6);
    }

    #[test]
    fn physical_filter() {
        let disks: HashSet<String> = ["nvme0n1".into()].into();
        let d = "259 0 nvme0n1 10 0 4 0 20 0 8 0 0 0 0\n259 1 nvme0n1p1 10 0 4 0 20 0 8 0 0 0 0\n7 0 loop0 1 0 100 0 0 0 0 0 0 0 0\n";
        assert_eq!(parse_diskstats(d, &disks), (4 * 512, 8 * 512));
        let nets: HashSet<String> = ["enp1s0".into()].into();
        let n = "Inter-|..\n face |..\n  enp1s0: 1000 1 0 0 0 0 0 0 2000 2 0 0 0 0 0 0\ndocker0: 999 1 0 0 0 0 0 0 999 2 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(n, &nets), (1000, 2000));
    }

    #[test]
    fn natural() {
        let mut v = vec!["Core 10", "Core 2", "Composite", "Core 1"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["Composite", "Core 1", "Core 2", "Core 10"]);
    }

    #[test]
    fn sensor_choice() {
        let s = |n: &str| Sensor { name: n.into(), path: PathBuf::new(), celsius: 40.0 };
        let v = vec![s("acpitz"), s("Tctl"), s("Composite")];
        assert_eq!(pick_sensor(&v, None), Some(1));
        assert_eq!(pick_sensor(&v, Some("Composite")), Some(2));
        assert_eq!(pick_sensor(&v, Some("gone")), Some(1));
        assert_eq!(pick_sensor(&[], None), None);
    }

    #[test]
    fn formats() {
        assert_eq!(format_bytes(512.0), "512 B");
        assert_eq!(format_bytes(1536.0), "1.5 KB");
        assert_eq!(format_rate(3.0 * 1024.0 * 1024.0), "3.0 MB/s");
    }

    #[test]
    fn live_system_smoke() {
        let mut s = SysStats::default();
        let mut smp = Sampler::new(60);
        smp.init(&mut s);
        smp.fast(&mut s);
        assert!(s.mem.total > 0);
        assert!(s.threads > 0);
    }
}
