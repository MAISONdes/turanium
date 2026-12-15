//! Medya kontrolü: Windows'un medya oturumu API'si (GSMTC) üzerinden o an
//! çalan uygulamayı (Spotify, tarayıcıdaki YouTube, VLC…) okur ve kontrol eder.
//!
//! Kaynak kuralı: kalıcı iş parçacığı ya da sorgulama yok. Windows olayları
//! (oturum değişti, şarkı değişti, oynatma durumu değişti) iş parçacığı
//! havuzunda gelir; burada kısa bir okuma yapılır ve arayüze haber verilir.
//! İlerleme çubuğu için zaman bilgisi sadece arayüz açıkken okunur.

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::IRandomAccessStream;
use windows::core::Interface;

/// Kapak resmi bu boyuta küçültülür (piksel). 64×64×4 = 16 KB.
pub const COVER_SIZE: u32 = 64;

#[derive(Clone, Default)]
pub struct Snapshot {
    pub has_session: bool,
    pub title: String,
    pub artist: String,
    pub app: String,
    pub playing: bool,
    /// RGBA8, COVER_SIZE × COVER_SIZE.
    pub cover: Option<Arc<Vec<u8>>>,
    /// Kapak değişince artar; arayüz resmi yalnızca o zaman yeniden oluşturur.
    pub cover_version: u64,
}

/// Saniye cinsinden (konum, süre). Süre bilinmiyorsa None.
pub struct Timeline {
    pub position: f64,
    pub duration: f64,
}

type Notify = Arc<dyn Fn() + Send + Sync>;

struct Attached {
    session: Session,
    props_token: i64,
    playback_token: i64,
}

#[derive(Default)]
struct Inner {
    manager: Mutex<Option<Manager>>,
    current: Mutex<Option<Attached>>,
    snap: Mutex<Snapshot>,
}

#[derive(Clone)]
pub struct Media {
    inner: Arc<Inner>,
    notify: Notify,
}

impl Media {
    /// Oturum yöneticisini arka planda ister ve olayları dinlemeye başlar.
    /// `notify` her değişiklikte (iş parçacığı havuzundan) çağrılır.
    pub fn start(notify: impl Fn() + Send + Sync + 'static) -> Media {
        let media = Media { inner: Arc::new(Inner::default()), notify: Arc::new(notify) };
        let m = media.clone();
        // Tek seferlik: yöneticiyi al, olayı kaydet, çık.
        std::thread::spawn(move || {
            if let Err(e) = m.init() {
                crate::log(&format!("medya başlatılamadı: {e}"));
            }
        });
        media
    }

    fn init(&self) -> windows::core::Result<()> {
        let manager = Manager::RequestAsync()?.join()?;
        let me = self.clone();
        manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            me.attach_current();
            Ok(())
        }))?;
        *self.inner.manager.lock().unwrap() = Some(manager);
        self.attach_current();
        Ok(())
    }

    /// Windows'un "şu anki oturum" dediği uygulamaya bağlan, eskisini bırak.
    fn attach_current(&self) {
        let session = self.inner.manager.lock().unwrap().as_ref().and_then(|m| m.GetCurrentSession().ok());

        if let Some(old) = self.inner.current.lock().unwrap().take() {
            let _ = old.session.RemoveMediaPropertiesChanged(old.props_token);
            let _ = old.session.RemovePlaybackInfoChanged(old.playback_token);
        }

        let Some(session) = session else {
            *self.inner.snap.lock().unwrap() = Snapshot::default();
            (self.notify)();
            return;
        };

        let me = self.clone();
        let props_token = session
            .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                me.read_properties();
                Ok(())
            }))
            .unwrap_or_default();
        let me = self.clone();
        let playback_token = session
            .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                me.read_playback();
                Ok(())
            }))
            .unwrap_or_default();

        *self.inner.current.lock().unwrap() = Some(Attached { session, props_token, playback_token });
        self.read_properties();
        self.read_playback();
    }

    fn session(&self) -> Option<Session> {
        self.inner.current.lock().unwrap().as_ref().map(|a| a.session.clone())
    }

    fn read_properties(&self) {
        let Some(session) = self.session() else { return };
        let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.join()) else { return };

        let title = props.Title().map(|s| s.to_string_lossy()).unwrap_or_default();
        let artist = props.Artist().map(|s| s.to_string_lossy()).unwrap_or_default();
        let raw_app = session.SourceAppUserModelId().map(|s| s.to_string_lossy()).unwrap_or_default();
        crate::log(&format!("medya oturumu: {raw_app}"));
        let app = friendly_app(&raw_app);
        let cover = props.Thumbnail().ok().and_then(|t| decode_cover(&t).ok()).map(Arc::new);

        {
            let mut snap = self.inner.snap.lock().unwrap();
            snap.has_session = true;
            snap.title = title;
            snap.artist = artist;
            snap.app = app;
            snap.cover = cover;
            snap.cover_version += 1;
        }
        (self.notify)();
    }

    fn read_playback(&self) {
        let Some(session) = self.session() else { return };
        let playing = session
            .GetPlaybackInfo()
            .and_then(|i| i.PlaybackStatus())
            .map(|s| s == Status::Playing)
            .unwrap_or(false);
        {
            let mut snap = self.inner.snap.lock().unwrap();
            snap.has_session = true;
            snap.playing = playing;
        }
        (self.notify)();
    }

    pub fn snapshot(&self) -> Snapshot {
        self.inner.snap.lock().unwrap().clone()
    }

    /// Şu anki konum: Windows son güncelleme anını verir, aradan geçen süreyi
    /// (çalıyorsa) ekleriz. Sadece arayüz açıkken çağrılır.
    pub fn timeline(&self) -> Option<Timeline> {
        let session = self.session()?;
        let t = session.GetTimelineProperties().ok()?;
        let start = t.StartTime().ok()?.duration as f64 / 1e7;
        let end = t.EndTime().ok()?.duration as f64 / 1e7;
        let mut position = t.Position().ok()?.duration as f64 / 1e7 - start;
        let duration = end - start;
        if duration <= 0.0 {
            return None;
        }
        if self.inner.snap.lock().unwrap().playing {
            if let Ok(updated) = t.LastUpdatedTime() {
                let elapsed = (now_filetime() - updated.universal_time) as f64 / 1e7;
                if elapsed > 0.0 {
                    position += elapsed;
                }
            }
        }
        Some(Timeline { position: position.clamp(0.0, duration), duration })
    }

    // Kontroller: sonucu beklemeden gönder (arayüz iş parçacığı bloklanmasın).
    pub fn toggle(&self) {
        if let Some(s) = self.session() {
            let _ = s.TryTogglePlayPauseAsync();
        }
    }

    pub fn next(&self) {
        if let Some(s) = self.session() {
            let _ = s.TrySkipNextAsync();
        }
    }

    pub fn previous(&self) {
        if let Some(s) = self.session() {
            let _ = s.TrySkipPreviousAsync();
        }
    }
}

/// "Spotify.exe" → "Spotify", "Chrome" → "Chrome",
/// "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic" → "ZuneMusic".
fn friendly_app(id: &str) -> String {
    // Tarayıcıdan kurulmuş uygulamalar: "Chrome._crx_<uzantı kimliği>".
    if let Some((browser, crx)) = id.split_once("._crx_") {
        let known = match crx.trim_end_matches('_') {
            "cinhimbnkkghhklpknlkffjgod" => Some("YouTube Music"),
            "agimnkijcaahngcdmfeangaknmldooml" => Some("YouTube"),
            "pjibgclleladliembfgfagdaldikeohf" => Some("Spotify"),
            _ => None,
        };
        return known.map(str::to_string).unwrap_or_else(|| format!("{browser} uygulaması"));
    }
    let s = id.rsplit('!').next().unwrap_or(id);
    let s = s
        .rsplit('.')
        .find(|p| !p.is_empty() && !p.eq_ignore_ascii_case("exe"))
        .unwrap_or(s);
    let s = s.split('_').find(|p| !p.is_empty()).unwrap_or(s);
    s.to_string()
}

/// Kapak resmini Windows'un kendi çözücüsüyle küçültüp RGBA'ya çevirir
/// (ek resim kütüphanesi gerekmez).
fn decode_cover(
    thumb: &windows::Storage::Streams::IRandomAccessStreamReference,
) -> windows::core::Result<Vec<u8>> {
    let stream: IRandomAccessStream = thumb.OpenReadAsync()?.join()?.cast()?;
    let decoder = BitmapDecoder::CreateAsync(&stream)?.join()?;
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(COVER_SIZE)?;
    transform.SetScaledHeight(COVER_SIZE)?;
    transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .join()?
        .DetachPixelData()?;
    Ok(pixels.to_vec())
}

/// Şu an, Windows DateTime biriminde (1601'den beri 100 ns).
fn now_filetime() -> i64 {
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    (unix.as_nanos() / 100) as i64 + 116_444_736_000_000_000
}

#[cfg(test)]
mod tests {
    use super::friendly_app;

    #[test]
    fn app_names() {
        assert_eq!(friendly_app("Spotify.exe"), "Spotify");
        assert_eq!(friendly_app("Chrome"), "Chrome");
        assert_eq!(friendly_app("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "ZuneMusic");
        assert_eq!(friendly_app("308046B0AF4A39CB"), "308046B0AF4A39CB");
        assert_eq!(friendly_app("Chrome._crx_cinhimbnkkghhklpknlkffjgod"), "YouTube Music");
        assert_eq!(friendly_app("MSEdge._crx_abcdefghijklmnop"), "MSEdge uygulaması");
        assert_eq!(friendly_app("Spotify.exe"), "Spotify");
    }
}
