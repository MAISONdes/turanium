//! Ses çıkışı: etkin çıkış aygıtları, varsayılan aygıt, ana ses düzeyi ve sessiz.
//!
//! Dinleyici ya da zamanlayıcı yok: her işlev yalnızca kullanıcı bir ses komutu
//! yazınca veya çalıştırınca çağrılır, işini bitirince tüm COM nesnelerini bırakır.

use std::ffi::c_void;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, ERole, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCommunications,
    eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR};

/// COM'u bu iş parçacığında kapsamlı olarak açar. Zaten açıksa (ör. winit ana
/// iş parçacığında OLE/STA başlatmışsa) S_FALSE döner; yine de sayaç artar ve
/// Drop'ta dengelenir. Başka kipte açıksa (RPC_E_CHANGED_MODE) COM zaten
/// kullanılabilir demektir; o durumda kapatmaya çalışılmaz.
///
/// Önemli: COM nesneleri bu korumadan SONRA oluşturulmalı ki ondan önce düşsünler.
pub struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    pub fn new(mode: COINIT) -> Result<Self, String> {
        // SAFETY: CoInitializeEx her iş parçacığında çağrılabilir; başarı Drop'ta dengelenir.
        let hr = unsafe { CoInitializeEx(None, mode) };
        if hr.is_ok() {
            Ok(Self { uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { uninit: false })
        } else {
            Err(format!("CoInitializeEx başarısız: {hr:?}"))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: yalnızca başarılı CoInitializeEx'in karşılığı olarak çağrılır.
            unsafe { CoUninitialize() };
        }
    }
}

/// Bir çıkış aygıtı.
#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Komut çubuğunda gösterilecek anlık ses durumu.
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Varsayılan aygıt başta.
    pub devices: Vec<Device>,
    /// Varsayılan aygıtın ses düzeyi (0–100); varsayılan aygıt yoksa `None`.
    pub volume: Option<u8>,
    pub muted: bool,
}

/// 0.0–1.0 ölçeğini yüzdeye çevirir (yuvarlayarak; aralık dışı ve NaN sınırlanır).
pub fn percent_from_scalar(s: f32) -> u8 {
    if s.is_nan() {
        return 0;
    }
    (s.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// Yüzdeyi 0.0–1.0 ölçeğine çevirir (100'ün üstü 100 sayılır).
pub fn scalar_from_percent(p: u8) -> f32 {
    f32::from(p.min(100)) / 100.0
}

fn enumerator() -> Result<IMMDeviceEnumerator, String> {
    // SAFETY: COM bu iş parçacığında açık (çağıran ComGuard tutuyor).
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|e| format!("MMDeviceEnumerator oluşturulamadı: {e}"))
}

/// CoTaskMem ile ayrılmış dizgiyi String'e çevirip belleği bırakır.
fn take_pwstr(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: p, COM'un döndürdüğü NUL ile biten geçerli bir dizgi.
    let s = unsafe { p.to_string() }.ok();
    // SAFETY: p CoTaskMemAlloc ile ayrıldı ve bir daha kullanılmıyor.
    unsafe { CoTaskMemFree(Some(p.0 as *const c_void)) };
    s
}

fn device_id(d: &IMMDevice) -> Option<String> {
    // SAFETY: d geçerli bir IMMDevice; dönen dizgiyi take_pwstr bırakır.
    take_pwstr(unsafe { d.GetId() }.ok()?)
}

fn friendly_name(d: &IMMDevice) -> Option<String> {
    // SAFETY: d geçerli bir IMMDevice; yalnızca okuma kipinde açılıyor.
    let store = unsafe { d.OpenPropertyStore(STGM_READ) }.ok()?;
    // SAFETY: anahtar sabit ve geçerli.
    let mut pv = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.ok()?;
    // SAFETY: pv GetValue'dan geldi; dizgi kopyalanır, sonra pv temizlenir.
    let name = unsafe { PropVariantToStringAlloc(&pv) }.ok().and_then(take_pwstr);
    // SAFETY: pv bir daha kullanılmıyor.
    let _ = unsafe { PropVariantClear(&mut pv) };
    name.filter(|n| !n.is_empty())
}

fn default_device(en: &IMMDeviceEnumerator) -> Result<IMMDevice, String> {
    // SAFETY: en geçerli bir numaralandırıcı.
    unsafe { en.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|e| format!("varsayılan ses çıkışı yok: {e}"))
}

fn endpoint_volume(d: &IMMDevice) -> Result<IAudioEndpointVolume, String> {
    // SAFETY: d geçerli bir IMMDevice; etkinleştirme parametresi yok.
    unsafe { d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
        .map_err(|e| format!("IAudioEndpointVolume alınamadı: {e}"))
}

/// Etkin çıkış aygıtlarını, varsayılanı, ses düzeyini ve sessiz durumunu okur.
pub fn status() -> Result<Status, String> {
    let _com = ComGuard::new(COINIT_APARTMENTTHREADED)?;
    let en = enumerator()?;
    let default = default_device(&en).ok();
    let default_id = default.as_ref().and_then(device_id);

    // SAFETY: en geçerli; yalnızca etkin çıkış aygıtları istenir.
    let coll = unsafe { en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .map_err(|e| format!("ses aygıtları listelenemedi: {e}"))?;
    // SAFETY: coll geçerli bir koleksiyon.
    let count = unsafe { coll.GetCount() }.map_err(|e| format!("aygıt sayısı okunamadı: {e}"))?;
    let mut devices = Vec::with_capacity(count as usize);
    for i in 0..count {
        // SAFETY: i < count.
        let Ok(d) = (unsafe { coll.Item(i) }) else { continue };
        let Some(id) = device_id(&d) else { continue };
        let name = friendly_name(&d).unwrap_or_else(|| id.clone());
        let is_default = default_id.as_deref() == Some(id.as_str());
        devices.push(Device { id, name, is_default });
    }
    // Varsayılan aygıt başa; diğerlerinin sırası korunur.
    devices.sort_by_key(|d| !d.is_default);

    let (volume, muted) = match default.as_ref().map(endpoint_volume) {
        Some(Ok(ev)) => {
            // SAFETY: ev geçerli bir IAudioEndpointVolume.
            let v = unsafe { ev.GetMasterVolumeLevelScalar() }.ok().map(percent_from_scalar);
            // SAFETY: ev geçerli.
            let m = unsafe { ev.GetMute() }.map(|b| b.as_bool()).unwrap_or(false);
            (v, m)
        }
        _ => (None, false),
    };
    Ok(Status { devices, volume, muted })
}

/// Varsayılan çıkışın ses düzeyini yüzde olarak ayarlar; sessiz durumunu korur.
pub fn set_volume(percent: u8) -> Result<(), String> {
    let _com = ComGuard::new(COINIT_APARTMENTTHREADED)?;
    let ev = endpoint_volume(&default_device(&enumerator()?)?)?;
    // SAFETY: ev geçerli.
    let was_muted = unsafe { ev.GetMute() }
        .map_err(|e| format!("sessiz durumu okunamadı: {e}"))?
        .as_bool();
    // SAFETY: ev geçerli; olay bağlamı GUID'i verilmiyor (null).
    unsafe { ev.SetMasterVolumeLevelScalar(scalar_from_percent(percent), std::ptr::null()) }
        .map_err(|e| format!("ses düzeyi ayarlanamadı: {e}"))?;
    // SAFETY: ev geçerli.
    let now_muted = unsafe { ev.GetMute() }
        .map_err(|e| format!("sessiz durumu okunamadı: {e}"))?
        .as_bool();
    if now_muted != was_muted {
        // SAFETY: ev geçerli; olay bağlamı GUID'i verilmiyor (null).
        unsafe { ev.SetMute(was_muted, std::ptr::null()) }
            .map_err(|e| format!("sessiz durumu geri yüklenemedi: {e}"))?;
    }
    Ok(())
}

/// Varsayılan çıkışın sessiz durumunu tersine çevirir; yeni durumu döndürür.
pub fn toggle_mute() -> Result<bool, String> {
    let _com = ComGuard::new(COINIT_APARTMENTTHREADED)?;
    let ev = endpoint_volume(&default_device(&enumerator()?)?)?;
    // SAFETY: ev geçerli.
    let muted = unsafe { ev.GetMute() }.map_err(|e| format!("sessiz durumu okunamadı: {e}"))?.as_bool();
    // SAFETY: ev geçerli; olay bağlamı GUID'i verilmiyor (null).
    unsafe { ev.SetMute(!muted, std::ptr::null()) }.map_err(|e| format!("sessiz ayarlanamadı: {e}"))?;
    Ok(!muted)
}

// --- IPolicyConfig (BELGELENMEMİŞ arayüz) ------------------------------------
//
// Windows'un varsayılan ses aygıtını değiştirmek için resmi bir API yok; Ses
// denetim masası (mmsys.cpl) dahili `IPolicyConfig` arayüzünü kullanır. Düzen
// topluluk tarafından tersine mühendislikle çıkarılmıştır ve Windows 7'den beri
// değişmemiştir. Kaynaklar: Dave Amenta'nın "PolicyConfig.h" (2009) başlığı ve
// EarTrumpet'in `Interop/MMDeviceAPI/IPolicyConfig.cs` dosyası.
//
// vtable (0 tabanlı yuva):
//   0 QueryInterface, 1 AddRef, 2 Release           (IUnknown)
//   3 GetMixFormat, 4 GetDeviceFormat, 5 ResetDeviceFormat, 6 SetDeviceFormat,
//   7 GetProcessingPeriod, 8 SetProcessingPeriod, 9 GetShareMode, 10 SetShareMode,
//   11 GetPropertyValue, 12 SetPropertyValue,
//   13 SetDefaultEndpoint(PCWSTR deviceId, ERole role)   <- kullanılan tek yöntem
//   14 SetEndpointVisibility
//
// Windows bir gün bunu değiştirirse oluşturma ya da çağrı hata döndürür; Flux
// çökmez, komut "olmadı" der.

const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

#[repr(C)]
struct PolicyConfigVtbl {
    /// QueryInterface, AddRef, Release (IUnknown üzerinden çağrılır).
    _iunknown: [*const c_void; 3],
    /// GetMixFormat … SetPropertyValue (kullanılmıyor).
    _unused: [*const c_void; 10],
    /// Yuva 13.
    set_default_endpoint: unsafe extern "system" fn(this: *mut c_void, device_id: PCWSTR, role: ERole) -> HRESULT,
}

/// Aygıtı tüm roller (konsol, multimedya, iletişim) için varsayılan çıkış yapar.
pub fn set_default(device_id: &str) -> Result<(), String> {
    let _com = ComGuard::new(COINIT_APARTMENTTHREADED)?;
    // SAFETY: COM açık; sınıf yoksa hata döner.
    let unk: IUnknown = unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }
        .map_err(|e| format!("PolicyConfigClient oluşturulamadı: {e}"))?;
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: query, arayüz destekleniyorsa AddRef'lenmiş bir işaretçi yazar.
    unsafe { unk.query(&IID_POLICY_CONFIG, &mut raw) }
        .ok()
        .map_err(|e| format!("IPolicyConfig desteklenmiyor: {e}"))?;
    if raw.is_null() {
        return Err("IPolicyConfig boş döndü".into());
    }
    // SAFETY: raw query'den gelen sahipli referans; `owned` düşünce Release edilir.
    let owned = unsafe { IUnknown::from_raw(raw) };
    let id = HSTRING::from(device_id);
    for role in [eConsole, eMultimedia, eCommunications] {
        // SAFETY: raw canlı bir IPolicyConfig; vtable düzeni yukarıda belgelendi (yuva 13).
        let hr = unsafe {
            let vtbl = *(owned.as_raw() as *const *const PolicyConfigVtbl);
            ((*vtbl).set_default_endpoint)(owned.as_raw(), PCWSTR(id.as_ptr()), role)
        };
        hr.ok().map_err(|e| format!("varsayılan aygıt ayarlanamadı ({role:?}): {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_to_percent_rounds() {
        assert_eq!(percent_from_scalar(0.0), 0);
        assert_eq!(percent_from_scalar(1.0), 100);
        assert_eq!(percent_from_scalar(0.404), 40);
        assert_eq!(percent_from_scalar(0.406), 41);
        assert_eq!(percent_from_scalar(0.999), 100);
        assert_eq!(percent_from_scalar(1.5), 100);
        assert_eq!(percent_from_scalar(-0.2), 0);
        assert_eq!(percent_from_scalar(f32::NAN), 0);
    }

    #[test]
    fn percent_to_scalar_roundtrips() {
        assert_eq!(scalar_from_percent(0), 0.0);
        assert_eq!(scalar_from_percent(100), 1.0);
        assert_eq!(scalar_from_percent(250), 1.0);
        for p in 0..=100u8 {
            assert_eq!(percent_from_scalar(scalar_from_percent(p)), p);
        }
    }
}
