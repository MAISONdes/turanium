# Flux — Tasarım Belgesi

Windows için arka planda duran, tek kısayolla açılan bir verimlilik aracı.
Teknoloji: **Rust + Slint** (yazılım renderer'ı, tek süreç). İlk denemede Tauri/WebView2 kullanıldı; boşta 94 MB tuttuğu için arayüz Slint'e taşındı (bkz. `OLCUMLER.md`).

---

## 1. Modüller ve sürümler

| # | Modül | Ne yapar | Sürüm |
|---|---|---|---|
| 1 | Komut çubuğu | Alt+Space ile açılır; uygulama arama, hesap makinesi, bağlantı (URL) ve dosya/klasör yolu doğrudan açma + tamamlama, web araması. Uygulama araması: Başlat menüsü kısayolları + Store uygulamaları (AppsFolder, en fazla dakikada bir taranır); katmanlı sıralama (tam ad > ad başı > kelime başı > baş harfler "vsc" > ad içinde > yalnızca sıkı bulanık), Türkçe harf katlama; sık açılanlar katman içinde öne çıkar (`%APPDATA%\Flux\launches.tsv`); Ctrl+Shift+Enter ile seçili uygulama yönetici olarak açılır | 1 |
| 2 | Medya kontrolü ✅ | Windows medya oturumu (GSMTC): Spotify, YouTube, VLC… yan panelin üstünde kapak, başlık/sanatçı, ilerleme çubuğu ve oynat/duraklat/ileri/geri düğmeleri; global kısayollar (`Ctrl+Alt+Home`/`PageUp`/`PageDown`) ve komut çubuğu içi kısayollar (`Alt+P` oynat/duraklat, `Alt+←`/`→` önceki/sonraki parça, `Alt+↑`/`↓` ses düzeyi ±5) | 1 |
| 3 | ~~Saydam görev çubuğu~~ | Flux'tan çıkarıldı; bu iş için TranslucentTB kullanılıyor (bkz. bölüm 4) | — |
| 4 | Kaynak izleyici ✅ | Alt bilgi satırında Flux'ın kendi CPU/RAM kullanımı + yan panelin altında Sistem kutusu (yalnızca komut çubuğu açıkken saniyede bir ölçer): CPU (`GetSystemTimes`), RAM (`GlobalMemoryStatusEx`), NVIDIA kartlarda panel açıkken çalışan kısa ömürlü `flux.exe --gpu-agent <pid>` yardımcı sürecinin çalışma anında yüklediği `nvml.dll` ile GPU kullanımı, sıcaklık ve VRAM (NVML `nvmlShutdown`/`FreeLibrary` sonrasında bile ~20 MB özel belleği geri vermediği için ana süreçten ayrılmıştır; panel kapanınca veya ana süreç bitince yardımcı süreç sonlanır), ağ hızı (`GetIfTable2`), `C:` disk alanı (`GetDiskFreeSpaceExW`) ve varsa pil durumu (`GetSystemPowerStatus`). CPU sıcaklığı yönetici yetkisi veya özel sürücü olmadan güvenilir okunamadığı için gösterilmez | 1 |
| 5 | Pano geçmişi | Son 100 kopyalanan metin, aranabilir; Ctrl+Alt+V; parola yöneticisi içeriği kaydedilmez; yalnızca bellekte (sabitleme ve görseller sonraya) | 2 ✅ |
| 6 | Pencere yönetimi ✅ | Öndeki pencere için kısayollar: Ctrl+Alt+← sol yarı, Ctrl+Alt+→ sağ yarı, Ctrl+Alt+↑ büyüt/eski boyut, Ctrl+Alt+↓ ortala (2/3 × 3/4). Komut çubuğunda (Flux'tan önceki pencereye): "sol yarı", "sağ yarı", "üst yarı", "alt yarı", "sol üst", "sağ üst", "sol alt", "sağ alt", "büyüt", "ortala", "diğer monitör", "üstte tut" (İngilizce: left, right, top, bottom, maximize, center, monitor, always on top, pin); "pencere" hepsini listeler. Görünmez kenarlık telafili, çalışma alanına göre; Ctrl+Alt+harf kullanılmaz (Türkçe Q'da AltGr) | 2 ✅ |
| 7 | Hızlı ayarlar ✅ | Komut çubuğunda, Enter sonrası çubuk açık kalır ve yeni durum görünür. **Ses:** "ses" / "sound" / "hoparlör" / "kulaklık" / "audio" etkin çıkış aygıtlarını listeler (Enter: tüm roller için varsayılan yap; belgelenmemiş `IPolicyConfig` ile) + "Ses: %NN" (Enter: sessiz aç/kapat); "ses 40" / "volume 40" ses düzeyini ayarlar (0–100'e sınırlanır); "sessiz" / "mute" sessizi değiştirir. **Tema:** "karanlık" / "koyu" / "dark", "aydınlık" / "açık tema" / "light" yalnızca bir şey değiştirecekse; "tema" / "theme" tersine çevirir (AppsUseLightTheme + SystemUsesLightTheme, ardından `ImmersiveColorSet` yayını). Flux'ın kendi renkleri her açılışta Windows temasını izler (aydınlık ve karanlık palet; izleyici yok). **Parlaklık:** "parlaklık" / "parlak" / "brightness" (en az 3 harf) "Parlaklık: %NN", sayıyla ("parlaklık 60") ayarlar; yalnızca dahili ekranda (WMI `root\WMI`), masaüstü monitörde gösterilmez; destek bilgisi ilk denemeden sonra bellekte tutulur, okuma/ayar kısa ömürlü iş parçacığında. Uygulama bazında ses sonraya bırakıldı | 2 |
| 8 | Çalışma alanı profilleri | `%APPDATA%\Flux\profiller.txt` (`[profil]` bölümleri, hedef satırları ve isteğe bağlı `\| <yerleşim>`: `sol yarı`, `sağ yarı`, `üst yarı`, `alt yarı`, `sol üst`, `sağ üst`, `sol alt`, `sağ alt`, `büyüt`, `ortala`). `profil` / `profiller` tümünü, `profil <ad>` eşleşenleri listeler; Enter hedefleri açar ve yeni süreçle açılan yerleşimli pencereleri 0,7 / 1,5 / 3 / 5 sn'de tek seferlik zamanlayıcılarla yaslar; `Profilleri düzenle` dosyayı açar | 3 |
| 9 | Odak zamanlayıcısı | `odak` / `pomodoro` (25 dk) veya `odak <1-180>`, `mola` (5 dk) veya `mola <1-180>`. Oturum çalışırken `odak` / `mola` kalan süreyi ve bitiş saatini gösterir (Enter durdurur); sistem tepsisi ipucu bitiş saatini yazar. Bitişte tek seferlik zamanlayıcı `MessageBeep` çalar ve çubuğu `Odak süresi bitti` / `Mola bitti` öğesiyle açar (Enter sonraki molayı/odağı başlatır) | 3 |
| 10 | Metin kısaltmaları | `%APPDATA%\Flux\kisaltmalar.txt` (`;anahtar = metin`, `\n`/`\t` kaçışı, Türkçe harf katlama). `;...` yalnızca kısaltmaları listeler (en fazla 8): Enter önceki pencereye yapıştırır, Shift+Enter panoya kopyalar. Yerleşik: `;tarih`, `;saat`, `;tarihsaat` (dosyadaki aynı anahtar geçersiz kılar). `kısaltmalar` / `kisaltma` → "Kısaltmaları düzenle" | 3 |
| 11 | Hızlı notlar / yapılacaklar | `%APPDATA%\Flux\notlar.md` dosyasına yazar. `not <metin>` → `- YYYY-AA-GG SS:DD <metin>`, `yap <metin>` → `- [ ] <metin>` ekler (çubuk açık kalır, sorgu temizlenir). `notlar` / `yapılacaklar` son 8 öğeyi (en yeni üstte) listeler: yapılacakta Enter `[ ]` ↔ `[x]` değiştirir, notta düzenleyiciyi açar; sonda "Notları aç" | 3 |
| 12 | Dosya arama | `dosya <metin>` veya `?<metin>` (en az 2 karakter): Windows Arama dizini (`Windows.Storage.Search`) üzerinden `%USERPROFILE%` altındaki dizine eklenmiş klasörlerde en fazla 8 dosya listeler (250 ms gecikmeli tek seferlik zamanlayıcı, kısa ömürlü iş parçacığı); Enter dosyayı açar, Shift+Enter Gezgin'de seçili açar | 3 |

Her modül ayarlardan **kapatılabilir**. Kapalı bir modül hiç başlatılmaz: iş parçacığı, kanca (hook) ya da bellek kullanmaz.

---

## 2. Sistem kaynağı bütçesi

Bu uygulama sürekli açık kalacağı için kaynak kullanımı bir özellik gibi ele alınır: hedefler yazılı, ölçülür ve aşılırsa sürüm çıkmaz.

### Hedefler

| Durum | CPU | RAM (Flux'ın toplam çalışma kümesi) |
|---|---|---|
| Boşta, pencere gizli | ~%0 (ortalama < %0,1) | < 60 MB |
| Komut çubuğu açık, yazarken | anlık tepe, < %5 | < 120 MB |
| Gizlendikten 30 sn sonra | ~%0 | tekrar < 60 MB'a iner |
| Açılma süresi (kısayoldan pencereye) | — | < 100 ms |

Not: Slint'e geçildikten sonra ölçülen değerler: boşta 3 MB, açıkken 6 MB özel bellek.

### Kurallar

1. **Sorgulama (polling) yok, olay dinleme var.** Hiçbir modül "her 100 ms'de bir kontrol et" döngüsü kurmaz:
   - Medya → GSMTC'nin `PlaybackInfoChanged` / `MediaPropertiesChanged` olayları
   - Pano → `AddClipboardFormatListener`
   - Uygulama listesi → Başlat menüsü klasörlerinde dosya izleyici
2. **Sadece görünürken çalış.** Sistem izleyicisi (CPU/RAM grafikleri) yalnızca paneli açıkken, saniyede bir ölçer. Panel kapanınca durur.
3. **Gizliyken belleği bırak.** Pencere gizlenince kullanılmayan sayfalar Windows'a geri verilir (`EmptyWorkingSet`).
4. **Tembel yükleme.** Kapak resimleri, pano görselleri, dosya indeksleri ilk ihtiyaç anında yüklenir; sınırlı önbellek (ör. pano: 100 öğe, görseller küçültülmüş).
5. **Arka plan işleri düşük öncelikte.** İndeksleme gibi işler düşük öncelikli iş parçacığında yapılır, kullanıcının işini yavaşlatmaz.
6. **Bağımlılıkları az tut.** Her yeni Rust paketi (crate) ve JS kütüphanesi boyut/bellek etkisiyle birlikte değerlendirilir.

### Ölçüm

- **Uygulama içinde:** Ayarlar → "Kaynak kullanımı" bölümü, Flux'ın kendi CPU ve RAM'ini canlı gösterir (komut çubuğunun alt satırında şimdiden var). Ayrıca her modülün açık/kapalı durumu yanında görünür, böylece hangi modülün ne kadar tuttuğunu deneyerek görebilirsin.
- **Geliştirirken:** `scripts/measure.ps1` Flux'ı ve tüm alt süreçlerini bulup belirli bir süre boyunca ortalama/tepe CPU ve RAM'i raporlar. Her sürümden önce çalıştırılır ve sonuç `docs/OLCUMLER.md`'ye yazılır.

---

## 3. Mimari

```
flux.exe (Rust)
├── tray            sistem tepsisi simgesi + menü
├── hotkeys         global kısayollar
├── modules/
│   ├── apps        Başlat menüsü kısayollarını indeksler, bulanık arama (nucleo)
│   ├── calc        basit ifade hesaplama
│   ├── media       GSMTC  (sürüm 1)
│   ├── usage       kaynak ölçümü
│   └── ...         sonraki sürümler
└── ui/bar.slint    komut çubuğu arayüzü (Slint)
```

Tüm iş Rust'ta yapılır; Slint arayüzü sadece özellik (property) ve geri çağrılarla (callback) çekirdeğe bağlanır.

## 4. Bilinen riskler

- **Saydam görev çubuğu Flux'ta yapılmıyor (karar, 2026-12-05).** Windows 11'de (26H2'de denendi) görev çubuğunun arka planını XAML katmanı çiziyor; `SetWindowCompositionAttribute` yalnızca alttaki zemini değiştiriyor, sonuç saydam değil düz bir renk tonu oluyor. Gerçek saydamlık Explorer'a DLL yerleştirmeyi gerektiriyor (TranslucentTB'nin yöntemi); çökme, antivirüs ve bakım riski yüzünden bu iş TranslucentTB'ye bırakıldı.
- **Slint ile görsel cila** (animasyon, bulanık arka plan) HTML/CSS'e göre daha çok emek ister.

## 5. Kurulum

Flux harici kurulum aracı ve yönetici izni gerektirmez; kurulum, kaldırma, otomatik başlatma ve tek kopya denetimi `flux.exe` içindedir (`Local\FluxSingleInstance` mutex + `FluxInstanceWindow` yalnız-mesaj penceresi).

- **Komutlar:**
  - `flux.exe --install`: Uygulamayı `%LOCALAPPDATA%\Programs\Flux\flux.exe` konumuna kurar, Başlat menüsü kısayolu ve Uygulamalar listesi kaydı oluşturur, Windows ile otomatik başlatmayı açar ve kurulu kopyayı başlatır (kurulum yönetici olarak çalışsa bile Flux normal yetkiyle başlatılır).
  - `flux.exe --install --no-autostart`: Aynı kurulumu Windows ile otomatik başlatma kaydı eklemeden yapar.
  - `flux.exe --uninstall`: Kullanıcı onayından sonra çalışan kopyayı kapatır, kısayolu ve kayıt defteri girdilerini siler, kurulu exe ile kurulum klasörünü kaldırır (kurulu konumdan çalışırken `%TEMP%\flux-uninstall.exe --uninstall-finish <klasör>` üzerinden dosya kilidini aşar).
- **Dosya ve kayıt konumları (yalnızca kullanıcı kapsamı / HKCU):**
  - Kurulu uygulama: `%LOCALAPPDATA%\Programs\Flux\flux.exe`
  - Başlat menüsü kısayolu: `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Flux.lnk`
  - Otomatik başlatma: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Flux`
  - Uygulamalar listesi: `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Flux`
- **Kullanıcı verileri korunur:** `%APPDATA%\Flux` (`notlar.md`, `kisaltmalar.txt`, `profiller.txt`, `launches.tsv`) kurulum veya kaldırma sırasında değiştirilmez ve silinmez.

