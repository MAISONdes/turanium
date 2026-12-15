//! Sistem donanım izleyicisi (CPU, RAM, GPU, ağ, disk, pil).
//!
//! Kaynak bütçesi kuralı: komut çubuğu kapalıyken hiçbir kaynak açık tutulmaz ve
//! hiçbir ölçüm yapılmaz. `start()` yalnızca pencere açılırken çağrılır; NVIDIA GPU
//! ölçümü NVML'nin ~20 MB özel belleği geri vermemesi nedeniyle ana süreçten ayrılıp
//! kısa ömürlü `flux.exe --gpu-agent <pid>` yardımcı sürecinde çalıştırılır.
//! `stop()` yardımcı süreci sonlandırır. Tüm Win32/NVML hataları sessizce ilgili
//! satırı gizler, panik atılmaz.

use std::ffi::{c_int, c_void};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, FILETIME, FreeLibrary, HANDLE, HMODULE, WAIT_TIMEOUT,
};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetSystemTimes, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::{PCSTR, s, w};

use crate::HwInfo;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const MIB: f64 = 1024.0 * 1024.0;
const KIB: f64 = 1024.0;

/// `MIB_IF_ROW2::InterfaceAndOperStatusFlags` içindeki `FilterInterface` biti.
/// Filtre katmanı arayüzlerini atlayarak aynı trafiğin çift sayılmasını önler.
const IF_FLAG_FILTER_INTERFACE: u8 = 0x02;

/// NVML çekirdek GPU sıcaklık sensörü (`NVML_TEMPERATURE_GPU = 0`).
const NVML_TEMPERATURE_GPU: u32 = 0;

/// Pil yok bayrağı (`SYSTEM_POWER_STATUS::BatteryFlag`).
const BATTERY_FLAG_NO_BATTERY: u8 = 128;
/// Pil şarj oluyor bayrağı (`SYSTEM_POWER_STATUS::BatteryFlag`).
const BATTERY_FLAG_CHARGING: u8 = 8;

/// Win32 `CREATE_NO_WINDOW` bayrağı: yardımcı süreci konsol penceresi açmadan başlatır.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CpuTimes {
    idle: u64,
    kernel: u64,
    user: u64,
}

#[derive(Clone, Copy, Debug)]
struct NetSample {
    in_octets: u64,
    out_octets: u64,
    at: Instant,
}

#[repr(C)]
#[derive(Default)]
struct NvmlUtilization {
    gpu: u32,
    // `nvmlUtilization_t` C ABI düzeninin ikinci alanı; yalnızca `gpu` okunur.
    #[allow(dead_code)]
    memory: u32,
}

#[repr(C)]
#[derive(Default)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct GpuData {
    util_pct: Option<u32>,
    temp_c: Option<u32>,
    vram: Option<(u64, u64)>,
}

type NvmlInitFn = unsafe extern "C" fn() -> c_int;
type NvmlShutdownFn = unsafe extern "C" fn() -> c_int;
type NvmlDeviceByIndexFn = unsafe extern "C" fn(u32, *mut *mut c_void) -> c_int;
type NvmlGetUtilFn = unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> c_int;
type NvmlGetTempFn = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> c_int;
type NvmlGetMemFn = unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> c_int;

struct ModuleGuard(Option<HMODULE>);

impl Drop for ModuleGuard {
    fn drop(&mut self) {
        if let Some(module) = self.0.take() {
            // SAFETY: Başarısız `Nvml::load()` yolunda alınan DLL tutamacı serbest bırakılır.
            let _ = unsafe { FreeLibrary(module) };
        }
    }
}

struct Nvml {
    module: HMODULE,
    device: *mut c_void,
    shutdown: NvmlShutdownFn,
    get_util: Option<NvmlGetUtilFn>,
    get_temp: Option<NvmlGetTempFn>,
    get_mem: Option<NvmlGetMemFn>,
}

impl Nvml {
    fn load() -> Option<Self> {
        // SAFETY: Sabit DLL adı ve yolu ile `nvml.dll` yüklenir; yoksa hata döner.
        let module = unsafe { LoadLibraryW(w!("nvml.dll")) }
            .or_else(|_| unsafe {
                LoadLibraryW(w!(r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll"))
            })
            .ok()?;
        let mut guard = ModuleGuard(Some(module));

        let proc = |name: PCSTR| -> Option<unsafe extern "system" fn() -> isize> {
            // SAFETY: `module` geçerli bir HMODULE; `name` NUL sonlu statik ASCII sembol adıdır.
            unsafe { GetProcAddress(module, name) }
        };

        // SAFETY: `module` geçerli bir HMODULE; sembol imzaları NVIDIA NVML C ABI'sine uygundur.
        let init: NvmlInitFn = unsafe { std::mem::transmute::<_, NvmlInitFn>(proc(s!("nvmlInit_v2"))?) };
        let shutdown: NvmlShutdownFn =
            unsafe { std::mem::transmute::<_, NvmlShutdownFn>(proc(s!("nvmlShutdown"))?) };
        let get_handle: NvmlDeviceByIndexFn = unsafe {
            std::mem::transmute::<_, NvmlDeviceByIndexFn>(proc(s!("nvmlDeviceGetHandleByIndex_v2"))?)
        };
        let get_util: Option<NvmlGetUtilFn> = proc(s!("nvmlDeviceGetUtilizationRates"))
            .map(|f| unsafe { std::mem::transmute::<_, NvmlGetUtilFn>(f) });
        let get_temp: Option<NvmlGetTempFn> = proc(s!("nvmlDeviceGetTemperature"))
            .map(|f| unsafe { std::mem::transmute::<_, NvmlGetTempFn>(f) });
        let get_mem: Option<NvmlGetMemFn> = proc(s!("nvmlDeviceGetMemoryInfo"))
            .map(|f| unsafe { std::mem::transmute::<_, NvmlGetMemFn>(f) });

        if get_util.is_none() && get_temp.is_none() && get_mem.is_none() {
            return None;
        }

        // SAFETY: `nvmlInit_v2` parametre almaz; başarılı olursa `Drop` içinde `nvmlShutdown` ile dengelenir.
        if unsafe { init() } != 0 {
            return None;
        }

        let mut device: *mut c_void = std::ptr::null_mut();
        // SAFETY: NVML başlatıldı; 0. GPU tutamacı yerel `device` işaretçisine yazılır.
        if unsafe { get_handle(0, &mut device) } != 0 || device.is_null() {
            // SAFETY: Başarılı `nvmlInit_v2` çağrısı dengelenir; `guard` da `FreeLibrary` çağırır.
            unsafe {
                let _ = shutdown();
            }
            return None;
        }

        let module = guard.0.take()?;
        Some(Self { module, device, shutdown, get_util, get_temp, get_mem })
    }

    fn sample(&self) -> GpuData {
        let util_pct = self.get_util.and_then(|get_util| {
            let mut util = NvmlUtilization::default();
            // SAFETY: `self.device` canlı NVML oturumundan alınmış geçerli aygıt tutamacıdır.
            (unsafe { get_util(self.device, &mut util) } == 0).then_some(util.gpu.min(100))
        });

        let temp_c = self.get_temp.and_then(|get_temp| {
            let mut temp = 0u32;
            // SAFETY: `self.device` canlı NVML oturumundan alınmış geçerli aygıt tutamacıdır.
            (unsafe { get_temp(self.device, NVML_TEMPERATURE_GPU, &mut temp) } == 0).then_some(temp)
        });

        let vram = self.get_mem.and_then(|get_mem| {
            let mut mem = NvmlMemory::default();
            // SAFETY: `self.device` geçerlidir ve `mem` `nvmlMemory_t` düzeniyle eşleşir.
            (unsafe { get_mem(self.device, &mut mem) } == 0 && mem.total > 0)
                .then_some((mem.used, mem.total))
        });

        GpuData { util_pct, temp_c, vram }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        // SAFETY: `self.module` ve NVML oturumu `load()` ile başarıyla açılmıştır.
        unsafe {
            let _ = (self.shutdown)();
            let _ = FreeLibrary(self.module);
        }
    }
}

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        // SAFETY: `OpenProcess` ile açılmış geçerli süreç tutamacı kapatılır.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Yardımcı `--gpu-agent <ana PID>` kipini çalıştırır; ana süreçte çağrılmaz.
/// NVML'yi bu kısa ömürlü süreçte yükleyip saniyede bir stdout'a satır yazar;
/// ana süreç biterse veya boru kapanırsa NVML'yi kapatıp çıkar.
pub fn run_gpu_agent(parent_pid: Option<u32>) {
    let Some(pid) = parent_pid.filter(|&p| p != 0) else {
        return;
    };
    // SAFETY: Ana sürecin kapanışını beklemek için yalnızca `PROCESS_SYNCHRONIZE` istenir.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return;
    };
    let parent = HandleGuard(handle);

    let mut out = std::io::stdout().lock();
    let Some(nvml) = Nvml::load() else {
        let _ = out.write_all(b"GPU\t-\t-\t-\t-\n");
        let _ = out.flush();
        return;
    };

    loop {
        let line = format_gpu_line(nvml.sample());
        if out.write_all(line.as_bytes()).is_err() || out.flush().is_err() {
            break;
        }
        // SAFETY: Geçerli `PROCESS_SYNCHRONIZE` tutamacı üzerinde en fazla 1 sn beklenir.
        let wait = unsafe { WaitForSingleObject(parent.0, 1000) };
        // `WAIT_OBJECT_0` (ana süreç sonlandı) veya hata durumunda döngüden çık.
        if wait != WAIT_TIMEOUT {
            break;
        }
    }
}

struct GpuAgent {
    child: Child,
    reader: Option<JoinHandle<()>>,
    data: Arc<Mutex<Option<GpuData>>>,
}

fn start_gpu_agent() -> Option<GpuAgent> {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            crate::log(&format!("gpu-agent için yürütülebilir dosya yolu alınamadı: {e}"));
            return None;
        }
    };
    let pid = std::process::id();
    let mut child = match Command::new(exe)
        .arg("--gpu-agent")
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            crate::log(&format!("gpu-agent başlatılamadı: {e}"));
            return None;
        }
    };

    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };

    let data = Arc::new(Mutex::new(None));
    let reader_data = Arc::clone(&data);
    let reader = match std::thread::Builder::new()
        .name("gpu-agent-reader".into())
        .spawn(move || {
            let mut lines = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match lines.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if let Some(parsed) = parse_gpu_line(&line) {
                            if let Ok(mut guard) = reader_data.lock() {
                                *guard = Some(parsed);
                            }
                        }
                    }
                }
            }
        })
    {
        Ok(handle) => Some(handle),
        Err(e) => {
            crate::log(&format!("gpu-agent okuyucu iş parçacığı başlatılamadı: {e}"));
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    };

    Some(GpuAgent { child, reader, data })
}

/// Sistem donanım ölçümlerini yönetir; yalnızca komut çubuğu açıkken kaynak tutar.
pub struct HwMonitor {
    prev_cpu: Option<CpuTimes>,
    prev_net: Option<NetSample>,
    gpu_agent: Option<GpuAgent>,
}

impl HwMonitor {
    /// Hiçbir sistem kaynağı açmadan boş bir izleyici oluşturur.
    pub fn new() -> Self {
        Self { prev_cpu: None, prev_net: None, gpu_agent: None }
    }

    /// Ölçüm kaynaklarını (`--gpu-agent` yardımcı sürecini) açar ve ilk fark tabanlarını alır.
    pub fn start(&mut self) {
        self.stop();
        self.prev_cpu = read_cpu_times();
        self.prev_net = read_net_totals().map(|(in_octets, out_octets)| NetSample {
            in_octets,
            out_octets,
            at: Instant::now(),
        });
        self.gpu_agent = start_gpu_agent();
    }

    /// Açık tüm kaynakları (yardımcı GPU sürecini ve okuyucuyu) sonlandırıp durumu sıfırlar.
    pub fn stop(&mut self) {
        if let Some(mut agent) = self.gpu_agent.take() {
            let _ = agent.child.kill();
            let _ = agent.child.wait();
            if let Some(reader) = agent.reader.take() {
                let _ = reader.join();
            }
            if let Ok(mut guard) = agent.data.lock() {
                *guard = None;
            }
        }
        self.prev_cpu = None;
        self.prev_net = None;
    }

    /// Anlık sistem donanım verisini okur ve arayüze hazır `HwInfo` döndürür.
    pub fn sample(&mut self) -> HwInfo {
        let cpu_pct = self.sample_cpu();
        let ram = read_ram();
        let gpu = self
            .gpu_agent
            .as_ref()
            .and_then(|a| a.data.lock().ok().and_then(|g| *g))
            .unwrap_or_default();
        let gpu_pct = gpu.util_pct.map(f64::from);
        let net = self.sample_net();
        let disk = read_c_disk();
        let battery = read_battery();

        let (cpu_visible, cpu_value, cpu_ratio) = match cpu_pct {
            Some(p) => (true, format_percent(p), (p / 100.0) as f32),
            None => (false, String::new(), -1.0),
        };

        let (ram_visible, ram_value, ram_ratio) = match ram {
            Some((used, total)) => {
                let ratio = (used as f64 / total as f64).clamp(0.0, 1.0) as f32;
                (true, format_ram(used, total), ratio)
            }
            None => (false, String::new(), -1.0),
        };

        let gpu_extra = format_gpu_extra(gpu.temp_c, gpu.vram);
        let gpu_visible = gpu_pct.is_some() || !gpu_extra.is_empty();
        let (gpu_value, gpu_ratio) = match gpu_pct {
            Some(p) => (format_percent(p), (p / 100.0) as f32),
            None => (String::new(), -1.0),
        };

        let (net_visible, net_value) = match net {
            Some((rx, tx)) => (true, format_net(rx, tx)),
            None => (false, String::new()),
        };

        let (disk_visible, disk_value, disk_ratio) =
            match disk.and_then(|(free, total)| format_disk(free, total)) {
                Some((ratio, text)) => (true, text, ratio),
                None => (false, String::new(), -1.0),
            };

        let (battery_visible, battery_value, battery_ratio) = match battery {
            Some((ratio, text)) => (true, text, ratio),
            None => (false, String::new(), -1.0),
        };

        HwInfo {
            cpu_visible,
            cpu_value: cpu_value.into(),
            cpu_ratio,
            ram_visible,
            ram_value: ram_value.into(),
            ram_ratio,
            gpu_visible,
            gpu_value: gpu_value.into(),
            gpu_extra: gpu_extra.into(),
            gpu_ratio,
            net_visible,
            net_value: net_value.into(),
            disk_visible,
            disk_value: disk_value.into(),
            disk_ratio,
            battery_visible,
            battery_value: battery_value.into(),
            battery_ratio,
        }
    }

    fn sample_cpu(&mut self) -> Option<f64> {
        let cur = read_cpu_times()?;
        let pct = self.prev_cpu.and_then(|prev| cpu_percent(prev, cur));
        self.prev_cpu = Some(cur);
        pct
    }

    fn sample_net(&mut self) -> Option<(f64, f64)> {
        let (in_octets, out_octets) = read_net_totals()?;
        let now = Instant::now();
        let rates = self.prev_net.and_then(|prev| {
            let elapsed = now.saturating_duration_since(prev.at).as_secs_f64();
            // Çok kısa aralıkta (açılışın ilk milisaniyeleri) sıçrama göstermemek için bekle.
            if elapsed < 0.05 {
                return None;
            }
            let rx = in_octets.saturating_sub(prev.in_octets) as f64 / elapsed;
            let tx = out_octets.saturating_sub(prev.out_octets) as f64 / elapsed;
            Some((rx, tx))
        });
        if rates.is_some() || self.prev_net.is_none() {
            self.prev_net = Some(NetSample { in_octets, out_octets, at: now });
        }
        rates
    }
}

impl Drop for HwMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

fn read_cpu_times() -> Option<CpuTimes> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: Üç yerel `FILETIME` yapısına sistem CPU süreleri yazılır.
    unsafe { GetSystemTimes(Some(&raw mut idle), Some(&raw mut kernel), Some(&raw mut user)) }
        .ok()?;
    Some(CpuTimes {
        idle: filetime_to_u64(idle),
        kernel: filetime_to_u64(kernel),
        user: filetime_to_u64(user),
    })
}

fn read_ram() -> Option<(u64, u64)> {
    let mut mem = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `mem.dwLength` yapı boyutuyla başlatılmıştır.
    unsafe { GlobalMemoryStatusEx(&mut mem) }.ok()?;
    if mem.ullTotalPhys == 0 {
        return None;
    }
    let used = mem.ullTotalPhys.saturating_sub(mem.ullAvailPhys);
    Some((used, mem.ullTotalPhys))
}

fn read_net_totals() -> Option<(u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: `GetIfTable2` tahsis ettiği tablo işaretçisini `table` içine yazar; aşağıda `FreeMibTable` ile bırakılır.
    if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS || table.is_null() {
        return None;
    }

    struct MibGuard(*mut MIB_IF_TABLE2);
    impl Drop for MibGuard {
        fn drop(&mut self) {
            // SAFETY: `GetIfTable2` tarafından tahsis edilmiş geçerli tablo işaretçisidir.
            unsafe { FreeMibTable(self.0.cast()) };
        }
    }
    let _guard = MibGuard(table);

    // SAFETY: `table` geçerli bir `MIB_IF_TABLE2` başlığıdır.
    let count = unsafe { (*table).NumEntries } as usize;
    if count == 0 {
        return None;
    }
    // SAFETY: `Table` alanı bellekte ardışık `NumEntries` adet `MIB_IF_ROW2` içerir.
    let rows = unsafe { std::slice::from_raw_parts((*table).Table.as_ptr(), count) };

    let mut total_in = 0u64;
    let mut total_out = 0u64;
    let mut found = false;
    for row in rows {
        if row.Type == IF_TYPE_SOFTWARE_LOOPBACK || row.OperStatus != IfOperStatusUp {
            continue;
        }
        if (row.InterfaceAndOperStatusFlags._bitfield & IF_FLAG_FILTER_INTERFACE) != 0 {
            continue;
        }
        total_in = total_in.saturating_add(row.InOctets);
        total_out = total_out.saturating_add(row.OutOctets);
        found = true;
    }
    found.then_some((total_in, total_out))
}

fn read_c_disk() -> Option<(u64, u64)> {
    let mut free_avail = 0u64;
    let mut total_bytes = 0u64;
    // SAFETY: Sabit `"C:\\"` yolu ve yerel `free_avail`/`total_bytes` çıkış değişkenleri geçerlidir.
    unsafe {
        GetDiskFreeSpaceExW(
            w!("C:\\"),
            Some(&raw mut free_avail),
            Some(&raw mut total_bytes),
            None,
        )
    }
    .ok()?;
    (total_bytes > 0).then_some((free_avail, total_bytes))
}

fn read_battery() -> Option<(f32, String)> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` yerel `SYSTEM_POWER_STATUS` yapısıdır.
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    format_battery(status.BatteryLifePercent, status.BatteryFlag, status.ACLineStatus)
}

// --- Saf hesaplama ve biçimlendirme yardımcıları (birim testli) --------------

fn parse_opt_u32(s: &str) -> Option<Option<u32>> {
    if s == "-" { Some(None) } else { s.parse::<u32>().ok().map(Some) }
}

fn parse_opt_u64(s: &str) -> Option<Option<u64>> {
    if s == "-" { Some(None) } else { s.parse::<u64>().ok().map(Some) }
}

/// Yardımcı `--gpu-agent` sürecinin `GPU<TAB>kullanım<TAB>sıcaklık<TAB>kullanılan<TAB>toplam`
/// biçimindeki tek satır çıktısını ayrıştırır. Eksik değerler `-` ile gösterilir;
/// bozuk satırlar `None` döner.
fn parse_gpu_line(line: &str) -> Option<GpuData> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let mut parts = trimmed.split('\t');
    if parts.next()? != "GPU" {
        return None;
    }
    let util_str = parts.next()?;
    let temp_str = parts.next()?;
    let used_str = parts.next()?;
    let total_str = parts.next()?;
    if parts.next().is_some() {
        return None;
    }

    let util_pct = parse_opt_u32(util_str)?.map(|v| v.min(100));
    let temp_c = parse_opt_u32(temp_str)?;
    let used = parse_opt_u64(used_str)?;
    let total = parse_opt_u64(total_str)?;
    let vram = match (used, total) {
        (Some(u), Some(t)) if t > 0 => Some((u, t)),
        _ => None,
    };

    Some(GpuData { util_pct, temp_c, vram })
}

/// `GpuData` örneğini `--gpu-agent` stdout protokol satırına çevirir.
fn format_gpu_line(data: GpuData) -> String {
    let util = data.util_pct.map_or_else(|| "-".to_string(), |v| v.to_string());
    let temp = data.temp_c.map_or_else(|| "-".to_string(), |v| v.to_string());
    let (used, total) = match data.vram {
        Some((u, t)) => (u.to_string(), t.to_string()),
        None => ("-".to_string(), "-".to_string()),
    };
    format!("GPU\t{util}\t{temp}\t{used}\t{total}\n")
}

/// İki `GetSystemTimes` örneği arasındaki toplam CPU kullanım yüzdesini (0–100) hesaplar.
/// Not: Windows'ta `kernel` süresi `idle` süresini de içerir.
fn cpu_percent(prev: CpuTimes, cur: CpuTimes) -> Option<f64> {
    let idle = cur.idle.saturating_sub(prev.idle);
    let kernel = cur.kernel.saturating_sub(prev.kernel);
    let user = cur.user.saturating_sub(prev.user);
    let total = kernel.saturating_add(user);
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle);
    Some(((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0))
}

/// Yüzdeyi tam sayı biçiminde döndürür (`%42`).
fn format_percent(pct: f64) -> String {
    let p = if pct.is_finite() { pct.clamp(0.0, 100.0).round() as u32 } else { 0 };
    format!("%{p}")
}

/// Bayt cinsinden boyutu GB olarak biçimlendirir (100 GB ve üstü tam sayı, altı 1 ondalık).
fn format_gb(bytes: u64) -> String {
    let gb = bytes as f64 / GIB;
    if gb >= 99.95 {
        format!("{:.0} GB", gb)
    } else {
        format!("{:.1} GB", gb)
    }
}

/// Kullanılan / toplam bellek veya VRAM metnini biçimlendirir (`9.4 / 16.0 GB`).
fn format_ram(used: u64, total: u64) -> String {
    let u = used as f64 / GIB;
    let t = total as f64 / GIB;
    if t >= 99.95 {
        format!("{u:.1} / {t:.0} GB")
    } else {
        format!("{u:.1} / {t:.1} GB")
    }
}

/// Bayt/saniye hızını KB/s veya MB/s olarak biçimlendirir.
fn format_rate(bytes_per_sec: f64) -> String {
    let bps = if bytes_per_sec.is_finite() && bytes_per_sec > 0.0 { bytes_per_sec } else { 0.0 };
    if bps >= MIB {
        let mb = bps / MIB;
        if mb >= 99.95 {
            format!("{mb:.0} MB/s")
        } else {
            format!("{mb:.1} MB/s")
        }
    } else {
        let kb = bps / KIB;
        if kb >= 99.95 {
            format!("{kb:.0} KB/s")
        } else {
            format!("{kb:.1} KB/s")
        }
    }
}

/// İndirme ve yükleme hızlarını tek satırda birleştirir.
fn format_net(rx_bps: f64, tx_bps: f64) -> String {
    format!("↓ {}  ↑ {}", format_rate(rx_bps), format_rate(tx_bps))
}

/// GPU ek bilgisini (sıcaklık ve VRAM) biçimlendirir; ikisi de yoksa boş dizgi döner.
fn format_gpu_extra(temp_c: Option<u32>, vram: Option<(u64, u64)>) -> String {
    match (temp_c, vram) {
        (Some(t), Some((used, total))) => format!("{t}°C · {}", format_ram(used, total)),
        (Some(t), None) => format!("{t}°C"),
        (None, Some((used, total))) => format_ram(used, total),
        (None, None) => String::new(),
    }
}

/// `C:` diskinin dolu oranını ve boş/toplam alan metnini biçimlendirir; toplam 0 ise `None`.
fn format_disk(free_bytes: u64, total_bytes: u64) -> Option<(f32, String)> {
    if total_bytes == 0 {
        return None;
    }
    let used = total_bytes.saturating_sub(free_bytes);
    let ratio = (used as f64 / total_bytes as f64).clamp(0.0, 1.0) as f32;
    let text = format!("C: {} boş / {}", format_gb(free_bytes), format_gb(total_bytes));
    Some((ratio, text))
}

/// Pil durumu; pil yoksa (`BatteryFlag & 128 != 0`) ya da değer bilinmiyorsa `None` döndürür.
fn format_battery(percent: u8, battery_flag: u8, ac_line: u8) -> Option<(f32, String)> {
    if (battery_flag & BATTERY_FLAG_NO_BATTERY) != 0 || battery_flag == 255 || percent > 100 {
        return None;
    }
    let ratio = f32::from(percent) / 100.0;
    let text = if (battery_flag & BATTERY_FLAG_CHARGING) != 0 {
        format!("%{percent} · şarj oluyor")
    } else if ac_line == 1 {
        format!("%{percent} · prizde")
    } else {
        format!("%{percent}")
    };
    Some((ratio, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_percent_calculates_delta_and_clamps() {
        let a = CpuTimes { idle: 100, kernel: 200, user: 100 };
        // delta: idle=50, kernel=150, user=50 => total=200, busy=150 => %75
        let b = CpuTimes { idle: 150, kernel: 350, user: 150 };
        assert_eq!(cpu_percent(a, b), Some(75.0));

        // Zaman ilerlememişse None.
        assert_eq!(cpu_percent(a, a), None);

        // Tamamen boşta: idle=100, kernel=100, user=0 => %0.
        let c = CpuTimes { idle: 200, kernel: 300, user: 100 };
        assert_eq!(cpu_percent(a, c), Some(0.0));
    }

    #[test]
    fn percent_formatting() {
        assert_eq!(format_percent(0.0), "%0");
        assert_eq!(format_percent(41.6), "%42");
        assert_eq!(format_percent(120.0), "%100");
        assert_eq!(format_percent(-10.0), "%0");
        assert_eq!(format_percent(f64::NAN), "%0");
        assert_eq!(format_percent(f64::INFINITY), "%0");
    }

    #[test]
    fn gb_and_ram_formatting() {
        let gib = 1024u64 * 1024 * 1024;
        assert_eq!(format_gb(0), "0.0 GB");
        assert_eq!(format_gb(8 * gib), "8.0 GB");
        assert_eq!(format_gb(150 * gib), "150 GB");

        assert_eq!(format_ram(9 * gib + gib / 2, 16 * gib), "9.5 / 16.0 GB");
        assert_eq!(format_ram(24 * gib, 128 * gib), "24.0 / 128 GB");
    }

    #[test]
    fn network_rate_formatting() {
        assert_eq!(format_rate(0.0), "0.0 KB/s");
        assert_eq!(format_rate(-100.0), "0.0 KB/s");
        assert_eq!(format_rate(f64::NAN), "0.0 KB/s");
        assert_eq!(format_rate(512.0), "0.5 KB/s");
        assert_eq!(format_rate(42.5 * 1024.0), "42.5 KB/s");
        assert_eq!(format_rate(350.0 * 1024.0), "350 KB/s");
        assert_eq!(format_rate(1.5 * 1024.0 * 1024.0), "1.5 MB/s");
        assert_eq!(format_rate(125.0 * 1024.0 * 1024.0), "125 MB/s");

        assert_eq!(format_net(1.2 * 1024.0 * 1024.0, 84.0 * 1024.0), "↓ 1.2 MB/s  ↑ 84.0 KB/s");
    }

    #[test]
    fn gpu_disk_and_battery_formatting() {
        let gib = 1024u64 * 1024 * 1024;
        assert_eq!(format_gpu_extra(None, None), "");
        assert_eq!(format_gpu_extra(Some(54), None), "54°C");
        assert_eq!(format_gpu_extra(None, Some((2 * gib, 8 * gib))), "2.0 / 8.0 GB");
        assert_eq!(format_gpu_extra(Some(61), Some((3 * gib, 12 * gib))), "61°C · 3.0 / 12.0 GB");

        assert_eq!(format_disk(0, 0), None);
        assert_eq!(format_disk(100 * gib, 0), None);
        assert_eq!(format_disk(100 * gib, 400 * gib), Some((0.75, "C: 100 GB boş / 400 GB".into())));
        assert_eq!(format_disk(50 * gib, 200 * gib), Some((0.75, "C: 50.0 GB boş / 200 GB".into())));
        assert_eq!(format_disk(250 * gib, 200 * gib), Some((0.0, "C: 250 GB boş / 200 GB".into())));
        assert_eq!(format_disk(0, 200 * gib), Some((1.0, "C: 0.0 GB boş / 200 GB".into())));
        let (ratio, text) = format_disk(190 * gib, 476 * gib).unwrap();
        assert_eq!(text, "C: 190 GB boş / 476 GB");
        assert!((ratio - (286.0 / 476.0) as f32).abs() < 1e-6);

        assert_eq!(format_battery(100, BATTERY_FLAG_NO_BATTERY, 1), None);
        assert_eq!(format_battery(255, 0, 1), None);
        assert_eq!(format_battery(80, 255, 1), None);
        assert_eq!(format_battery(76, 0, 0), Some((0.76, "%76".into())));
        assert_eq!(format_battery(76, BATTERY_FLAG_CHARGING, 1), Some((0.76, "%76 · şarj oluyor".into())));
        assert_eq!(format_battery(100, 1, 1), Some((1.0, "%100 · prizde".into())));
    }

    #[test]
    fn gpu_line_parsing_and_formatting() {
        let gib = 1024u64 * 1024 * 1024;
        // Geçerli tam satır (CRLF dahil ve yüzdelik 100 sınırı).
        let full = GpuData {
            util_pct: Some(42),
            temp_c: Some(61),
            vram: Some((3 * gib, 12 * gib)),
        };
        assert_eq!(
            parse_gpu_line(&format!("GPU\t42\t61\t{}\t{}\r\n", 3 * gib, 12 * gib)),
            Some(full)
        );
        assert_eq!(
            parse_gpu_line(&format_gpu_line(full)),
            Some(full)
        );
        assert_eq!(
            parse_gpu_line("GPU\t150\t55\t-\t-"),
            Some(GpuData { util_pct: Some(100), temp_c: Some(55), vram: None })
        );

        // Eksik değerler `-`.
        assert_eq!(
            parse_gpu_line("GPU\t-\t-\t-\t-\n"),
            Some(GpuData { util_pct: None, temp_c: None, vram: None })
        );
        assert_eq!(
            parse_gpu_line(&format!("GPU\t-\t54\t{}\t{}", 2 * gib, 8 * gib)),
            Some(GpuData { util_pct: None, temp_c: Some(54), vram: Some((2 * gib, 8 * gib)) })
        );
        // Yalnızca kullanılan veya toplam varsa ya da toplam 0 ise VRAM gizlenir.
        assert_eq!(
            parse_gpu_line("GPU\t15\t50\t1024\t-"),
            Some(GpuData { util_pct: Some(15), temp_c: Some(50), vram: None })
        );
        assert_eq!(
            parse_gpu_line("GPU\t15\t50\t0\t0"),
            Some(GpuData { util_pct: Some(15), temp_c: Some(50), vram: None })
        );

        // Bozuk satırlar.
        assert_eq!(parse_gpu_line(""), None);
        assert_eq!(parse_gpu_line("CPU\t10\t50\t100\t200"), None);
        assert_eq!(parse_gpu_line("GPU\t10\t50\t100"), None);
        assert_eq!(parse_gpu_line("GPU\t10\t50\t100\t200\textra"), None);
        assert_eq!(parse_gpu_line("GPU\tabc\t50\t-\t-"), None);
        assert_eq!(parse_gpu_line("GPU\t-5\t50\t-\t-"), None);
        assert_eq!(parse_gpu_line("GPU\t10\t50\t1.5\t200"), None);
        assert_eq!(parse_gpu_line("GPU 10 50 - -"), None);
    }
}
