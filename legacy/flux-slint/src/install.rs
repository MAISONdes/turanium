//! Kendi kendini kurma/kaldırma, otomatik başlatma ve tek kopya yönetimi.
//!
//! Yönetici izni gerektirmez; yalnızca kullanıcıya ait klasörler ve `HKCU`
//! kayıt defteri anahtarları kullanılır. Kullanıcı verileri (`%APPDATA%\Flux`)
//! hiçbir kurulum veya kaldırma işleminde silinmez.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW,
    RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW,
    GetWindowThreadProcessId, HWND_MESSAGE, IDYES, MB_ICONERROR, MB_ICONINFORMATION,
    MB_ICONQUESTION, MB_OK, MB_YESNO, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE, MessageBoxW,
    PostMessageW, RegisterClassW, RegisterWindowMessageW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WNDCLASSW,
};
use windows::core::{Interface, PCWSTR, w};

/// Çalışan kopyalar arasında çakışmayı önleyen adlandırılmış mutex adı.
const MUTEX_NAME: PCWSTR = w!("Local\\FluxSingleInstance");

/// Tek kopya bildirimlerini alan gizli mesaj penceresinin sınıf adı.
const INSTANCE_CLASS: PCWSTR = w!("FluxInstanceWindow");

/// Çalışan Flux'a komut çubuğunu açtırmak için kayıtlı özel pencere mesajı adı.
const SHOW_MSG_NAME: PCWSTR = w!("FluxShowCommandBar");

/// Çalışan Flux'ı temiz biçimde kapatmak için kayıtlı özel pencere mesajı adı.
const QUIT_MSG_NAME: PCWSTR = w!("FluxQuitInstance");

/// Otomatik başlatma kayıt defteri alt anahtarı (HKCU).
const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// Otomatik başlatma değer adı.
const RUN_VALUE_NAME: PCWSTR = w!("Flux");

/// Ayarlar > Uygulamalar listesi kayıt defteri alt anahtarı (HKCU).
const UNINSTALL_SUBKEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Flux");

/// Kaldırma sırasında `%TEMP%` içine kopyalanan geçici exe adı.
const TEMP_UNINSTALLER_NAME: &str = "flux-uninstall.exe";

/// Kapanan Flux sürecini en fazla bekleme süresi (milisaniye).
const WAIT_QUIT_MS: u32 = 3000;

/// Win32 `CREATE_NO_WINDOW` bayrağı: konsol penceresi açmadan süreç başlatır.
const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;

/// Kayıtlı "göster" pencere mesajı kimliği.
static SHOW_MSG: AtomicU32 = AtomicU32::new(0);

/// Kayıtlı "kapan" pencere mesajı kimliği.
static QUIT_MSG: AtomicU32 = AtomicU32::new(0);

/// Komut satırı parametrelerinden ayrıştırılan çalışma kipi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    /// Normal başlangıç.
    Normal,
    /// Geliştirme parametreleriyle başlangıç (`--show`, `--query`, `--activate`, `--clip`).
    DevFlags(Vec<String>),
    /// Kurulu konuma kopyalama ve sistem entegrasyonu (`--install`).
    Install { autostart: bool },
    /// Kurulu konumu kaldırma (`--uninstall`).
    Uninstall,
    /// Geçici konumdan kalan kurulum dosyasını ve klasörünü silme (`--uninstall-finish <yol>`).
    UninstallFinish(PathBuf),
}

/// Tek kopya mutex ediniminin sonucu.
pub enum InstanceAcquire {
    /// Bu süreç ilk/birincil kopyadır; koruyucu çalıştığı sürece tutulmalıdır.
    Primary(InstanceGuard),
    /// Başka bir kopya zaten çalışıyor; bildirim gönderildi, bu süreç çıkmalıdır.
    AlreadyRunning,
}

/// Birincil kopya mutex'ini ve gizli mesaj penceresini yaşam süresi boyunca tutar.
pub struct InstanceGuard {
    mutex: HANDLE,
    hwnd: HWND,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: Pencere bu süreç ve iş parçacığı tarafından oluşturuldu; çıkışta yok edilir.
        let _ = unsafe { DestroyWindow(self.hwnd) };
        // SAFETY: Geçerli mutex tutamacı uygulama kapanırken serbest bırakılır.
        let _ = unsafe { CloseHandle(self.mutex) };
    }
}

/// Geçici COM başlatma koruyucusu (kısayol oluşturma için STA).
struct ComScope {
    initialized: bool,
}

impl ComScope {
    fn new_sta() -> Result<Self, String> {
        // SAFETY: Bu iş parçacığında STA COM oturumu başlatılır.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Self { initialized: true })
        } else {
            Err(format!("COM başlatılamadı: {hr:?}"))
        }
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: Aynı iş parçacığında `CoInitializeEx` başarıyla çağrıldı.
            unsafe { CoUninitialize() };
        }
    }
}

/// Komut satırı parametrelerini (program adı hariç) ayrıştırır.
pub fn parse_cli<I, S>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let items: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();

    if let Some(pos) = items.iter().position(|a| a == "--uninstall-finish") {
        let dir = items
            .get(pos + 1)
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| "--uninstall-finish için klasör yolu eksik.".to_string())?;
        return Ok(CliAction::UninstallFinish(PathBuf::from(dir)));
    }

    if items.iter().any(|a| a == "--uninstall") {
        return Ok(CliAction::Uninstall);
    }

    if items.iter().any(|a| a == "--install") {
        let no_autostart = items.iter().any(|a| a == "--no-autostart");
        return Ok(CliAction::Install {
            autostart: !no_autostart,
        });
    }

    let dev_flags: Vec<String> = items
        .into_iter()
        .filter(|a| matches!(a.as_str(), "--show" | "--query" | "--activate" | "--clip"))
        .collect();
    if !dev_flags.is_empty() {
        return Ok(CliAction::DevFlags(dev_flags));
    }

    Ok(CliAction::Normal)
}

/// Boşluk içerebilecek bir dosya yolunu çift tırnak içine alır.
pub fn quote_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_matches('"');
    format!("\"{trimmed}\"")
}

/// `HKCU\...\Run\Flux` için değer metnini üretir.
pub fn format_run_value(exe_path: &Path) -> String {
    quote_path(exe_path)
}

/// `HKCU\...\Uninstall\Flux\UninstallString` için değer metnini üretir.
pub fn format_uninstall_string(exe_path: &Path) -> String {
    format!("{} --uninstall", quote_path(exe_path))
}

/// Windows dosya yollarını büyük/küçük harf duyarsız karşılaştırma için normalleştirir.
pub fn normalize_windows_path(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('/', "\\");
    if let Some(rest) = s.strip_prefix("\\\\?\\UNC\\") {
        s = format!("\\\\{rest}");
    } else if let Some(rest) = s.strip_prefix("\\\\?\\") {
        s = rest.to_string();
    }
    // Sürücü kökü (`C:\`) dışında sondaki ters eğik çizgileri temizle.
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s.to_lowercase()
}

/// İki Windows yolunun aynı hedefi gösterip göstermediğini denetler.
pub fn is_same_path(a: &Path, b: &Path) -> bool {
    normalize_windows_path(a) == normalize_windows_path(b)
}

/// Verilen exe yolunun beklenen kurulum klasörü altında olup olmadığını döndürür.
pub fn is_installed_location(exe_path: &Path, install_dir: &Path) -> bool {
    exe_path
        .parent()
        .is_some_and(|parent| is_same_path(parent, install_dir))
}

/// Çalışan sürecin `%LOCALAPPDATA%\Programs\Flux` altından çalışıp çalışmadığını denetler.
pub fn is_running_from_install_dir() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Ok(dir) = install_dir() else {
        return false;
    };
    is_installed_location(&exe, &dir)
}

/// Kurulum klasörü: `%LOCALAPPDATA%\Programs\Flux`.
fn install_dir() -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "LOCALAPPDATA ortam değişkeni bulunamadı.".to_string())?;
    Ok(PathBuf::from(local).join("Programs").join("Flux"))
}

/// Kurulu exe yolu: `%LOCALAPPDATA%\Programs\Flux\flux.exe`.
fn installed_exe_path() -> Result<PathBuf, String> {
    Ok(install_dir()?.join("flux.exe"))
}

/// Başlat menüsü kısayolu yolu: `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Flux.lnk`.
fn start_menu_shortcut_path() -> Result<PathBuf, String> {
    let appdata = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "APPDATA ortam değişkeni bulunamadı.".to_string())?;
    Ok(PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Flux.lnk"))
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn os_to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn reg_set_sz(subkey: PCWSTR, name: PCWSTR, value: &str) -> Result<(), String> {
    let wide = to_wide_null(value);
    let byte_len = u32::try_from(wide.len() * std::mem::size_of::<u16>())
        .map_err(|_| "Kayıt defteri değeri çok uzun.".to_string())?;
    // SAFETY: `wide` sonlandırıcı sıfır dahil geçerli UTF-16 tamponudur; `byte_len` tam boyutudur.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            subkey,
            name,
            REG_SZ.0,
            Some(wide.as_ptr().cast()),
            byte_len,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("Kayıt defteri yazılamadı (REG_SZ): {status:?}"))
    }
}

fn reg_set_dword(subkey: PCWSTR, name: PCWSTR, value: u32) -> Result<(), String> {
    let byte_len = std::mem::size_of::<u32>() as u32;
    // SAFETY: `value` yığında yaşayan geçerli 4 baytlık bir `u32` değeridir.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            subkey,
            name,
            REG_DWORD.0,
            Some((&value as *const u32).cast()),
            byte_len,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("Kayıt defteri yazılamadı (REG_DWORD): {status:?}"))
    }
}

fn reg_delete_value(subkey: PCWSTR, name: PCWSTR) -> Result<(), String> {
    // SAFETY: Sabit PCWSTR adlarıyla HKCU altındaki tek değeri siler.
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, subkey, name) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("Kayıt defteri değeri silinemedi: {status:?}"))
    }
}

fn reg_delete_tree(subkey: PCWSTR) -> Result<(), String> {
    // SAFETY: Sabit PCWSTR alt anahtarı HKCU altından özyinelemeli olarak siler.
    let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, subkey) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("Kayıt defteri anahtarı silinemedi: {status:?}"))
    }
}

/// `HKCU\...\Run\Flux` kaydının etkin olup olmadığını okur.
pub fn is_autostart_enabled() -> bool {
    let mut size: u32 = 0;
    // SAFETY: Tampon vermeden yalnızca REG_SZ boyutunu sorgular; bellek taşması olmaz.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            RUN_VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    // Boş string yalnızca 2 bayt (`\0`) döner; gerçek bir komut yolu daha uzundur.
    status == ERROR_SUCCESS && size > 2
}

/// Şu an çalışan exe için Windows ile otomatik başlatmayı açar veya kapatır.
pub fn set_autostart_for_current(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Çalışan uygulama yolu alınamadı: {e}"))?;
        let val = format_run_value(&exe);
        reg_set_sz(RUN_SUBKEY, RUN_VALUE_NAME, &val)?;
        crate::log(&format!("Windows ile başlat açıldı: {val}"));
    } else {
        reg_delete_value(RUN_SUBKEY, RUN_VALUE_NAME)?;
        crate::log("Windows ile başlat kapatıldı.");
    }
    Ok(())
}

fn register_messages() -> Result<(u32, u32), String> {
    // SAFETY: Sabit null sonlandırmalı adlarla Win32 özel mesaj kimlikleri kaydedilir.
    let show = unsafe { RegisterWindowMessageW(SHOW_MSG_NAME) };
    if show == 0 {
        return Err(format!("RegisterWindowMessageW (göster) başarısız: {:?}", unsafe {
            GetLastError()
        }));
    }
    // SAFETY: Sabit null sonlandırmalı adla kapanış mesajı kimliği kaydedilir.
    let quit = unsafe { RegisterWindowMessageW(QUIT_MSG_NAME) };
    if quit == 0 {
        return Err(format!("RegisterWindowMessageW (kapan) başarısız: {:?}", unsafe {
            GetLastError()
        }));
    }
    SHOW_MSG.store(show, Ordering::Relaxed);
    QUIT_MSG.store(quit, Ordering::Relaxed);
    Ok((show, quit))
}

unsafe extern "system" fn instance_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let show = SHOW_MSG.load(Ordering::Relaxed);
    let quit = QUIT_MSG.load(Ordering::Relaxed);
    if show != 0 && msg == show {
        let _ = slint::invoke_from_event_loop(|| crate::with_app(|a| a.show_mode(false)));
        return LRESULT(0);
    }
    if quit != 0 && msg == quit {
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
        return LRESULT(0);
    }
    // SAFETY: İşlenmeyen mesajlar varsayılan Win32 pencere yordamına devredilir.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn create_instance_window() -> Result<HWND, String> {
    // SAFETY: Geçerli sürecin modül tutamacı alınır.
    let hmod = unsafe { GetModuleHandleW(None) }
        .map_err(|e| format!("Modül tutamacı alınamadı: {e}"))?;
    let hinst: HINSTANCE = hmod.into();

    let wc = WNDCLASSW {
        lpfnWndProc: Some(instance_wnd_proc),
        hInstance: hinst,
        lpszClassName: INSTANCE_CLASS,
        ..Default::default()
    };
    // SAFETY: `wc` yalnızca bu modül ömrü boyunca geçerli statik fonksiyon ve sınıf adı içerir.
    let atom = unsafe { RegisterClassW(&wc) };
    if atom == 0 {
        // SAFETY: `RegisterClassW` hata kodunu okumak için çağrılır.
        let err = unsafe { GetLastError() };
        return Err(format!("Tek kopya pencere sınıfı kaydedilemedi: {err:?}"));
    }

    // SAFETY: Kayıtlı sınıfla `HWND_MESSAGE` altında görünmez yalnız-mesaj penceresi oluşturulur.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            INSTANCE_CLASS,
            w!("FluxInstance"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst),
            None,
        )
    }
    .map_err(|e| format!("Tek kopya mesaj penceresi oluşturulamadı: {e}"))?;
    Ok(hwnd)
}

fn find_instance_window() -> Option<HWND> {
    // SAFETY: Yalnız-mesaj pencere hiyerarşisinde sınıf adıyla arama yapılır.
    unsafe { FindWindowExW(Some(HWND_MESSAGE), None, INSTANCE_CLASS, PCWSTR::null()) }.ok()
}

fn notify_show_running() -> Result<(), String> {
    let (show_msg, _) = register_messages()?;
    // Birincil kopya yeni açılıyorsa mesaj penceresinin oluşması için kısaca dene.
    let mut target = None;
    for attempt in 0..5 {
        if let Some(hwnd) = find_instance_window() {
            target = Some(hwnd);
            break;
        }
        if attempt < 4 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let hwnd = target.ok_or_else(|| "Çalışan Flux penceresi bulunamadı.".to_string())?;

    let mut pid: u32 = 0;
    // SAFETY: Pencerenin ait olduğu süreç kimliği sorgulanır.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != 0 {
        // SAFETY: Çalışan kopyanın pencereyi öne getirebilmesine izin verilir.
        let _ = unsafe { AllowSetForegroundWindow(pid) };
    }

    // SAFETY: Kayıtlı özel mesaj hedef yalnız-mesaj penceresine gönderilir.
    unsafe { PostMessageW(Some(hwnd), show_msg, WPARAM(0), LPARAM(0)) }
        .map_err(|e| format!("Çalışan Flux'a göster bildirimi gönderilemedi: {e}"))?;
    Ok(())
}

/// Çalışan bir Flux kopyası varsa kapan bildirimi gönderir ve en fazla 3 saniye bekler.
fn shutdown_running_and_wait() -> Result<(), String> {
    let (_, quit_msg) = register_messages()?;
    let Some(hwnd) = find_instance_window() else {
        return Ok(());
    };

    let mut pid: u32 = 0;
    // SAFETY: Pencere sahibinin PID bilgisi okunur.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };

    let proc_handle = if pid != 0 {
        // SAFETY: Sürecin kapanışını beklemek için yalnızca `PROCESS_SYNCHRONIZE` istenir.
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok()
    } else {
        None
    };

    // SAFETY: Çalışan kopyaya kapanış mesajı gönderilir.
    let post_res = unsafe { PostMessageW(Some(hwnd), quit_msg, WPARAM(0), LPARAM(0)) };
    if let Err(e) = post_res {
        if let Some(h) = proc_handle {
            // SAFETY: Açılan süreç tutamacı hata durumunda da kapatılır.
            let _ = unsafe { CloseHandle(h) };
        }
        return Err(format!("Çalışan Flux'a kapan bildirimi gönderilemedi: {e}"));
    }

    if let Some(h) = proc_handle {
        // SAFETY: Geçerli `PROCESS_SYNCHRONIZE` tutamacı üzerinde en fazla 3 sn beklenir.
        let wait = unsafe { WaitForSingleObject(h, WAIT_QUIT_MS) };
        // SAFETY: Bekleme bitince tutamak kapatılır.
        let _ = unsafe { CloseHandle(h) };
        if wait == WAIT_TIMEOUT {
            return Err("Çalışan Flux 3 saniye içinde kapanmadı.".to_string());
        }
    }
    Ok(())
}

/// Başlangıçta tek kopya mutex'ini alır; zaten varsa çalışan kopyaya göster bildirimi yollar.
pub fn acquire_single_instance(dev_flags: &[String]) -> Result<InstanceAcquire, String> {
    register_messages()?;

    // SAFETY: Yerel oturuma özgü adlandırılmış mutex oluşturulur veya mevcut olan açılır.
    let mutex = unsafe { CreateMutexW(None, false, MUTEX_NAME) }
        .map_err(|e| format!("Tek kopya mutex oluşturulamadı: {e}"))?;
    // SAFETY: `CreateMutexW` sonrası `ERROR_ALREADY_EXISTS` kontrolü yapılır.
    let last_err = unsafe { GetLastError() };

    if last_err == ERROR_ALREADY_EXISTS {
        // SAFETY: İkinci kopyada açılan tutamak derhal kapatılır.
        let _ = unsafe { CloseHandle(mutex) };
        if !dev_flags.is_empty() {
            crate::log(&format!(
                "Flux zaten çalışıyor; geliştirme parametreleri algılandı ({}), çalışan kopya gösteriliyor.",
                dev_flags.join(" ")
            ));
        }
        if let Err(err) = notify_show_running() {
            crate::log(&err);
        }
        return Ok(InstanceAcquire::AlreadyRunning);
    }

    let hwnd = match create_instance_window() {
        Ok(hwnd) => hwnd,
        Err(err) => {
            // SAFETY: Pencere açılamazsa alınan mutex serbest bırakılır.
            let _ = unsafe { CloseHandle(mutex) };
            return Err(err);
        }
    };

    Ok(InstanceAcquire::Primary(InstanceGuard { mutex, hwnd }))
}

fn create_start_menu_shortcut(target_exe: &Path, working_dir: &Path) -> Result<(), String> {
    let lnk_path = start_menu_shortcut_path()?;
    if let Some(parent) = lnk_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Başlat menüsü klasörü oluşturulamadı: {e}"))?;
    }

    let _com = ComScope::new_sta()?;
    // SAFETY: STA COM oturumu etkin; `ShellLink` örneği oluşturuluyor.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("IShellLinkW oluşturulamadı: {e}"))?;

    let exe_w = os_to_wide_null(target_exe.as_os_str());
    let dir_w = os_to_wide_null(working_dir.as_os_str());
    let lnk_w = os_to_wide_null(lnk_path.as_os_str());

    // SAFETY: `exe_w`, `dir_w` ve sabit açıklama çağrı süresince geçerli UTF-16 tamponlardır.
    unsafe {
        link.SetPath(PCWSTR::from_raw(exe_w.as_ptr()))
            .map_err(|e| format!("Kısayol hedefi ayarlanamadı: {e}"))?;
        link.SetWorkingDirectory(PCWSTR::from_raw(dir_w.as_ptr()))
            .map_err(|e| format!("Kısayol çalışma klasörü ayarlanamadı: {e}"))?;
        link.SetIconLocation(PCWSTR::from_raw(exe_w.as_ptr()), 0)
            .map_err(|e| format!("Kısayol simgesi ayarlanamadı: {e}"))?;
        link.SetDescription(w!("Flux · Alt+Space"))
            .map_err(|e| format!("Kısayol açıklaması ayarlanamadı: {e}"))?;
    }

    let persist: IPersistFile = link
        .cast()
        .map_err(|e| format!("IPersistFile arayüzü alınamadı: {e}"))?;
    // SAFETY: `lnk_w` geçerli ve null sonlandırmalı dosya yoludur.
    unsafe { persist.Save(PCWSTR::from_raw(lnk_w.as_ptr()), true) }
        .map_err(|e| format!("Başlat menüsü kısayolu kaydedilemedi: {e}"))?;

    Ok(())
}

fn remove_start_menu_shortcut() -> Result<(), String> {
    let lnk_path = start_menu_shortcut_path()?;
    match std::fs::remove_file(&lnk_path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Başlat menüsü kısayolu silinemedi: {e}")),
    }
}

fn write_uninstall_entry(target_exe: &Path, target_dir: &Path) -> Result<(), String> {
    let exe_str = target_exe.to_string_lossy();
    let dir_str = target_dir.to_string_lossy();
    let uninstall_cmd = format_uninstall_string(target_exe);
    let size_bytes = std::fs::metadata(target_exe)
        .map(|m| m.len())
        .unwrap_or(0);
    let size_kb = u32::try_from((size_bytes / 1024).max(1)).unwrap_or(u32::MAX);

    reg_set_sz(UNINSTALL_SUBKEY, w!("DisplayName"), "Flux")?;
    reg_set_sz(
        UNINSTALL_SUBKEY,
        w!("DisplayVersion"),
        env!("CARGO_PKG_VERSION"),
    )?;
    reg_set_sz(UNINSTALL_SUBKEY, w!("DisplayIcon"), &exe_str)?;
    reg_set_sz(UNINSTALL_SUBKEY, w!("InstallLocation"), &dir_str)?;
    reg_set_sz(UNINSTALL_SUBKEY, w!("UninstallString"), &uninstall_cmd)?;
    reg_set_dword(UNINSTALL_SUBKEY, w!("NoModify"), 1)?;
    reg_set_dword(UNINSTALL_SUBKEY, w!("NoRepair"), 1)?;
    reg_set_dword(UNINSTALL_SUBKEY, w!("EstimatedSize"), size_kb)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchStrategy {
    /// Kurulum yükseltilmişse Explorer kabuğu üzerinden normal yetkiyle başlat.
    UnelevatedShell,
    /// Kurulum zaten normal yetkiliyse doğrudan ayrık süreç olarak başlat.
    DirectDetached,
}

fn launch_strategy(elevated: bool) -> LaunchStrategy {
    if elevated {
        LaunchStrategy::UnelevatedShell
    } else {
        LaunchStrategy::DirectDetached
    }
}

fn spawn_detached(exe: &Path, args: &[&str]) -> Result<(), String> {
    Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW_FLAG)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Süreç başlatılamadı ({}): {e}", exe.display()))
}

fn show_message_box(title: PCWSTR, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let text_w = to_wide_null(text);
    // SAFETY: `text_w` ve sabit `title` null sonlandırmalı UTF-16 dizileridir.
    unsafe { MessageBoxW(None, PCWSTR::from_raw(text_w.as_ptr()), title, style) }
}

/// `--install` (ve varsa `--no-autostart`) akışını yürütür.
pub fn run_install(autostart: bool) -> Result<(), String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Çalışan exe yolu alınamadı: {e}"))?;
    let target_dir = install_dir()?;
    let target_exe = installed_exe_path()?;

    std::fs::create_dir_all(&target_dir)
        .map_err(|e| format!("Kurulum klasörü oluşturulamadı ({}): {e}", target_dir.display()))?;

    let same_exe = is_same_path(&current_exe, &target_exe);
    if !same_exe {
        shutdown_running_and_wait()?;
        if let Err(e) = std::fs::copy(&current_exe, &target_exe) {
            return Err(format!(
                "Dosya kopyalanamadı; hedef dosya başka bir süreç tarafından kilitlenmiş olabilir ({}): {e}",
                target_exe.display()
            ));
        }
        crate::log(&format!("Exe kopyalandı: {}", target_exe.display()));
    } else {
        crate::log("Kaynak ve hedef exe aynı; kopyalama atlandı.");
    }

    create_start_menu_shortcut(&target_exe, &target_dir)?;
    crate::log("Başlat menüsü kısayolu oluşturuldu.");

    write_uninstall_entry(&target_exe, &target_dir)?;
    crate::log("Uygulamalar listesi (Uninstall) kaydı yazıldı.");

    if autostart {
        let run_val = format_run_value(&target_exe);
        reg_set_sz(RUN_SUBKEY, RUN_VALUE_NAME, &run_val)?;
        crate::log(&format!("Otomatik başlatma (Run) yazıldı: {run_val}"));
    } else {
        crate::log("Otomatik başlatma (--no-autostart) atlandı.");
    }

    match launch_strategy(crate::win::is_elevated()) {
        LaunchStrategy::UnelevatedShell => {
            crate::win::launch_unelevated(&target_exe, "")?;
            crate::log("Kurulu Flux Explorer üzerinden normal (yükseltilmemiş) yetkiyle başlatıldı.");
        }
        LaunchStrategy::DirectDetached => {
            spawn_detached(&target_exe, &[])?;
            crate::log("Kurulu Flux doğrudan (normal yetkiyle) başlatıldı.");
        }
    }

    show_message_box(
        w!("Flux Kurulumu"),
        "Flux kuruldu · Alt+Space ile aç",
        MB_OK | MB_ICONINFORMATION,
    );
    Ok(())
}

/// `--uninstall` akışını yürütür; kurulu klasörden çalışıyorsa geçici kopya üzerinden kendini siler.
pub fn run_uninstall() -> Result<(), String> {
    let confirm = show_message_box(
        w!("Flux Kaldırma"),
        "Flux kaldırılsın mı? Notların ve ayarların %APPDATA%\\Flux içinde korunur.",
        MB_YESNO | MB_ICONQUESTION,
    );
    if confirm != IDYES {
        crate::log("Kaldırma kullanıcı tarafından iptal edildi.");
        return Ok(());
    }

    shutdown_running_and_wait()?;
    reg_delete_value(RUN_SUBKEY, RUN_VALUE_NAME)?;
    reg_delete_tree(UNINSTALL_SUBKEY)?;
    remove_start_menu_shortcut()?;
    crate::log("Kayıt defteri girdileri ve Başlat menüsü kısayolu silindi.");

    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Çalışan exe yolu alınamadı: {e}"))?;
    let target_dir = install_dir()?;
    let target_exe = installed_exe_path()?;

    if is_installed_location(&current_exe, &target_dir) {
        let temp_exe = std::env::temp_dir().join(TEMP_UNINSTALLER_NAME);
        std::fs::copy(&current_exe, &temp_exe)
            .map_err(|e| format!("Geçici kaldırıcı kopyalanamadı: {e}"))?;
        let dir_arg = target_dir.to_string_lossy().into_owned();
        spawn_detached(&temp_exe, &["--uninstall-finish", &dir_arg])?;
        crate::log(&format!(
            "Kurulu dosya kilidini aşmak için geçici kaldırıcı başlatıldı: {}",
            temp_exe.display()
        ));
        return Ok(());
    }

    if target_exe.exists() {
        std::fs::remove_file(&target_exe)
            .map_err(|e| format!("Kurulu exe silinemedi ({}): {e}", target_exe.display()))?;
    }
    if target_dir.exists() {
        if let Err(e) = std::fs::remove_dir(&target_dir) {
            crate::log(&format!(
                "Kurulum klasörü tamamen boş olmadığı için kaldırılamadı ({}): {e}",
                target_dir.display()
            ));
        }
    }

    crate::log("Flux kaldırıldı.");
    show_message_box(
        w!("Flux Kaldırma"),
        "Flux kaldırıldı. Notların ve ayarların %APPDATA%\\Flux içinde korundu.",
        MB_OK | MB_ICONINFORMATION,
    );
    Ok(())
}

/// `--uninstall-finish <klasör>`: üst kaldırma sürecinin çıkmasını bekleyip exe ve klasörü siler.
pub fn run_uninstall_finish(target_dir: &Path) -> Result<(), String> {
    let target_exe = target_dir.join("flux.exe");

    if target_exe.exists() {
        let mut last_err = None;
        for _ in 0..60 {
            match std::fs::remove_file(&target_exe) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    last_err = None;
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        if let Some(e) = last_err {
            return Err(format!(
                "Kurulu exe silinemedi ({}): {e}",
                target_exe.display()
            ));
        }
    }

    if target_dir.exists() {
        let mut dir_err = None;
        for _ in 0..10 {
            match std::fs::remove_dir(target_dir) {
                Ok(()) => {
                    dir_err = None;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    dir_err = None;
                    break;
                }
                Err(e) => {
                    dir_err = Some(e);
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        if let Some(e) = dir_err {
            crate::log(&format!(
                "Kurulum klasörü silinemedi ({}): {e}",
                target_dir.display()
            ));
        }
    }

    crate::log("Flux kaldırma tamamlandı.");
    show_message_box(
        w!("Flux Kaldırma"),
        "Flux kaldırıldı. Notların ve ayarların %APPDATA%\\Flux içinde korundu.",
        MB_OK | MB_ICONINFORMATION,
    );
    Ok(())
}

/// Sistem tepsisi menüsünden kaldırma akışını ayrı süreç olarak başlatır.
pub fn launch_uninstall_from_tray() {
    match std::env::current_exe() {
        Ok(exe) => {
            if let Err(err) = spawn_detached(&exe, &["--uninstall"]) {
                crate::log(&err);
            }
        }
        Err(err) => crate::log(&format!("Kaldırma başlatılamadı (current_exe): {err}")),
    }
}

/// Kurulum/kaldırma komut satırı eylemini çalıştırır ve hata varsa kullanıcıya bildirir.
pub fn handle_cli_action(action: &CliAction) -> Result<bool, String> {
    let result = match action {
        CliAction::Install { autostart } => {
            run_install(*autostart)?;
            true
        }
        CliAction::Uninstall => {
            run_uninstall()?;
            true
        }
        CliAction::UninstallFinish(dir) => {
            run_uninstall_finish(dir)?;
            true
        }
        CliAction::Normal | CliAction::DevFlags(_) => false,
    };
    Ok(result)
}

/// Kurulum/kaldırma hatasını günlüğe yazar ve kullanıcıya pencereyle gösterir.
pub fn report_cli_error(err: &str) {
    crate::log(err);
    show_message_box(w!("Flux Hatası"), err, MB_OK | MB_ICONERROR);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_path_wraps_spaces_without_double_quoting() {
        let spaced = Path::new(r"C:\Users\Ali Veli\AppData\Local\Programs\Flux\flux.exe");
        assert_eq!(
            quote_path(spaced),
            r#""C:\Users\Ali Veli\AppData\Local\Programs\Flux\flux.exe""#
        );
        assert_eq!(
            format_run_value(spaced),
            r#""C:\Users\Ali Veli\AppData\Local\Programs\Flux\flux.exe""#
        );
        assert_eq!(
            format_uninstall_string(spaced),
            r#""C:\Users\Ali Veli\AppData\Local\Programs\Flux\flux.exe" --uninstall"#
        );

        let already_quoted = Path::new(r#""C:\Program Files\Flux\flux.exe""#);
        assert_eq!(
            quote_path(already_quoted),
            r#""C:\Program Files\Flux\flux.exe""#
        );
    }

    #[test]
    fn parse_cli_handles_install_uninstall_and_dev_flags() {
        assert_eq!(parse_cli::<[&str; 0], &str>([]), Ok(CliAction::Normal));
        assert_eq!(
            parse_cli(["--install"]),
            Ok(CliAction::Install { autostart: true })
        );
        assert_eq!(
            parse_cli(["--install", "--no-autostart"]),
            Ok(CliAction::Install { autostart: false })
        );
        assert_eq!(
            parse_cli(["--no-autostart", "--install"]),
            Ok(CliAction::Install { autostart: false })
        );
        assert_eq!(parse_cli(["--uninstall"]), Ok(CliAction::Uninstall));
        assert_eq!(
            parse_cli([
                "--uninstall-finish",
                r"C:\Users\Test User\AppData\Local\Programs\Flux"
            ]),
            Ok(CliAction::UninstallFinish(PathBuf::from(
                r"C:\Users\Test User\AppData\Local\Programs\Flux"
            )))
        );
        assert!(parse_cli(["--uninstall-finish"]).is_err());
        assert_eq!(
            parse_cli(["--show", "--query", "notlar"]),
            Ok(CliAction::DevFlags(vec!["--show".into(), "--query".into()]))
        );
    }

    #[test]
    fn installed_location_check_is_case_insensitive_and_normalizes() {
        let dir = Path::new(r"C:\Users\Turan\AppData\Local\Programs\Flux");
        assert!(is_installed_location(
            Path::new(r"C:\USERS\turan\appdata\local\PROGRAMS\flux\Flux.EXE"),
            dir
        ));
        assert!(is_installed_location(
            Path::new(r"\\?\C:\Users\Turan\AppData\Local\Programs\Flux\flux.exe"),
            dir
        ));
        assert!(is_installed_location(
            Path::new("C:/Users/Turan/AppData/Local/Programs/Flux/flux.exe"),
            Path::new(r"C:\Users\Turan\AppData\Local\Programs\Flux\")
        ));
        assert!(!is_installed_location(
            Path::new(r"C:\Users\Turan\Desktop\flux.exe"),
            dir
        ));
        assert!(!is_installed_location(
            Path::new(r"C:\Users\Turan\AppData\Local\Programs\Flux\alt\flux.exe"),
            dir
        ));
    }

    #[test]
    fn launch_strategy_prefers_unelevated_only_when_elevated() {
        assert_eq!(launch_strategy(true), LaunchStrategy::UnelevatedShell);
        assert_eq!(launch_strategy(false), LaunchStrategy::DirectDetached);
    }
}
