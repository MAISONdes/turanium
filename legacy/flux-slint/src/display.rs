//! Dahili (dizüstü) ekran parlaklığı, WMI `root\WMI` üzerinden.
//!
//! Masaüstü monitörlerde bu sınıfların örneği yoktur; o durumda `read` `Ok(None)`
//! ya da hata döndürür ve parlaklık komutları gösterilmez. İşlevler engelleyicidir
//! (WMI bağlantısı onlarca ms sürebilir); arayüz iş parçacığında değil, kısa ömürlü
//! bir iş parçacığında çağrılmalıdır. Her çağrı kendi COM (MTA) oturumunu açıp kapatır.

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoSetProxyBlanket, CoTaskMemFree,
    EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{VARIANT, VT_I4, VT_UI1, VariantClear, VariantToInt32, VariantToStringAlloc};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_GENERIC_FLAG_TYPE, WbemLocator,
};
use windows::core::{BSTR, PCWSTR, w};

use crate::audio::ComGuard;

/// WMI sorgusunda bir sonraki sonuç için en fazla bekleme (ms).
const NEXT_TIMEOUT_MS: i32 = 5000;

fn connect() -> Result<IWbemServices, String> {
    // SAFETY: COM bu iş parçacığında açık (çağıran ComGuard tutuyor).
    let locator: IWbemLocator = unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("WbemLocator oluşturulamadı: {e}"))?;
    let empty = BSTR::new();
    // SAFETY: yerel ad alanına, geçerli kullanıcıyla bağlanılır.
    let svc = unsafe {
        locator.ConnectServer(&BSTR::from("ROOT\\WMI"), &empty, &empty, &empty, 0, &empty, None)
    }
    .map_err(|e| format!("root\\WMI'ye bağlanılamadı: {e}"))?;
    // SAFETY: svc geçerli bir vekil; standart yerel WMI güvenlik ayarları.
    unsafe {
        CoSetProxyBlanket(
            &svc,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
    .map_err(|e| format!("CoSetProxyBlanket başarısız: {e}"))?;
    Ok(svc)
}

/// WQL sorgusunun ilk sonucu (yoksa `None`).
fn first(svc: &IWbemServices, wql: &str) -> Result<Option<IWbemClassObject>, String> {
    // SAFETY: svc geçerli; bağlam nesnesi yok.
    let en = unsafe {
        svc.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(wql),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }
    .map_err(|e| format!("WMI sorgusu başarısız: {e}"))?;
    let mut objs: [Option<IWbemClassObject>; 1] = [None];
    let mut n = 0u32;
    // SAFETY: tek elemanlı dizi ve sayaç yerel.
    let hr = unsafe { en.Next(NEXT_TIMEOUT_MS, &mut objs, &mut n) };
    hr.ok().map_err(|e| format!("WMI sonucu okunamadı: {e}"))?;
    Ok(if n > 0 { objs[0].take() } else { None })
}

/// Nesnenin bir özelliğini tam sayı olarak okur.
fn get_i32(obj: &IWbemClassObject, name: PCWSTR) -> Result<i32, String> {
    let mut v = VARIANT::default();
    // SAFETY: v yerel; Get onu doldurur, sonra VariantClear ile temizlenir.
    let r = unsafe { obj.Get(name, 0, &mut v, None, None) }
        .and_then(|()| unsafe { VariantToInt32(&v) })
        .map_err(|e| format!("WMI özelliği okunamadı: {e}"));
    // SAFETY: v bir daha kullanılmıyor.
    let _ = unsafe { VariantClear(&mut v) };
    r
}

/// Nesnenin bir özelliğini dizgi olarak okur.
fn get_string(obj: &IWbemClassObject, name: PCWSTR) -> Result<String, String> {
    let mut v = VARIANT::default();
    // SAFETY: v yerel; dizgi kopyalanır, CoTaskMem belleği ve v temizlenir.
    let r = unsafe { obj.Get(name, 0, &mut v, None, None) }
        .and_then(|()| unsafe { VariantToStringAlloc(&v) })
        .map_err(|e| format!("WMI özelliği okunamadı: {e}"))
        .and_then(|p| {
            let s = unsafe { p.to_string() }.map_err(|e| format!("WMI dizgisi bozuk: {e}"));
            unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
            s
        });
    // SAFETY: v bir daha kullanılmıyor.
    let _ = unsafe { VariantClear(&mut v) };
    r
}

/// Tam sayı VARIANT'ı (WMI uint32 → VT_I4, uint8 → VT_UI1).
fn variant_int(vt_ui1: bool, value: i32) -> VARIANT {
    let mut v = VARIANT::default();
    // SAFETY: sıfırlanmış VARIANT'a tür ve değer yazılır; serbest bırakılacak kaynak yok.
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        if vt_ui1 {
            inner.vt = VT_UI1;
            inner.Anonymous.bVal = value.clamp(0, 255) as u8;
        } else {
            inner.vt = VT_I4;
            inner.Anonymous.lVal = value;
        }
    }
    v
}

/// Dahili ekranın parlaklığı (0–100). Desteklenmiyorsa `Ok(None)` ya da hata.
pub fn read() -> Result<Option<u8>, String> {
    let _com = ComGuard::new(COINIT_MULTITHREADED)?;
    let svc = connect()?;
    let Some(obj) = first(&svc, "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE")? else {
        return Ok(None);
    };
    let v = get_i32(&obj, w!("CurrentBrightness"))?;
    Ok(Some(v.clamp(0, 100) as u8))
}

/// Dahili ekranın parlaklığını ayarlar (WmiSetBrightness, Timeout = 1).
pub fn set(level: u8) -> Result<(), String> {
    let level = level.min(100);
    let _com = ComGuard::new(COINIT_MULTITHREADED)?;
    let svc = connect()?;
    let inst = first(&svc, "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active = TRUE")?
        .ok_or_else(|| "parlaklık denetimi desteklenmiyor".to_string())?;
    let path = BSTR::from(get_string(&inst, w!("__PATH"))?);

    // Yöntem giriş parametreleri: sınıf tanımından imza alınıp örneklenir.
    let mut class: Option<IWbemClassObject> = None;
    // SAFETY: svc geçerli; çıktı yerel bir Option'a yazılır.
    unsafe {
        svc.GetObject(
            &BSTR::from("WmiMonitorBrightnessMethods"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            Some(&mut class),
            None,
        )
    }
    .map_err(|e| format!("WmiMonitorBrightnessMethods alınamadı: {e}"))?;
    let class = class.ok_or_else(|| "WmiMonitorBrightnessMethods boş".to_string())?;
    let mut in_sig: Option<IWbemClassObject> = None;
    // SAFETY: çıkış imzası istenmiyor (null), giriş imzası yerel Option'a yazılır.
    unsafe { class.GetMethod(w!("WmiSetBrightness"), 0, &mut in_sig, std::ptr::null_mut()) }
        .map_err(|e| format!("WmiSetBrightness imzası alınamadı: {e}"))?;
    let in_sig = in_sig.ok_or_else(|| "WmiSetBrightness imzası boş".to_string())?;
    // SAFETY: in_sig geçerli bir sınıf nesnesi.
    let params = unsafe { in_sig.SpawnInstance(0) }.map_err(|e| format!("parametre nesnesi oluşturulamadı: {e}"))?;

    let timeout = variant_int(false, 1);
    let brightness = variant_int(true, i32::from(level));
    // SAFETY: VARIANT'lar yerel ve basit tür; Put onları kopyalar.
    unsafe { params.Put(w!("Timeout"), 0, &timeout, 0).and_then(|()| params.Put(w!("Brightness"), 0, &brightness, 0)) }
        .map_err(|e| format!("parametre yazılamadı: {e}"))?;

    // SAFETY: tüm nesneler geçerli; çıktı parametreleri istenmiyor.
    unsafe {
        svc.ExecMethod(
            &path,
            &BSTR::from("WmiSetBrightness"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            &params,
            None,
            None,
        )
    }
    .map_err(|e| format!("WmiSetBrightness başarısız: {e}"))
}
