//! The apps Windows knows and icons for results, read on a thread of their
//! own; and showing a file in its folder.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::Threading::GetProcessId;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC,
    SEE_MASK_NOCLOSEPROCESS, SHCreateItemFromParsingName, SHELLEXECUTEINFOW, SHGetIDListFromObject,
    SHOpenFolderAndSelectItems, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, Result, w};

use super::{AppItem, News, Target};
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::taskbar::icons::icon_pixels;
use crate::taskbar::pins::{launch_app, program_of_app, valid_app_id};

enum Ask {
    Apps,
    Icon { of: String, px: i32 },
}

/// Answers with `News::Apps` and `News::Icon`.
pub struct Shell(Sender<Ask>);

impl Shell {
    pub fn start(tx: EventSender) -> Shell {
        let (ask, asked) = channel();
        let spawned = std::thread::Builder::new().name("search-shell".into()).spawn(move || run(&asked, &tx));
        if let Err(e) = spawned {
            log::debug(&format!("app search thread failed: {e}"));
        }
        Shell(ask)
    }

    pub fn apps(&self) {
        let _ = self.0.send(Ask::Apps);
    }

    pub fn icon(&self, of: &str, px: i32) {
        let _ = self.0.send(Ask::Icon { of: of.into(), px });
    }
}

/// Keeps STA COM initialised for the current scope and balances with
/// `CoUninitialize` only when `CoInitializeEx` succeeded.
struct StaCom(bool);

impl StaCom {
    fn enter() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for StaCom {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn run(asked: &Receiver<Ask>, tx: &EventSender) {
    let _com = StaCom::enter();
    while let Ok(ask) = asked.recv() {
        match ask {
            Ask::Apps => match apps() {
                Ok(list) => tx.send(AppEvent::Search(News::Apps(list))),
                Err(e) => log::debug(&format!("listing apps failed: {e}")),
            },
            // Without an icon the row keeps its plain glyph.
            Ask::Icon { of, px } => {
                if let Ok((w, h, pixels)) = icon_pixels(&of, px) {
                    tx.send(AppEvent::Search(News::Icon { of, size: (w, h), pixels }));
                }
            }
        }
    }
}

fn name_of(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe {
        let p = item.GetDisplayName(kind).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

/// Every app in Windows' Applications folder (what Start lists).
fn apps() -> Result<Vec<AppItem>> {
    let mut out = Vec::new();
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            let mut got = 0;
            items.Next(&mut next, Some(&mut got))?;
            let Some(item) = next[0].take().filter(|_| got == 1) else { break };
            let both = (name_of(&item, SIGDN_NORMALDISPLAY), name_of(&item, SIGDN_PARENTRELATIVEPARSING));
            if let (Some(name), Some(id)) = both {
                if valid_app_id(&id) {
                    out.push(AppItem { name, id });
                }
            }
        }
    }
    Ok(out)
}

/// The apps Windows lists, as (name, AppUserModelID); none if they can't
/// be read. Call with COM started on this thread.
pub fn app_list() -> Vec<(String, String)> {
    match apps() {
        Ok(list) => list.into_iter().map(|a| (a.name, a.id)).collect(),
        Err(e) => {
            log::debug(&format!("listing apps failed: {e}"));
            Vec::new()
        }
    }
}

/// Spawns a background thread with STA COM initialised for Win32 Shell APIs
/// (`ShellExecuteExW`, `SHOpenFolderAndSelectItems`, etc.).
pub fn spawn_sta(name: &str, f: impl FnOnce() + Send + 'static) {
    let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
        let _com = StaCom::enter();
        f();
    });
    if let Err(e) = spawned {
        log::debug(&format!("{name} thread failed: {e}"));
    }
}

/// Opens the folder `path` is in, with it selected. Returns `false` on error.
pub fn show_in_folder(path: &str) -> bool {
    let shown = || -> Result<()> {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            let list = SHGetIDListFromObject(&item)?;
            let done = SHOpenFolderAndSelectItems(list, None, 0);
            CoTaskMemFree(Some(list as *const _));
            done
        }
    };
    match shown() {
        Ok(()) => true,
        Err(e) => {
            log::debug(&format!("showing a file in its folder failed: {e}"));
            false
        }
    }
}

const APPS_FOLDER_PREFIX: &str = "shell:AppsFolder\\";
const TERMINAL_AUMID_PREFIX: &str = "Microsoft.WindowsTerminal";

/// Result of launching a target elevated via UAC (`runas`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminOutcome {
    Opened,
    /// User declined the UAC prompt (`ERROR_CANCELLED`).
    Cancelled,
    Failed,
}

/// Returns the target string when `t` can be launched as administrator
/// (an installed app, or an `.exe`/`.lnk` file).
pub fn admin_target(t: &Target) -> Option<String> {
    match t {
        Target::App(id) if valid_app_id(id) => Some(format!("{APPS_FOLDER_PREFIX}{id}")),
        Target::File(path) if is_elevatable_file(path) => Some(path.clone()),
        _ => None,
    }
}

fn is_elevatable_file(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("lnk"))
}

/// Computes the `wt.exe` fallback path for Windows Terminal when a Store app
/// cannot be launched directly via `runas`.
pub(crate) fn admin_fallback_path(target: &str, local_app_data: Option<&OsStr>) -> Option<PathBuf> {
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
    Some(Path::new(base).join("Microsoft").join("WindowsApps").join("wt.exe"))
}

/// Returns the existing `wt.exe` fallback path for Windows Terminal, if present.
pub fn admin_fallback_for(target: &str) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA");
    admin_fallback_path(target, local.as_deref()).filter(|p| p.is_file())
}

fn shell_execute_admin_once(target: &str) -> AdminOutcome {
    let file = HSTRING::from(target);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Keep the call synchronous so launching does not drop when the worker thread exits.
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut sei) } {
        Ok(()) => AdminOutcome::Opened,
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => AdminOutcome::Cancelled,
        Err(e) => {
            log::debug(&format!("runas failed for {target}: {e}"));
            AdminOutcome::Failed
        }
    }
}

/// Opens a file, folder, program, URL or `shell:AppsFolder\<id>` via
/// `ShellExecuteExW` without UI error popups. Call from a worker thread.
pub fn open_target(target: &str) -> bool {
    let target = target.trim();
    if target.is_empty() || target.chars().any(char::is_control) {
        return false;
    }
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    if let Some(head) = target.get(..APPS_FOLDER_PREFIX.len())
        && head.eq_ignore_ascii_case(APPS_FOLDER_PREFIX)
    {
        let id = &target[APPS_FOLDER_PREFIX.len()..];
        if !valid_app_id(id) {
            log::debug(&format!("invalid app id skipped: {target}"));
            return false;
        }
        let ok = launch_app(id);
        if !ok {
            log::debug(&format!("opening app failed: {target}"));
        }
        return ok;
    }
    let file = HSTRING::from(target);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Keep the call synchronous so launching does not drop when the worker thread exits.
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut sei) } {
        Ok(()) => true,
        Err(e) => {
            log::debug(&format!("opening target failed ({target}): {e}"));
            false
        }
    }
}

fn pid_from_handle(handle: HANDLE) -> Option<u32> {
    if handle.0.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let pid = unsafe { GetProcessId(handle) };
    unsafe {
        let _ = CloseHandle(handle);
    }
    (pid != 0).then_some(pid)
}

fn shell_execute_open_pid(target: &str) -> (bool, Option<u32>) {
    let file = HSTRING::from(target);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut sei) } {
        Ok(()) => (true, pid_from_handle(sei.hProcess)),
        Err(e) => {
            log::debug(&format!("opening target failed: {e}"));
            (false, None)
        }
    }
}

fn invoke_item_with_pid(parsing: &str) -> (bool, Option<u32>) {
    unsafe {
        let item: Result<IShellItem> = SHCreateItemFromParsingName(&HSTRING::from(parsing), None);
        let Ok(item) = item else { return (false, None) };
        let Ok(pidl) = SHGetIDListFromObject(&item) else { return (false, None) };
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
            lpIDList: pidl.cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let ok = ShellExecuteExW(&mut sei).is_ok();
        CoTaskMemFree(Some(pidl as *const _));
        let pid = if ok { pid_from_handle(sei.hProcess) } else { None };
        if !ok {
            log::debug("opening app item failed");
        }
        (ok, pid)
    }
}

/// Opens a target with `SEE_MASK_NOCLOSEPROCESS` and returns `(opened, pid)`.
/// Targets that hand off to an existing process (such as URLs) return `(true, None)`.
pub fn open_target_with_pid(target: &str) -> (bool, Option<u32>) {
    let target = target.trim();
    if target.is_empty() || target.chars().any(char::is_control) {
        return (false, None);
    }
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    if let Some(head) = target.get(..APPS_FOLDER_PREFIX.len())
        && head.eq_ignore_ascii_case(APPS_FOLDER_PREFIX)
    {
        let id = &target[APPS_FOLDER_PREFIX.len()..];
        if !valid_app_id(id) {
            log::debug("invalid app id skipped");
            return (false, None);
        }
        // Invoke via shell:AppsFolder (same path as open_target / launch_app) so shortcut
        // arguments and working directories are kept; PID is returned when Windows gives one.
        return invoke_item_with_pid(&format!("{APPS_FOLDER_PREFIX}{id}"));
    }
    shell_execute_open_pid(target)
}

/// Launches an app or `.exe`/`.lnk` file as administrator (`runas`).
/// Initialises STA COM for the call and balances `CoUninitialize` on exit.
pub fn open_admin(t: &Target) -> AdminOutcome {
    let Some(target) = admin_target(t) else { return AdminOutcome::Failed };
    let _com = StaCom::enter();
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    // Desktop apps from shell:AppsFolder elevate reliably via their resolved executable.
    if let Target::App(id) = t
        && let Some(exe) = program_of_app(id).filter(|p| Path::new(p).is_file())
    {
        match shell_execute_admin_once(&exe) {
            AdminOutcome::Failed => {}
            outcome => return outcome,
        }
    }
    match shell_execute_admin_once(&target) {
        AdminOutcome::Failed => {
            if let Some(fallback) = admin_fallback_for(&target)
                && let Some(fallback_str) = fallback.to_str()
            {
                return shell_execute_admin_once(fallback_str);
            }
            AdminOutcome::Failed
        }
        outcome => outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_aumid_selects_wt_exe_fallback() {
        let local = OsStr::new(r"C:\Users\Test\AppData\Local");
        let expected = PathBuf::from(r"C:\Users\Test\AppData\Local\Microsoft\WindowsApps\wt.exe");

        assert_eq!(
            admin_fallback_path(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", Some(local)),
            Some(expected.clone())
        );
        assert_eq!(
            admin_fallback_path(r"shell:AppsFolder\Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe!App", Some(local)),
            Some(expected.clone())
        );
        assert_eq!(
            admin_fallback_path(r"SHELL:APPSFOLDER\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", Some(local)),
            Some(expected)
        );
    }

    #[test]
    fn non_terminal_or_non_store_has_no_fallback() {
        let local = OsStr::new(r"C:\Users\Test\AppData\Local");

        assert_eq!(admin_fallback_path(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", Some(local)), None);
        assert_eq!(admin_fallback_path(r"C:\Windows\System32\cmd.exe", Some(local)), None);
        assert_eq!(admin_fallback_path(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", None), None);
        assert_eq!(
            admin_fallback_path(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", Some(OsStr::new(""))),
            None
        );
    }

    #[test]
    fn only_apps_and_exe_or_lnk_files_can_run_as_administrator() {
        assert_eq!(
            admin_target(&Target::App("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into())).as_deref(),
            Some(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
        );
        assert_eq!(admin_target(&Target::File(r"C:\Windows\System32\cmd.exe".into())).as_deref(), Some(r"C:\Windows\System32\cmd.exe"));
        assert_eq!(admin_target(&Target::File(r"C:\Users\me\App.LNK".into())).as_deref(), Some(r"C:\Users\me\App.LNK"));
        assert_eq!(admin_target(&Target::File(r"C:\Users\me\notes.txt".into())), None);
        assert_eq!(admin_target(&Target::File(r"C:\Users\Public".into())), None);
        assert_eq!(admin_target(&Target::Link("https://github.com".into())), None);
        assert_eq!(admin_target(&Target::Page("ms-settings:display")), None);
        assert_eq!(admin_target(&Target::Web("rust".into())), None);
        assert_eq!(admin_target(&Target::Answer("3".into())), None);
        assert_eq!(admin_target(&Target::Command(super::super::commands::Command::ToggleMute)), None);
        assert_eq!(admin_target(&Target::App("bad|id%".into())), None);
    }

    #[test]
    fn cancelling_the_uac_prompt_is_its_own_outcome() {
        // ShellExecuteExW reports a declined prompt as HRESULT_FROM_WIN32(ERROR_CANCELLED).
        assert_eq!(ERROR_CANCELLED.to_hresult().0 as u32, 0x8007_04C7);
        assert_ne!(AdminOutcome::Cancelled, AdminOutcome::Failed);
    }

    /// Live check (run with --ignored): Windows lists its apps. Counts only.
    #[test]
    #[ignore]
    fn apps_are_listed_on_this_pc() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let t = std::time::Instant::now();
        let list = apps().expect("apps");
        println!("{} apps in {} ms", list.len(), t.elapsed().as_millis());
        assert!(list.len() > 10);
    }
}
