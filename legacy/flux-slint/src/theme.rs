//! Windows uygulama teması (karanlık / aydınlık).
//!
//! Okuma ve yazma kayıt defterinden yapılır; izleyici yok. Flux temayı her
//! açılışta ve bir tema komutundan sonra okur.

use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM, WPARAM};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW, RegSetKeyValueW};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};
use windows::core::{PCWSTR, w};

const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");

/// Kayıt defteri değeri → aydınlık mı? (1 aydınlık, 0 karanlık, yoksa karanlık)
pub fn light_from_dword(v: Option<u32>) -> bool {
    v.is_some_and(|v| v != 0)
}

/// Aydınlık/karanlık → yazılacak DWORD.
pub fn dword_for(light: bool) -> u32 {
    u32::from(light)
}

fn read_dword(name: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: tampon 4 baytlık yerel bir u32; boyut doğru veriliyor.
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    (err == ERROR_SUCCESS).then_some(data)
}

fn write_dword(name: PCWSTR, value: u32) -> Result<(), String> {
    // SAFETY: veri 4 baytlık yerel bir u32.
    let err = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            name,
            REG_DWORD.0,
            Some(&value as *const u32 as *const _),
            std::mem::size_of::<u32>() as u32,
        )
    };
    if err == ERROR_SUCCESS { Ok(()) } else { Err(format!("kayıt defterine yazılamadı: {err:?}")) }
}

/// Uygulamalar aydınlık temada mı?
pub fn is_light() -> bool {
    light_from_dword(read_dword(w!("AppsUseLightTheme")))
}

/// Uygulama ve sistem temasını ayarlar, sonra açık pencerelere haber verir.
pub fn set_light(light: bool) -> Result<(), String> {
    let v = dword_for(light);
    write_dword(w!("AppsUseLightTheme"), v)?;
    write_dword(w!("SystemUsesLightTheme"), v)?;
    // Yayın, takılan pencere başına 1 sn'ye kadar sürebilir; arayüzü bekletmesin
    // diye kısa ömürlü bir iş parçacığında yapılır.
    std::thread::spawn(|| {
        // SAFETY: lParam statik, NUL ile biten bir geniş dizgi; zaman aşımı sınırlı.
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
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_value_mapping() {
        assert!(!light_from_dword(None));
        assert!(!light_from_dword(Some(0)));
        assert!(light_from_dword(Some(1)));
        assert!(light_from_dword(Some(2)));
        assert_eq!(dword_for(true), 1);
        assert_eq!(dword_for(false), 0);
        assert!(light_from_dword(Some(dword_for(true))));
        assert!(!light_from_dword(Some(dword_for(false))));
    }
}
