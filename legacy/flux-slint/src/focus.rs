//! Odak zamanlayıcısı (Pomodoro): komut çubuğundan odak veya mola oturumu
//! başlatır, bitişte tek seferlik zamanlayıcı ile ses çalar ve komut çubuğunu açar.
//!
//! Kaynak kuralı: saniyede bir tıklayan zamanlayıcı veya arka plan iş parçacığı
//! yoktur. Kalan süre yalnızca kullanıcı sorgu yazdığında o anki zamandan
//! hesaplanır; bitiş için yalnızca tek seferlik bir `Timer` kurulur.

use std::time::{Duration, Instant};

use crate::snippets::LocalDateTime;

pub const DEFAULT_FOCUS_MINUTES: u32 = 25;
pub const DEFAULT_BREAK_MINUTES: u32 = 5;
pub const MIN_MINUTES: u32 = 1;
pub const MAX_MINUTES: u32 = 180;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusKind {
    Focus,
    Break,
}

impl FocusKind {
    pub fn label(self) -> &'static str {
        match self {
            FocusKind::Focus => "Odak",
            FocusKind::Break => "Mola",
        }
    }

    fn id_prefix(self) -> &'static str {
        match self {
            FocusKind::Focus => "focus",
            FocusKind::Break => "break",
        }
    }
}

/// Komut çubuğu öğesinin `id` alanı için çalıştırılabilir odak/mola eylemi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusCommand {
    pub kind: FocusKind,
    pub minutes: u32,
}

impl FocusCommand {
    pub fn id(self) -> String {
        format!("{}:{}", self.kind.id_prefix(), self.minutes)
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let (kind_str, min_str) = id.split_once(':')?;
        let kind = match kind_str {
            "focus" => FocusKind::Focus,
            "break" => FocusKind::Break,
            _ => return None,
        };
        let minutes = min_str.parse::<u32>().ok()?.clamp(MIN_MINUTES, MAX_MINUTES);
        Some(FocusCommand { kind, minutes })
    }

    pub fn title(self) -> String {
        format!("{}: {} dk başlat", self.kind.label(), self.minutes)
    }
}

/// Çalışmakta olan odak veya mola oturumu.
#[derive(Clone, Debug)]
pub struct ActiveSession {
    pub kind: FocusKind,
    pub ends_at: Instant,
    pub end_hm: String,
    pub id: u64,
}

impl ActiveSession {
    pub fn status_title(&self, now: Instant) -> String {
        let rem = format_remaining(remaining_secs_ceil(self.ends_at.saturating_duration_since(now)));
        format!("{}: {} kaldı (bitiş {})", self.kind.label(), rem, self.end_hm)
    }

    pub fn tray_tooltip(&self) -> String {
        format!("Flux · {} bitişi {}", self.kind.label(), self.end_hm)
    }
}

/// Süre bittiğinde komut çubuğunda gösterilecek tek seferlik bilgi öğesi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DoneBanner {
    pub kind: FocusKind,
    pub minutes: u32,
}

impl DoneBanner {
    pub fn title(self) -> String {
        match self.kind {
            FocusKind::Focus => format!("Odak süresi bitti ({} dk)", self.minutes),
            FocusKind::Break => "Mola bitti".to_string(),
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self.kind {
            FocusKind::Focus => "Enter: 5 dk mola başlat",
            FocusKind::Break => "Enter: 25 dk odak başlat",
        }
    }

    pub fn next_command(self) -> FocusCommand {
        match self.kind {
            FocusKind::Focus => FocusCommand {
                kind: FocusKind::Break,
                minutes: DEFAULT_BREAK_MINUTES,
            },
            FocusKind::Break => FocusCommand {
                kind: FocusKind::Focus,
                minutes: DEFAULT_FOCUS_MINUTES,
            },
        }
    }
}

#[derive(Default)]
pub struct Focus {
    active: Option<ActiveSession>,
    done: Option<DoneBanner>,
    next_id: u64,
}

impl Focus {
    pub fn active(&self) -> Option<&ActiveSession> {
        self.active.as_ref()
    }

    pub fn done(&self) -> Option<DoneBanner> {
        self.done
    }

    pub fn clear_done(&mut self) {
        self.done = None;
    }

    /// Yeni bir oturum başlatır ve zamanlayıcı kimliği + aktif oturum bilgisini döndürür.
    pub fn start(&mut self, cmd: FocusCommand, now_mono: Instant, now_local: LocalDateTime) -> &ActiveSession {
        let minutes = cmd.minutes.clamp(MIN_MINUTES, MAX_MINUTES);
        self.done = None;
        self.next_id = self.next_id.wrapping_add(1);
        let (eh, em) = compute_end_hm(now_local.hour, now_local.minute, minutes);
        self.active = Some(ActiveSession {
            kind: cmd.kind,
            ends_at: now_mono + Duration::from_secs(u64::from(minutes) * 60),
            end_hm: format_hm(eh, em),
            id: self.next_id,
        });
        self.active.as_ref().expect("oturum az önce eklendi")
    }

    /// Aktif oturumu durdurur.
    pub fn stop(&mut self) -> bool {
        self.active.take().is_some()
    }

    /// Zamanlayıcı tetiklendiğinde oturumu bitirir; kimlik eşleşirse bilgi öğesi hazırlar.
    pub fn finish(&mut self, id: u64, minutes: u32) -> bool {
        let Some(cur) = self.active.as_ref() else {
            return false;
        };
        if cur.id != id {
            return false;
        }
        let kind = cur.kind;
        self.active = None;
        self.done = Some(DoneBanner { kind, minutes });
        true
    }
}

/// Sorgudan odak/mola komutu çıkarır (`odak`, `pomodoro`, `odak 50`, `mola`, `mola 10`).
pub fn parse_command(q: &str) -> Option<FocusCommand> {
    let folded = crate::apps::fold(q);
    let mut parts = folded.split_whitespace();
    let kw = parts.next()?;
    if kw.chars().count() < 2 {
        return None;
    }
    let kind = if "odak".starts_with(kw) || "pomodoro".starts_with(kw) {
        FocusKind::Focus
    } else if "mola".starts_with(kw) {
        FocusKind::Break
    } else {
        return None;
    };

    let minutes = match (parts.next(), parts.next()) {
        (None, _) => match kind {
            FocusKind::Focus => DEFAULT_FOCUS_MINUTES,
            FocusKind::Break => DEFAULT_BREAK_MINUTES,
        },
        (Some(num_tok), None) => parse_minutes(num_tok)?,
        (Some(_), Some(_)) => return None,
    };

    Some(FocusCommand { kind, minutes })
}

/// Dakika metnini `[1, 180]` aralığına sınırlayarak ayrıştırır.
pub fn parse_minutes(tok: &str) -> Option<u32> {
    let (neg, digits) = match tok.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, tok),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if neg {
        return Some(MIN_MINUTES);
    }
    let val = digits.parse::<u64>().unwrap_or(u64::from(MAX_MINUTES));
    Some(val.clamp(u64::from(MIN_MINUTES), u64::from(MAX_MINUTES)) as u32)
}

/// Kalan süreyi saniye cinsinden yukarı yuvarlar.
pub fn remaining_secs_ceil(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() > 0)
}

/// Kalan saniyeyi `MM:SS` biçiminde döndürür (örn. `12:34`, `04:05`, `120:00`).
pub fn format_remaining(remaining_secs: u64) -> String {
    format!("{:02}:{:02}", remaining_secs / 60, remaining_secs % 60)
}

/// Başlangıç saatine `add_minutes` ekleyerek `(saat, dakika)` döndürür (24 saat döngüsü).
pub fn compute_end_hm(hour: u16, minute: u16, add_minutes: u32) -> (u16, u16) {
    let total = u32::from(hour % 24) * 60 + u32::from(minute % 60) + add_minutes;
    let wrapped = total % (24 * 60);
    ((wrapped / 60) as u16, (wrapped % 60) as u16)
}

/// Saati `SS:DD` biçiminde döndürür (örn. `14:55`).
pub fn format_hm(hour: u16, minute: u16) -> String {
    format!("{:02}:{:02}", hour % 24, minute % 60)
}

/// Windows bilgi bildirim sesini (`MB_ICONASTERISK`) çalar.
pub fn beep() {
    use windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK;
    unsafe extern "system" {
        fn MessageBeep(u_type: u32) -> i32;
    }
    // SAFETY: MessageBeep, user32.dll içinde sabit bayrakla çağrılan standart bildirim sesi işlevidir.
    unsafe {
        MessageBeep(MB_ICONASTERISK.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_focus_and_break_commands() {
        assert_eq!(
            parse_command("odak"),
            Some(FocusCommand {
                kind: FocusKind::Focus,
                minutes: 25
            })
        );
        assert_eq!(
            parse_command("pomodoro"),
            Some(FocusCommand {
                kind: FocusKind::Focus,
                minutes: 25
            })
        );
        assert_eq!(
            parse_command("ODAK 50"),
            Some(FocusCommand {
                kind: FocusKind::Focus,
                minutes: 50
            })
        );
        assert_eq!(
            parse_command("mola"),
            Some(FocusCommand {
                kind: FocusKind::Break,
                minutes: 5
            })
        );
        assert_eq!(
            parse_command("mola 10"),
            Some(FocusCommand {
                kind: FocusKind::Break,
                minutes: 10
            })
        );
        assert_eq!(parse_command("odak 0"), Some(FocusCommand { kind: FocusKind::Focus, minutes: 1 }));
        assert_eq!(parse_command("odak -5"), Some(FocusCommand { kind: FocusKind::Focus, minutes: 1 }));
        assert_eq!(parse_command("odak 300"), Some(FocusCommand { kind: FocusKind::Focus, minutes: 180 }));
        assert_eq!(
            parse_command("mola 99999999999999999999999"),
            Some(FocusCommand {
                kind: FocusKind::Break,
                minutes: 180
            })
        );
        assert_eq!(parse_command("o"), None);
        assert_eq!(parse_command("odak xyz"), None);
        assert_eq!(parse_command("odak 25 fazla"), None);
        assert_eq!(parse_command("chrome"), None);
    }

    #[test]
    fn command_id_roundtrip() {
        let f = FocusCommand {
            kind: FocusKind::Focus,
            minutes: 50,
        };
        assert_eq!(f.id(), "focus:50");
        assert_eq!(FocusCommand::from_id(&f.id()), Some(f));

        let b = FocusCommand {
            kind: FocusKind::Break,
            minutes: 5,
        };
        assert_eq!(b.id(), "break:5");
        assert_eq!(FocusCommand::from_id(&b.id()), Some(b));

        assert_eq!(FocusCommand::from_id("focus:500"), Some(FocusCommand { kind: FocusKind::Focus, minutes: 180 }));
        assert_eq!(FocusCommand::from_id("invalid"), None);
    }

    #[test]
    fn remaining_and_end_time_formatting() {
        assert_eq!(format_remaining(0), "00:00");
        assert_eq!(format_remaining(5), "00:05");
        assert_eq!(format_remaining(754), "12:34");
        assert_eq!(format_remaining(180 * 60), "180:00");

        assert_eq!(remaining_secs_ceil(Duration::from_millis(0)), 0);
        assert_eq!(remaining_secs_ceil(Duration::from_millis(1)), 1);
        assert_eq!(remaining_secs_ceil(Duration::from_secs(60)), 60);

        assert_eq!(compute_end_hm(14, 30, 25), (14, 55));
        assert_eq!(compute_end_hm(23, 50, 25), (0, 15));
        assert_eq!(format_hm(0, 5), "00:05");
        assert_eq!(format_hm(14, 55), "14:55");
    }

    #[test]
    fn session_status_and_done_banner_text() {
        let now = Instant::now();
        let local = LocalDateTime {
            year: 2026,
            month: 12,
            day: 7,
            hour: 14,
            minute: 30,
        };
        let mut focus = Focus::default();
        let sess = focus.start(
            FocusCommand {
                kind: FocusKind::Focus,
                minutes: 25,
            },
            now,
            local,
        );
        assert_eq!(sess.end_hm, "14:55");
        assert_eq!(sess.tray_tooltip(), "Flux · Odak bitişi 14:55");
        assert_eq!(
            sess.status_title(now + Duration::from_secs(12 * 60 + 26)),
            "Odak: 12:34 kaldı (bitiş 14:55)"
        );

        let sid = sess.id;
        assert!(focus.finish(sid, 25));
        let banner = focus.done().unwrap();
        assert_eq!(banner.title(), "Odak süresi bitti (25 dk)");
        assert_eq!(banner.subtitle(), "Enter: 5 dk mola başlat");
        assert_eq!(
            banner.next_command(),
            FocusCommand {
                kind: FocusKind::Break,
                minutes: 5
            }
        );

        let break_banner = DoneBanner {
            kind: FocusKind::Break,
            minutes: 5,
        };
        assert_eq!(break_banner.title(), "Mola bitti");
        assert_eq!(break_banner.subtitle(), "Enter: 25 dk odak başlat");
    }
}
