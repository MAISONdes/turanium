//! Windows'a özgü pencere ayarları.

use slint::winit_030::winit;
use winit::dpi::PhysicalPosition;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};

/// Pencereyi imlecin bulunduğu monitörde yatayda ortalar, dikeyde üstten
/// %25'e koyar ve Windows 11'in yuvarlak köşe + gölgesini açar.
pub fn place_and_style(w: &Window) {
    if let Some(monitor) = w.current_monitor().or_else(|| w.primary_monitor()) {
        let m_pos = monitor.position();
        let m_size = monitor.size();
        let size = w.outer_size();
        let x = m_pos.x + (m_size.width as i32 - size.width as i32) / 2;
        let y = m_pos.y + m_size.height as i32 / 4;
        w.set_outer_position(PhysicalPosition::new(x, y));
    }

    if let Ok(handle) = w.window_handle() {
        if let RawWindowHandle::Win32(h) = handle.as_raw() {
            let hwnd = HWND(h.hwnd.get() as *mut _);
            let pref = DWMWCP_ROUND;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &pref as *const _ as *const _,
                    std::mem::size_of_val(&pref) as u32,
                );
            }
        }
    }
}

/// Bir dosyayı, kısayolu ya da URL'yi varsayılan uygulamasıyla açar
/// (Başlat menüsünden ya da Çalıştır'dan açmakla aynı yol).
pub fn shell_open(target: &str) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    let file = HSTRING::from(target);
    let result = unsafe {
        ShellExecuteW(None, w!("open"), &file, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
    };
    // ShellExecuteW 32'den büyük bir değer döndürürse başarılıdır.
    let code = result.0 as isize;
    if code > 32 { Ok(()) } else { Err(format!("ShellExecuteW hata kodu {code}: {target}")) }
}

const APPS_FOLDER_PREFIX: &str = "shell:AppsFolder\\";
const TERMINAL_AUMID_PREFIX: &str = "Microsoft.WindowsTerminal";

/// `ShellExecuteExW` (`runas`) ile hedefi tek sefer yönetici olarak çalıştırmayı dener.
/// Dönüş: `Ok(true)` açıldı, `Ok(false)` kullanıcı UAC penceresini iptal etti (`ERROR_CANCELLED`).
fn shell_execute_admin_once(target: &str) -> Result<bool, String> {
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::UI::Shell::{SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    let file = HSTRING::from(target);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    // SAFETY: `sei` geçerli boyutta başlatılmıştır ve `file` ile `w!("runas")` çağrı boyunca yaşar.
    match unsafe { ShellExecuteExW(&mut sei) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(false),
        Err(e) => Err(format!("ShellExecuteExW runas hatası ({target}): {e}")),
    }
}

/// Store uygulaması (`shell:AppsFolder\<AUMID>`) doğrudan `runas` ile açılamazsa
/// kullanılacak yedek yürütülebilir dosya yolunu hesaplar (yalnızca Windows Terminal için).
fn admin_fallback_path(target: &str, local_app_data: Option<&std::ffi::OsStr>) -> Option<std::path::PathBuf> {
    let prefix = target.get(..APPS_FOLDER_PREFIX.len())?;
    if !prefix.eq_ignore_ascii_case(APPS_FOLDER_PREFIX) {
        return None;
    }
    let aumid = &target[APPS_FOLDER_PREFIX.len()..];
    if !aumid.starts_with(TERMINAL_AUMID_PREFIX) {
        return None;
    }
    let base = local_app_data?;
    if base.is_empty() {
        return None;
    }
    Some(
        std::path::Path::new(base)
            .join("Microsoft")
            .join("WindowsApps")
            .join("wt.exe"),
    )
}

/// Store uygulaması doğrudan `runas` ile açılamazsa mevcut yedek `wt.exe` yolunu döndürür.
pub fn admin_fallback_for(target: &str) -> Option<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA");
    admin_fallback_path(target, local.as_deref()).filter(|p| p.is_file())
}

/// Hedefi yönetici olarak (`runas`) açar.
/// Dönüş: `Ok(true)` açıldı, `Ok(false)` kullanıcı UAC onayını iptal etti.
pub fn shell_open_admin(target: &str) -> Result<bool, String> {
    match shell_execute_admin_once(target) {
        Ok(opened) => Ok(opened),
        Err(err) => {
            if let Some(fallback) = admin_fallback_for(target)
                && let Some(fallback_str) = fallback.to_str()
            {
                return shell_execute_admin_once(fallback_str);
            }
            Err(err)
        }
    }
}

/// Şu an öndeki pencere (Flux açılmadan önce kullanıcının çalıştığı yer).
pub fn foreground_window() -> isize {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    unsafe { GetForegroundWindow().0 as isize }
}

/// Önceki pencereyi öne getir.
pub fn focus_window(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    if hwnd != 0 {
        unsafe {
            let _ = SetForegroundWindow(HWND(hwnd as *mut _));
        }
    }
}

/// Öndeki pencereye Ctrl+V gönder.
pub fn send_paste() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VIRTUAL_KEY, VK_CONTROL, VK_V,
    };
    fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    ..Default::default()
                },
            },
        }
    }
    let inputs = [key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)];
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Gizlenince kullanılmayan sayfaları Windows'a geri ver.
pub fn trim_working_set() {
    unsafe extern "system" {
        fn K32EmptyWorkingSet(process: *mut core::ffi::c_void) -> i32;
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
    }
    unsafe {
        K32EmptyWorkingSet(GetCurrentProcess());
    }
}

/// Hedefi `ShellExecuteExW` (`SEE_MASK_NOCLOSEPROCESS`) ile açar ve yeni bir süreç
/// başlatıldıysa süreç kimliğini (PID) döndürür.
pub fn shell_open_with_pid(target: &str) -> Result<Option<u32>, String> {
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    unsafe extern "system" {
        fn GetProcessId(process: *mut core::ffi::c_void) -> u32;
    }

    let file = HSTRING::from(target);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    // SAFETY: `sei` geçerli boyutta başlatılmıştır ve `file` ile `w!("open")` çağrı boyunca yaşar.
    unsafe { ShellExecuteExW(&mut sei) }.map_err(|e| format!("ShellExecuteExW hatası ({target}): {e}"))?;

    if !sei.hProcess.0.is_null() && sei.hProcess != INVALID_HANDLE_VALUE {
        // SAFETY: `sei.hProcess` ShellExecuteExW tarafından verilen geçerli bir süreç tutamacıdır.
        let pid = unsafe { GetProcessId(sei.hProcess.0) };
        // SAFETY: `sei.hProcess` geçerli ve henüz kapatılmamış bir tutamactır.
        let _ = unsafe { CloseHandle(sei.hProcess) };
        return Ok((pid != 0).then_some(pid));
    }
    Ok(None)
}

/// Verilen süreç kimliğine (`pid`) ait ilk görünür üst düzey pencereyi arar.
pub fn find_window_by_pid(pid: u32) -> Option<isize> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowRect, GetWindowThreadProcessId,
        IsWindowVisible,
    };
    use windows::core::BOOL;

    if pid == 0 {
        return None;
    }

    struct Search {
        pid: u32,
        found: isize,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam`, EnumWindows çağrısı süresince yığında yaşayan `Search` işaretçisidir.
        let state = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut win_pid = 0u32;
        // SAFETY: `hwnd` EnumWindows tarafından iletilen geçerli bir pencere tutamacıdır.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
        }
        if win_pid != state.pid {
            return true.into();
        }
        // SAFETY: `hwnd` geçerli bir pencere tutamacıdır.
        if unsafe { !IsWindowVisible(hwnd).as_bool() } {
            return true.into();
        }
        // SAFETY: `hwnd` geçerli bir pencere tutamacıdır.
        if let Ok(owner) = unsafe { GetWindow(hwnd, GW_OWNER) }
            && !owner.0.is_null()
        {
            return true.into();
        }
        let mut rect = RECT::default();
        // SAFETY: `hwnd` geçerlidir ve `rect` yerel bir `RECT` yapısıdır.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err()
            || rect.right <= rect.left
            || rect.bottom <= rect.top
        {
            return true.into();
        }
        let raw = hwnd.0 as isize;
        if crate::winmgmt::is_valid_target(raw) {
            state.found = raw;
            return false.into();
        }
        true.into()
    }

    let mut state = Search { pid, found: 0 };
    // SAFETY: `state` EnumWindows tamamlanana kadar yığında geçerlidir.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut state as *mut _ as isize)) };
    (state.found != 0).then_some(state.found)
}

/// Dosyanın bulunduğu klasörü Windows Gezgini'nde dosya seçili olarak açar.
pub fn shell_select(path: &str) -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    let args = HSTRING::from(format!("/select,\"{path}\""));
    // SAFETY: sabit `explorer.exe` ve geçerli `HSTRING` argümanı `ShellExecuteW` çağrısı boyunca yaşar.
    let result = unsafe {
        ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, PCWSTR::null(), SW_SHOWNORMAL)
    };
    let code = result.0 as isize;
    if code > 32 { Ok(()) } else { Err(format!("Gezgin açılamadı ({code}): {path}")) }
}

/// Verilen süreç kimliğinin (PID) yürütülebilir dosya adı gövdesini (küçük harf) döndürür.
fn process_image_stem(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::PWSTR;

    if pid == 0 {
        return None;
    }
    // SAFETY: yalnızca sınırlı sorgu erişimiyle süreç tutamacı açılır ve aşağıda kapatılır.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `handle` geçerli ve `buf`/`len` yerel yığında ayrılmıştır.
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
    };
    // SAFETY: `handle` henüz kapatılmamış geçerli bir süreç tutamacıdır.
    let _ = unsafe { CloseHandle(handle) };
    if ok.is_err() || len == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    std::path::Path::new(&path)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
}

fn enum_windows_by_exe_stem(
    stem: &str,
    excluded: Option<&std::collections::HashSet<isize>>,
    stop_on_first: bool,
) -> Vec<isize> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowRect, GetWindowThreadProcessId,
        IsWindowVisible,
    };
    use windows::core::BOOL;

    let stem = stem.trim().to_ascii_lowercase();
    if stem.is_empty() {
        return Vec::new();
    }

    struct Search<'a> {
        stem: String,
        excluded: Option<&'a std::collections::HashSet<isize>>,
        stop_on_first: bool,
        found: Vec<isize>,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam`, EnumWindows çağrısı süresince yığında yaşayan `Search` işaretçisidir.
        let state = unsafe { &mut *(lparam.0 as *mut Search<'_>) };
        let raw = hwnd.0 as isize;
        if state.excluded.is_some_and(|ex| ex.contains(&raw)) {
            return true.into();
        }
        // SAFETY: `hwnd` EnumWindows tarafından iletilen geçerli bir pencere tutamacıdır.
        if unsafe { !IsWindowVisible(hwnd).as_bool() } {
            return true.into();
        }
        // SAFETY: `hwnd` geçerli bir pencere tutamacıdır.
        if let Ok(owner) = unsafe { GetWindow(hwnd, GW_OWNER) }
            && !owner.0.is_null()
        {
            return true.into();
        }
        let mut rect = RECT::default();
        // SAFETY: `hwnd` geçerlidir ve `rect` yerel bir `RECT` yapısıdır.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err()
            || rect.right <= rect.left
            || rect.bottom <= rect.top
        {
            return true.into();
        }
        if !crate::winmgmt::is_valid_target(raw) {
            return true.into();
        }
        let mut win_pid = 0u32;
        // SAFETY: `hwnd` geçerli bir pencere tutamacıdır.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
        }
        if process_image_stem(win_pid).as_deref() == Some(state.stem.as_str()) {
            state.found.push(raw);
            if state.stop_on_first {
                return false.into();
            }
        }
        true.into()
    }

    let mut state = Search { stem, excluded, stop_on_first, found: Vec::new() };
    // SAFETY: `state` EnumWindows tamamlanana kadar yığında geçerlidir.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&mut state as *mut _ as isize)) };
    state.found
}

/// Verilen `.exe` gövdesine sahip mevcut geçerli üst düzey pencerelerin tutamaç kümesini döndürür.
pub fn existing_windows_by_exe_stem(stem: &str) -> std::collections::HashSet<isize> {
    enum_windows_by_exe_stem(stem, None, false).into_iter().collect()
}

/// `excluded` kümesi dışındaki, süreç görüntü adı gövdesi `stem` ile eşleşen ilk geçerli üst düzey pencereyi arar.
pub fn find_window_by_exe_stem(
    stem: &str,
    excluded: &std::collections::HashSet<isize>,
) -> Option<isize> {
    enum_windows_by_exe_stem(stem, Some(excluded), true).into_iter().next()
}

/// Mevcut sürecin yükseltilmiş (yönetici) yetkiyle çalışıp çalışmadığını döndürür.
/// Belirteç sorgusu başarısız olursa güvenli varsayılan olarak `false` döner.
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            // SAFETY: Açılan süreç belirteci tutamacı kapsam çıkışında kapatılır.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    let mut token = HANDLE::default();
    // SAFETY: `GetCurrentProcess()` sözde tutamacı ve yerel `token` değişkeni geçerlidir.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let _guard = HandleGuard(token);

    let mut elevation = TOKEN_ELEVATION::default();
    let mut ret_len = 0u32;
    let size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
    // SAFETY: `token` geçerlidir; `elevation` `TOKEN_ELEVATION` boyutunda yığın tamponudur.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size,
            &mut ret_len,
        )
    };
    ok.is_ok() && elevation.TokenIsElevated != 0
}

/// Hedef programı Explorer'ın normal (yükseltilmemiş) yetki bağlamında başlatır.
///
/// Önce Raymond Chen'in `IShellWindows` masaüstü kabuğu yöntemini dener; başarısız olursa
/// `explorer.exe <exe>` yedeğine düşer (yedek yöntem `args` parametresini iletemez).
pub fn launch_unelevated(exe: &std::path::Path, args: &str) -> Result<(), String> {
    match launch_unelevated_via_shell(exe, args) {
        Ok(()) => Ok(()),
        Err(shell_err) => launch_unelevated_via_explorer(exe).map_err(|fallback_err| {
            format!("Normal yetkiyle başlatma başarısız ({shell_err}; yedek: {fallback_err})")
        }),
    }
}

fn launch_unelevated_via_shell(exe: &std::path::Path, args: &str) -> Result<(), String> {
    use std::mem::ManuallyDrop;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IDispatch, IServiceProvider,
    };
    use windows::Win32::System::Variant::{
        VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BSTR, VT_I4, VariantClear,
    };
    use windows::Win32::UI::Shell::{
        IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellView, IShellWindows,
        SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{BSTR, Interface};

    struct ComScope {
        uninit: bool,
    }
    impl ComScope {
        fn enter_sta() -> Result<Self, String> {
            // SAFETY: Bu iş parçacığında STA COM oturumu başlatılır; kapsam sonunda kapatılır.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr.is_ok() {
                Ok(Self { uninit: true })
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self { uninit: false })
            } else {
                Err(format!("COM başlatılamadı: {hr:?}"))
            }
        }
    }
    impl Drop for ComScope {
        fn drop(&mut self) {
            if self.uninit {
                // SAFETY: Başarılı `CoInitializeEx` çağrısını dengeler.
                unsafe { CoUninitialize() };
            }
        }
    }

    struct OwnedVariant(VARIANT);
    impl OwnedVariant {
        fn empty() -> Self {
            Self(VARIANT::default())
        }
        fn from_bstr(s: &str) -> Self {
            Self(VARIANT {
                Anonymous: VARIANT_0 {
                    Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                        vt: VT_BSTR,
                        Anonymous: VARIANT_0_0_0 {
                            bstrVal: ManuallyDrop::new(BSTR::from(s)),
                        },
                        ..Default::default()
                    }),
                },
            })
        }
        fn from_i32(val: i32) -> Self {
            Self(VARIANT {
                Anonymous: VARIANT_0 {
                    Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                        vt: VT_I4,
                        Anonymous: VARIANT_0_0_0 { lVal: val },
                        ..Default::default()
                    }),
                },
            })
        }
    }
    impl Drop for OwnedVariant {
        fn drop(&mut self) {
            // SAFETY: `self.0` geçerli bir `VARIANT` yapısıdır; iç kaynakları serbest bırakılır.
            let _ = unsafe { VariantClear(&mut self.0) };
        }
    }

    let _com = ComScope::enter_sta()?;

    // SAFETY: COM başlatıldı; `ShellWindows` yerel Explorer sunucusundan istenir.
    let shell_windows: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| format!("IShellWindows oluşturulamadı: {e}"))?;

    let loc = OwnedVariant::empty();
    let root = OwnedVariant::empty();
    let mut hwnd = 0i32;
    // SAFETY: `loc`, `root` ve `hwnd` çağrı boyunca geçerlidir.
    let desktop_disp: IDispatch = unsafe {
        shell_windows.FindWindowSW(
            &loc.0,
            &root.0,
            SWC_DESKTOP,
            &mut hwnd,
            SWFO_NEEDDISPATCH,
        )
    }
    .map_err(|e| format!("Masaüstü penceresi bulunamadı (FindWindowSW): {e}"))?;

    let sp: IServiceProvider = desktop_disp
        .cast()
        .map_err(|e| format!("IServiceProvider alınamadı: {e}"))?;
    // SAFETY: `SID_STopLevelBrowser` sabit geçerli GUID'dir.
    let browser: IShellBrowser = unsafe { sp.QueryService(&SID_STopLevelBrowser) }
        .map_err(|e| format!("IShellBrowser alınamadı: {e}"))?;
    // SAFETY: Geçerli `IShellBrowser` üzerinden etkin masaüstü görünümü istenir.
    let view: IShellView = unsafe { browser.QueryActiveShellView() }
        .map_err(|e| format!("IShellView alınamadı: {e}"))?;
    // SAFETY: Masaüstü arka plan nesnesinin `IDispatch` arayüzü alınır.
    let view_disp: IDispatch = unsafe { view.GetItemObject(SVGIO_BACKGROUND) }
        .map_err(|e| format!("Masaüstü görünüm nesnesi alınamadı: {e}"))?;
    let folder_view: IShellFolderViewDual = view_disp
        .cast()
        .map_err(|e| format!("IShellFolderViewDual alınamadı: {e}"))?;
    // SAFETY: Masaüstü klasör görünümünden Explorer `Application` nesnesi alınır.
    let app_disp: IDispatch = unsafe { folder_view.Application() }
        .map_err(|e| format!("Shell Application alınamadı: {e}"))?;
    let shell: IShellDispatch2 = app_disp
        .cast()
        .map_err(|e| format!("IShellDispatch2 alınamadı: {e}"))?;

    let file = BSTR::from(exe.to_string_lossy().as_ref());
    let v_args = if args.is_empty() {
        OwnedVariant::empty()
    } else {
        OwnedVariant::from_bstr(args)
    };
    let v_dir = match exe.parent().and_then(|p| p.to_str()).filter(|s| !s.is_empty()) {
        Some(dir) => OwnedVariant::from_bstr(dir),
        None => OwnedVariant::empty(),
    };
    let v_op = OwnedVariant::from_bstr("open");
    let v_show = OwnedVariant::from_i32(SW_SHOWNORMAL.0);

    // SAFETY: Tüm `BSTR` ve `VARIANT` parametreleri çağrı süresince geçerlidir.
    unsafe { shell.ShellExecute(&file, &v_args.0, &v_dir.0, &v_op.0, &v_show.0) }
        .map_err(|e| format!("IShellDispatch2::ShellExecute hatası: {e}"))
}

fn launch_unelevated_via_explorer(exe: &std::path::Path) -> Result<(), String> {
    // Not: `explorer.exe <exe>` yedek yolu komut satırı argümanı iletemez;
    // kurulu Flux parametresiz başlatıldığı için bu durum sorun oluşturmaz.
    std::process::Command::new("explorer.exe")
        .arg(exe)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("explorer.exe başlatılamadı ({}): {e}", exe.display()))
}

#[cfg(test)]
mod tests {
    use super::admin_fallback_path;
    use std::ffi::OsStr;
    use std::path::PathBuf;

    #[test]
    fn terminal_aumid_selects_wt_exe_fallback() {
        let local = OsStr::new(r"C:\Users\Test\AppData\Local");
        let expected = PathBuf::from(r"C:\Users\Test\AppData\Local\Microsoft\WindowsApps\wt.exe");

        assert_eq!(
            admin_fallback_path(
                r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
                Some(local),
            ),
            Some(expected.clone())
        );
        assert_eq!(
            admin_fallback_path(
                r"shell:AppsFolder\Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe!App",
                Some(local),
            ),
            Some(expected.clone())
        );
        assert_eq!(
            admin_fallback_path(
                r"SHELL:APPSFOLDER\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
                Some(local),
            ),
            Some(expected)
        );
    }

    #[test]
    fn non_terminal_or_non_store_has_no_fallback() {
        let local = OsStr::new(r"C:\Users\Test\AppData\Local");

        assert_eq!(
            admin_fallback_path(
                r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
                Some(local),
            ),
            None
        );
        assert_eq!(admin_fallback_path(r"C:\Windows\System32\cmd.exe", Some(local)), None);
        assert_eq!(
            admin_fallback_path(
                r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
                None,
            ),
            None
        );
        assert_eq!(
            admin_fallback_path(
                r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
                Some(OsStr::new("")),
            ),
            None
        );
    }
}
