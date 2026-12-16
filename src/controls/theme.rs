//! Windows' dark/light theme switch: reads and writes the Personalize
//! registry values and broadcasts `WM_SETTINGCHANGE` so open apps follow.

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};
use windows::core::{PCWSTR, w};

use super::registry;

const PERSONALIZE_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const APPS_LIGHT: PCWSTR = w!("AppsUseLightTheme");
const SYSTEM_LIGHT: PCWSTR = w!("SystemUsesLightTheme");

/// Registry DWORD value to light-theme flag (`0` or missing is dark).
pub fn light_from_dword(v: Option<u32>) -> bool {
    v.is_some_and(|v| v != 0)
}

/// Whether dark mode is on for a light-theme registry flag (the Quick Controls
/// tile is lit while dark mode is active).
pub fn is_dark(light: bool) -> bool {
    !light
}

/// Target light-theme flag for a desired dark-mode switch value.
pub fn light_for_dark(dark: bool) -> bool {
    !dark
}

/// Reads whether Windows apps currently use the light theme.
pub fn read_light_theme() -> bool {
    light_from_dword(registry::read_number(PERSONALIZE_KEY, APPS_LIGHT))
}

/// Whether Windows uses dark mode; `None` when it can't be read, so the
/// tile shows grey instead of guessing.
pub fn read_dark() -> Option<bool> {
    registry::read_number(PERSONALIZE_KEY, APPS_LIGHT).map(|v| is_dark(v != 0))
}

/// Switches Windows app and system themes and notifies open windows.
/// Run on a worker thread: the broadcast may wait up to a second per hung window.
pub fn set_light_theme(light: bool) -> Result<(), String> {
    let v = u32::from(light);
    registry::write_number(PERSONALIZE_KEY, APPS_LIGHT, v)?;
    registry::write_number(PERSONALIZE_KEY, SYSTEM_LIGHT, v)?;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(w!("ImmersiveColorSet").as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
    Ok(())
}

/// Turns Windows dark mode on or off.
pub fn set_dark(dark: bool) -> Result<(), String> {
    set_light_theme(light_for_dark(dark))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_dword_maps_zero_and_missing_to_dark_mode() {
        assert!(!light_from_dword(None));
        assert!(!light_from_dword(Some(0)));
        assert!(light_from_dword(Some(1)));
        assert!(light_from_dword(Some(2)));
        assert!(is_dark(light_from_dword(Some(0))));
        assert!(is_dark(light_from_dword(None)));
        assert!(!is_dark(light_from_dword(Some(1))));
        assert!(!light_for_dark(true));
        assert!(light_for_dark(false));
    }

    #[test]
    fn switching_dark_mode_and_reading_it_back_agree() {
        for dark in [true, false] {
            assert_eq!(is_dark(light_for_dark(dark)), dark);
        }
    }
}
