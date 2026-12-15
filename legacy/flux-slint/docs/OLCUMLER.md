# Kaynak Ölçümleri

Ölçüm araçları: `scripts/measure.ps1` (CPU/RAM zaman serisi), `scripts/breakdown.ps1` (süreç başına bellek).
**WS** = working set (paylaşılan sistem DLL'leri dahil, olduğundan büyük görünür).
**Private** = sürece özel bellek; gerçek maliyeti bu gösterir.

## 2026-12-05 · Sürüm 0.1 (komut çubuğu) · release derlemesi, pencere gizli, boşta

| Adım | CPU (boşta) | WS toplam | Private toplam |
|---|---|---|---|
| Varsayılan Tauri ayarları | %0,00 | 365 MB | ~185 MB |
| + GPU kapalı, tek renderer | %0,00 | 299 MB | 97 MB |
| + gizliyken WebView2 "düşük bellek" modu | %0,00 | 284 MB | 94 MB |

Son durumun süreç dökümü (Private, MB):

| Süreç | Private |
|---|---|
| flux (Rust çekirdeği) | 6,3 |
| WebView2 ana süreç | 33,3 |
| WebView2 renderer (arayüz) | 20,2 |
| WebView2 GPU (yazılım modunda) | 12,5 |
| WebView2 yardımcı süreçler (3 adet) | 21,2 |

**Sonuç:** CPU hedefi tutuyor (boşta %0). Bellek hedefi (60 MB) tutmuyor: Rust çekirdeği 6 MB, kalan ~88 MB WebView2'nin taban maliyeti ve ayarla daha fazla düşmüyor.

## 2026-12-05 · Sürüm 0.1 · Slint'e taşındıktan sonra (yazılım renderer'ı)

Tek süreç; WebView2 yok. Release exe: 8,3 MB.

| Durum | CPU | WS | Private |
|---|---|---|---|
| Boşta, pencere gizli | %0,00 | 9,3 MB | 3,0 MB |
| Pencere açık, 8 sonuç listelenmiş | %0,00 | 18,4 MB | 6,0 MB |

**Tauri ile karşılaştırma (boşta, private):** 94 MB → 3 MB. Süreç sayısı: 7 → 1.
Hedefler (boşta < 60 MB, açıkken < 120 MB, boşta CPU ~%0) tutuyor.

Henüz ölçülmedi: pencere birkaç kez açılıp kapandıktan sonra belleğin tekrar boşta değerine inmesi.
## 2026-12-05 · Saydam görev çubuğu modülü (src/taskbar.rs)

Modülü Antigravity yazdı (gemini-4-hydrogen-high); ayrı bir test ajanı ölçtü.

| Durum | CPU | Private |
|---|---|---|
| Boşta, 30 sn | %0,00 (tepe %0,00) | 2,9 MB |
| Fare sürekli hareket ederken, 15 sn (~590 hareket) | %0,00 (10 sn'de ~31 ms CPU zamanı) | 2,9 MB |

Bulunan ve düzeltilen hatalar:
- `SetWindowCompositionAttribute` SDK'daki user32.lib'de yok → `kind = "raw-dylib"` ile bağlandı.
- "Normal" görünüm için `ACCENT_DISABLED` uygulamak Windows'un varsayılan (bulanık duvar kağıdı) görünümünü geri getirmiyor, görev çubuğunu düz renge sabitliyor. Düzeltme: normale dönerken görev çubuğuna `WM_DWMCOMPOSITIONCHANGED` gönderiliyor; Flux görev çubuğunu hiç saydam yapmadıysa ona dokunmuyor. Düzeltmeden sonra, pencere büyütülmüşken görev çubuğu başlangıçtaki görünümle birebir aynı (fark 0,00).

Henüz doğrulanmadı: saydam durumun kendisi (test sırasında kullanıcının bir penceresi büyütülmüştü), birden fazla monitör.
**Sonuç (aynı gün):** Saydam durum denendiğinde çalışmadı. Doğrudan deneme: `ACCENT_ENABLE_TRANSPARENTGRADIENT` görev çubuğunu saydam değil, biraz açık düz bir tona çeviriyor; yeşil renk denemesi de yalnızca hafifçe karıştı. Windows 11 XAML görev çubuğu kendi dolgusunu üstte çiziyor. Modül Flux'tan çıkarıldı; TranslucentTB kullanılıyor. Öğrenilen: görev çubuğunu Windows'un varsayılan görünümüne döndürmek için `WM_DWMCOMPOSITIONCHANGED` (0x031E) gönder.

## 2026-12-05 · Medya kontrolü (src/media.rs)

Windows medya oturumu API'si (GSMTC); kalıcı iş parçacığı yok, Windows olaylarıyla güncellenir. İlerleme çubuğu yalnızca pencere açıkken saniyede bir okunur. Kapak Windows'un kendi çözücüsüyle 64×64 RGBA'ya küçültülür (16 KB).

| Durum | CPU | Private |
|---|---|---|
| Boşta, YouTube Music çalarken, pencere gizli, 20 sn | %0,00 | 4,0 MB (WS 14 MB) |

Doğrulandı (ekran görüntüsüyle): kapak, başlık, sanatçı, uygulama adı, ilerleme (3 sn arayla 0:03 → 0:06), "sonr" yazınca "Sonraki parça" komutu.
Kullanıcı doğruladı: karttaki düğmeler ve kısayollar (Ctrl+Alt+Home / PageUp / PageDown) çalan uygulamayı kontrol ediyor.
Not: Ctrl+Alt+Space bu bilgisayarda başka bir programca alınmış; oynat/duraklat Ctrl+Alt+Home'a taşındı.
## 2026-12-05 · Pano geçmişi (src/clipboard.rs)

Görünmez bir mesaj penceresi Windows'un WM_CLIPBOARDUPDATE bildirimini alır; sorgulama yok. Geçmiş yalnızca bellekte (diske yazılmaz): en fazla 100 öğe, toplam 2 MB, tek öğe en fazla 256 KB.

| Durum | CPU | Private |
|---|---|---|
| Boşta, pencere gizli, 20 sn | %0,00 | 4,2 MB (WS 14 MB) |

Doğrulandı (ekran görüntüsüyle): kopyalanan metinler listede, tekrar kopyalanan metin en üste taşınıyor, çok satırlı metin tek satır önizlemeyle gösteriliyor, `ExcludeClipboardContentFromMonitorProcessing` işaretli (parola yöneticisi) içerik kaydedilmiyor.
Kullanıcı doğruladı: Ctrl+Alt+V ile seçip Enter'la önceki pencereye yapıştırma çalışıyor. Shift+Enter (sadece kopyala) ayrıca denenmedi.
## 2026-12-07 · Pencere yönetimi (src/winmgmt.rs)

Kodu bir Claude alt ajanı yazdı; ayrı bir test ajanı (Sonnet) kendi açtığı deneme penceresiyle doğruladı. Sorgulama yok; yalnızca kısayol ya da komutla çalışır.

| Deneme (çalışma alanı 0,0,1920,1020, DPI %125) | Sonuç |
|---|---|
| Ctrl+Alt+← / → | Görünen çerçeve tam sol / sağ yarıda (0 px sapma) |
| Ctrl+Alt+↓ (ortala) | 1 px sapma, tolerans içinde |
| Ctrl+Alt+↑ iki kez | Büyüt, sonra önceki konuma dön |
| Komut "sag alt" | Sağ alt çeyrek, birebir |
| Komut "ustte tut" | WS_EX_TOPMOST açıldı |
| Boşta, 20 sn | CPU %0,00, private 3,5 MB |

Doğrulanmadı: diğer monitöre taşıma (tek monitör), yönetici pencereleri, üst/alt yarı ve diğer köşe komutları canlı denenmedi.
## 2026-12-07 · Arama iyileştirmesi (src/apps.rs)

Kademeli sıralama (tam > başlangıç > kelime başı > baş harfler > içinde geçen > sıkı bulanık), Türkçe harf katlama, açma sıklığı (`%APPDATA%\Flux\launches.tsv`), Store uygulamaları (AppsFolder, en fazla 60 sn'de bir taranır). nucleo-matcher kaldırıldı. Kodu Claude alt ajanı yazdı, ayrı test ajanı (Sonnet) doğruladı; 27 birim testi geçiyor.

| Sorgu | Sonuç |
|---|---|
| sonr | Alakasız uygulama yok (yalnız web araması) |
| chr | Google Chrome, Character Map |
| vsc | Visual Studio Code |
| hesap / ayar / whats / foto | Hesap Makinesi / Ayarlar / WhatsApp / Fotoğraflar (Store uygulamaları) |
| Hesap Makinesi'ni Enter ile açma | Açıldı, launches.tsv'ye `shell:AppsFolder\…` satırı yazıldı |

| Kaynak | Değer |
|---|---|
| Boşta CPU | %0 |
| Boşta private bellek | 5,2–6,4 MB (önceki 3,5 MB; artışın kaynağı kesin ölçülemedi, Store taramasının yüklediği Windows kabuk dosyaları olası) |
| Açılışta tarama + arayüz | ~0,5 sn, ~190–300 ms CPU (üst sınır) |

Bilinen sınır: Flux başladıktan sonraki ilk ~0,6 sn'de Store uygulamaları henüz listede değil (tarama arka planda sürüyor). `--activate` deneme parametresi bu yüzden yanlış uygulamayı açabildi.
## 2026-12-07 · Hızlı ayarlar (audio.rs, theme.rs, display.rs) ve aydınlık tema

Kodu Claude alt ajanı yazdı; ayrı test ajanı (Sonnet) canlı denedi ve tüm ayarları geri yükledi (bağımsız okumayla doğrulandı). 38 birim testi geçiyor.

| Deneme | Sonuç |
|---|---|
| `ses` listesi | 2 çıkış cihazı, varsayılan işaretli, "Ses: %100 (sessiz)" doğru |
| `ses 37` / `sessiz` | Ses 0,37 oldu; sessiz aç/kapat doğru |
| Varsayılan cihaz değişimi | Üç rolde de değişti ve geri alındı |
| `aydınlık` / `karanlık` | Kayıt defteri 1/1 ↔ 0/0; Flux paleti temayı izliyor |
| `parlaklık 40` | WMI 40 oldu, 100'e geri alındı |
| Boşta | CPU %0, private 6,5 MB |

Bulunan sorunlar (düzeltilmedi):
- Cihaz değiştirildikten hemen sonraki listede ses/sessiz değeri bayat (eski cihazınki); bar yeniden açılınca doğru.
- `ses 100` bir denemede sessizi kapattı; kaynağı kesin değil (Windows/sürücü olabilir).
- Bar uzun süre açık kalınca fare tıklamasının çalışmadığı bir gözlem var; nedeni incelenmedi.
- `--activate` deneme parametresi, arka planda gelen parlaklık öğelerinden önce çalışıyor (yalnız deneme aracı sınırı).
**Düzeltme (aynı gün, Antigravity gemini-4-hydrogen-medium):** cihaz değişiminden ~300 ms sonra liste bir kez daha yenileniyor; `ses N` artık sessiz durumunu koruyor. Derleme ve 38 birim testi geçti; kullanıcı canlı doğruladı (cihaz değişiminde yeni seviye görünüyor, `ses 50` sessizi koruyor). Uzun açık kalan çubukta tıklama sorunu düzeltilmedi: büyük olasılıkla deneme modunun (odak kaybında gizlenmeme) bir yan etkisi, kesin değil.

## 2026-12-07 · Sürüm 3 (Antigravity gemini-4-hydrogen-high)

Kısaltmalar (snippets.rs), notlar/yapılacaklar (notes.rs), profiller (profiles.rs), odak zamanlayıcısı (focus.rs), dosya arama (filesearch.rs, Windows Arama dizini). Kodu Antigravity yazdı; derleme, 62 birim testi ve canlı denemeyi Claude yaptı (kullanıcı dosyaları yedeklenip geri yüklendi).

| Deneme | Sonuç |
|---|---|
| `;` | ;saat, ;tarih, ;tarihsaat doğru değerlerle listelendi |
| `yap flux deneme` → `notlar` → Enter | `- [ ] flux deneme` eklendi, `[x]` oldu |
| `odak 1` | 1 dk sonra ses + "Odak süresi bitti (1 dk)"; beklerken CPU %0 |
| Profil `notepad.exe \| sağ yarı` | İlk sürümde yerleşmedi (Not Defteri başka süreçte açılıyor); düzeltmeden sonra 960,0,1920,1020 |
| `dosya pdf` | 3 sn içinde 8 sonuç (İndirilenler, Belgeler) |
| Boşta | CPU %0, private 5,8 MB |

Doğrulanmadı: Enter ile kısaltma yapıştırma (Claude penceresine gitmemesi için denenmedi), dosya aramasında Shift+Enter, dosya aramasından sonra belleğin boşta değere dönmesi, shell:AppsFolder hedefli profillerde yerleştirme (bilerek desteklenmiyor).

## 2026-12-07 · Kurulum (src/install.rs, Antigravity gemini-4-hydrogen-high)

`--install` / `--uninstall`, Windows ile başlat (HKCU Run), Uygulamalar listesi kaydı, Başlat menüsü kısayolu, tek kopya (adlandırılmış mutex + mesaj penceresi). Kaldırma yalnızca kurulu flux.exe'yi ve boş klasörü siler; %APPDATA%\Flux korunur. Derleme ve 65 birim testi geçti. Kullanıcı kendisi kurdu ve çalıştığını doğruladı (kontrol listesinin ayrıntıları tek tek raporlanmadı).

## 2026-12-07 · Yönetici olarak açma (Antigravity gemini-4-hydrogen-medium)

Komut çubuğunda Ctrl+Shift+Enter: ShellExecuteExW `runas`; UAC iptali hata sayılmaz; Terminal için `wt.exe` yedeği. Derleme ve 67 birim testi geçti; kullanıcı kurulu Flux'ı güncelleyip Terminal'i yönetici olarak açtı (doğrulandı).

## 2026-12-07 · Bağlantıyı doğrudan açma (src/url.rs, Antigravity gemini-4-hydrogen-medium)

Bağlantıya benzeyen sorguda (https://, www., localhost, IP, bilinen uzantılı alan adı) en üstte "Bağlantıyı aç". 69 birim testi geçti. Ekran görüntüsüyle doğrulandı: github.com ve google.com.tr/arama bağlantı olarak tanındı, main.rs tanınmadı. İlk denemede Antigravity proje yolunu yanlış yazdığı için (4a74 → 4a47) okuma reddedildi; göreli yol talimatıyla düzeldi.

**Bulgu:** Kurulum yönetici terminalinden çalıştırılınca kurulu Flux yönetici yetkisiyle başlıyor ve ondan açılan her uygulama da yönetici oluyor. Kullanıcı Flux'ı kapatıp normal açarak düzeltti; kurulum düzeltildi (Antigravity hydrogen-medium; yönetici olarak çalışırsa Flux'ı Explorer kabuğu üzerinden normal yetkiyle başlatır, yedek explorer.exe). 70 birim testi geçti; kullanıcı yönetici terminalinden güncelledi, kurulu Flux normal yetkiyle başladı (doğrulandı).

## 2026-12-07 · Yol açma ve tamamlama (src/pathopen.rs, Antigravity gemini-4-hydrogen-medium)

Sürücü harfli, UNC, %DEĞİŞKEN% ve ~ yolları tanınır; en üstte "Aç: <yol>", altında klasör içeriği önerileri (ağ yollarında disk erişimi yok). 74 birim testi geçti. Ekran görüntüsüyle doğrulandı: C:\Users\Public\Desktop → Aç (Klasör); C:\Users\Pub → Public\; %USERPROFILE%\Desk → Desktop\; github.com yine bağlantı olarak tanındı. Kullanıcı kurulu Flux'ı güncelleyip doğruladı.

## 2026-12-09 · Yan panel: medya + donanım izleme (hwmon.rs)

Kod: Antigravity (yan panel ve ölçüm gemini-4-neon-high; bellek düzeltmeleri gemini-4-hydrogen-high). 81 birim testi geçti. Claude derleyip ölçtü.

| Sürüm | Gizli başlangıç | Panel açıkken | Bir aç/kapa sonrası |
|---|---|---|---|
| İlk sürüm (PDH + NVML ana süreçte) | 5,6 MB | 34,6 MB | 33,4 MB (geri bırakılmıyor) |
| PDH kaldırıldı | 6,3 MB | 29,5 MB | 29,5 MB |
| NVML yardımcı süreçte (`flux.exe --gpu-agent`) | 5,8 MB | 9,4 MB (+ yardımcı 22,3 MB) | **9,0 MB**, yardımcı kapanır |

CPU açıkken ve kapalıyken %0. Ayrı süreçte ölçüldü: `nvmlInit_v2` ~20,5 MB özel bellek ayırıyor ve `nvmlShutdown` + `FreeLibrary` sonrasında geri vermiyor. Yardımcı süreç ana Flux zorla kapatılınca 3 sn içinde kapandı.

Ekranda doğrulandı: Medya kutusu (kapak, ilerleme, düğmeler, kısayol ipucu), Sistem kutusu (CPU, RAM, GPU %/°C/VRAM, ağ, C: boş alanı, pil). Disk etkinlik yüzdesi PDH ile birlikte kaldırıldı. CPU sıcaklığı gösterilmiyor (yönetici/sürücü gerektiriyor). Kullanıcı kurulu Flux'ı güncelleyip komut çubuğu içi Alt+P / Alt+oklar kısayollarını doğruladı.