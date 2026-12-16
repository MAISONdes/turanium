//! Typed quick commands in Search: volume, brightness, Windows theme, notes
//! and tasks. Keywords are matched in both English and Turkish with Turkish
//! character folding.

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};
use windows::core::{PCWSTR, w};

use super::{Found, Target, fold};
use crate::controls::audio::Audio;
use crate::controls::display::Display;
use crate::controls::registry;
use crate::i18n::{tr, trf};

const PERSONALIZE_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const APPS_LIGHT: PCWSTR = w!("AppsUseLightTheme");
const SYSTEM_LIGHT: PCWSTR = w!("SystemUsesLightTheme");

/// An executable Search command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    SetVolume(u8),
    ToggleMute,
    SetBrightness(u8),
    /// Informational row when typing "brightness" without a number.
    BrightnessInfo,
    SetTheme { light: bool },
    AddNote(String),
    AddTodo(String),
}

/// Requested Windows theme direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeReq {
    Dark,
    Light,
    /// Toggle away from whatever is active now.
    Toggle,
}

/// Parsed intent before live system state is applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandQuery {
    Audio,
    SetVolume(u8),
    MuteToggle,
    Brightness(Option<u8>),
    Theme(ThemeReq),
    AddNote(String),
    AddTodo(String),
}

/// Audio device status read on a background thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioState {
    #[default]
    Unknown,
    Unavailable,
    Ready(u8, bool),
}

/// Live system state used to build command rows without blocking the UI thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandState {
    pub audio: AudioState,
    /// Current screen brightness (0..=100), or `None` when unsupported or unread.
    pub brightness: Option<u8>,
    /// Whether Windows apps currently use the light theme, once read.
    pub light_theme: Option<bool>,
}

const AUDIO_WORDS: &[&str] = &["ses", "sound", "volume", "audio", "hoparlör", "kulaklık"];
const MUTE_WORDS: &[&str] = &["sessiz", "sessize al", "sesi aç", "mute", "unmute"];
const BRIGHT_WORDS: &[&str] = &["parlaklık", "parlak", "brightness"];
const DARK_WORDS: &[&str] = &["karanlık", "karanlık mod", "koyu", "koyu tema", "dark", "dark mode"];
const LIGHT_WORDS: &[&str] = &["aydınlık", "aydınlık mod", "açık tema", "light", "light mode"];
const THEME_WORDS: &[&str] = &["tema", "theme"];

/// Parses `"40"`, `"%40"`, `"40%"` into `0..=100` (clamping negatives to 0 and
/// large numbers to 100).
pub fn parse_percent(tok: &str) -> Option<u8> {
    let t = tok.trim_matches('%');
    let (neg, digits) = match t.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, t),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if neg {
        return Some(0);
    }
    Some(digits.parse::<u64>().map_or(100, |n| n.min(100)) as u8)
}

/// Parses `q` into any matching command intents.
pub fn parse(q: &str) -> Vec<CommandQuery> {
    let trimmed = q.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Note and task creation take everything after the command word verbatim.
    if let Some(pos) = trimmed.find(char::is_whitespace) {
        let head = fold(&trimmed[..pos]);
        let body = trimmed[pos..].trim();
        if !body.is_empty() {
            match head.as_str() {
                "not" | "note" => return vec![CommandQuery::AddNote(body.to_string())],
                "yap" | "todo" => return vec![CommandQuery::AddTodo(body.to_string())],
                _ => {}
            }
        }
    }

    let folded = fold(trimmed);
    let mut words: Vec<&str> = folded.split_whitespace().collect();
    let num = if words.len() >= 2 { words.last().and_then(|w| parse_percent(w)) } else { None };
    if num.is_some() {
        words.pop();
    }
    let kw = words.join(" ");
    let len = kw.chars().count();
    if len < 3 {
        return Vec::new();
    }

    let hit = |list: &[&str]| list.iter().any(|w| fold(w).starts_with(&kw));
    let bright = hit(BRIGHT_WORDS);

    let mut out = Vec::new();
    match num {
        Some(n) => {
            if hit(AUDIO_WORDS) {
                out.push(CommandQuery::SetVolume(n));
            }
            if bright {
                out.push(CommandQuery::Brightness(Some(n)));
            }
        }
        None => {
            let audio = hit(AUDIO_WORDS);
            if audio {
                out.push(CommandQuery::Audio);
            }
            // The audio row already offers mute/unmute.
            if !audio && hit(MUTE_WORDS) {
                out.push(CommandQuery::MuteToggle);
            }
            if hit(DARK_WORDS) {
                out.push(CommandQuery::Theme(ThemeReq::Dark));
            }
            if hit(LIGHT_WORDS) {
                out.push(CommandQuery::Theme(ThemeReq::Light));
            }
            if hit(THEME_WORDS) {
                out.push(CommandQuery::Theme(ThemeReq::Toggle));
            }
            if bright {
                out.push(CommandQuery::Brightness(None));
            }
        }
    }
    out
}

pub fn needs_audio(queries: &[CommandQuery]) -> bool {
    queries.iter().any(|c| matches!(c, CommandQuery::Audio | CommandQuery::SetVolume(_) | CommandQuery::MuteToggle))
}

pub fn needs_brightness(queries: &[CommandQuery]) -> bool {
    queries.iter().any(|c| matches!(c, CommandQuery::Brightness(_)))
}

pub fn needs_theme(queries: &[CommandQuery]) -> bool {
    queries.iter().any(|c| matches!(c, CommandQuery::Theme(_)))
}

/// Target theme (`true` = light) if `req` would actually change it.
pub fn theme_target(req: ThemeReq, light_now: bool) -> Option<bool> {
    match req {
        ThemeReq::Dark => light_now.then_some(false),
        ThemeReq::Light => (!light_now).then_some(true),
        ThemeReq::Toggle => Some(!light_now),
    }
}

/// Registry DWORD value to light-theme flag (`0` or missing is dark).
pub fn light_from_dword(v: Option<u32>) -> bool {
    v.is_some_and(|v| v != 0)
}

/// Builds the result rows for `q` given the current known `state`.
pub fn rows(q: &str, state: &CommandState) -> Vec<Found> {
    let queries = parse(q);
    if queries.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<Found> = Vec::new();
    for query in queries {
        match query {
            CommandQuery::Audio => {
                let AudioState::Ready(v, muted) = state.audio else { continue };
                let (name, detail) = if muted {
                    (trf("Volume {}% (muted)", &[&v]), tr("Unmute").into())
                } else {
                    (trf("Volume {}%", &[&v]), tr("Mute").into())
                };
                out.push(Found { name, detail, target: Target::Command(Command::ToggleMute) });
            }
            CommandQuery::SetVolume(n) => {
                if state.audio == AudioState::Unavailable {
                    continue;
                }
                let detail = match state.audio {
                    AudioState::Ready(v, _) => trf("Volume {}%", &[&v]),
                    AudioState::Unknown => tr("Volume").into(),
                    AudioState::Unavailable => continue,
                };
                out.push(Found { name: trf("Set volume to {}%", &[&n]), detail, target: Target::Command(Command::SetVolume(n)) });
            }
            CommandQuery::MuteToggle => {
                let AudioState::Ready(v, muted) = state.audio else { continue };
                let name = if muted { tr("Unmute") } else { tr("Mute") }.into();
                out.push(Found { name, detail: trf("Volume {}%", &[&v]), target: Target::Command(Command::ToggleMute) });
            }
            CommandQuery::Brightness(n) => {
                let Some(cur) = state.brightness else { continue };
                match n {
                    Some(level) => out.push(Found {
                        name: trf("Set brightness to {}%", &[&level]),
                        detail: trf("Brightness {}%", &[&cur]),
                        target: Target::Command(Command::SetBrightness(level)),
                    }),
                    None => out.push(Found {
                        name: trf("Brightness {}%", &[&cur]),
                        detail: tr("Type a number, 0–100").into(),
                        target: Target::Command(Command::BrightnessInfo),
                    }),
                }
            }
            CommandQuery::Theme(req) => {
                let Some(light_now) = state.light_theme else { continue };
                let Some(target_light) = theme_target(req, light_now) else { continue };
                let target = Target::Command(Command::SetTheme { light: target_light });
                if out.iter().any(|f| f.target == target) {
                    continue;
                }
                let name = if target_light { tr("Switch to light mode") } else { tr("Switch to dark mode") }.into();
                out.push(Found { name, detail: tr("Theme").into(), target });
            }
            CommandQuery::AddNote(text) => {
                out.push(Found {
                    name: trf("Add note: {}", &[&text]),
                    detail: tr("Notes").into(),
                    target: Target::Command(Command::AddNote(text)),
                });
            }
            CommandQuery::AddTodo(text) => {
                out.push(Found {
                    name: trf("Add task: {}", &[&text]),
                    detail: tr("Todo").into(),
                    target: Target::Command(Command::AddTodo(text)),
                });
            }
        }
    }
    out
}

/// Reads master speaker volume (0..=100) and mute state. Call on a COM thread.
pub fn read_audio() -> Option<(u8, bool)> {
    let (level, muted) = Audio::new().ok()?.volume()?;
    Some(((level.clamp(0.0, 1.0) * 100.0).round() as u8, muted))
}

/// Sets master speaker volume (0..=100) and returns the actual `(volume, muted)`
/// read back from the endpoint.
pub fn set_volume(pct: u8) -> Option<(u8, bool)> {
    let pct = pct.min(100);
    let audio = Audio::new().ok()?;
    audio.set_volume(f32::from(pct) / 100.0).ok()?;
    let (level, muted) = audio.volume()?;
    Some(((level.clamp(0.0, 1.0) * 100.0).round() as u8, muted))
}

/// Toggles speaker mute and returns the new `(volume, muted)`.
pub fn toggle_mute() -> Option<(u8, bool)> {
    let audio = Audio::new().ok()?;
    let (level, muted) = audio.volume()?;
    let next = !muted;
    audio.set_speaker_mute(next).ok()?;
    Some(((level.clamp(0.0, 1.0) * 100.0).round() as u8, next))
}

/// Reads screen brightness (0..=100), or `None` if no screen supports it.
pub fn read_brightness() -> Option<u8> {
    let level = Display::new().brightness()?;
    Some((level.clamp(0.0, 1.0) * 100.0).round() as u8)
}

/// Sets screen brightness (0..=100) and returns the new level on success.
pub fn set_brightness(pct: u8) -> Option<u8> {
    let pct = pct.min(100);
    Display::new().set_brightness(f32::from(pct) / 100.0).then_some(pct)
}

/// Reads whether Windows apps currently use the light theme.
pub fn read_light_theme() -> bool {
    light_from_dword(registry::read_number(PERSONALIZE_KEY, APPS_LIGHT))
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

#[cfg(test)]
mod tests {
    use super::CommandQuery::*;
    use super::ThemeReq::*;
    use super::*;

    #[test]
    fn audio_and_mute_keywords_match_in_english_and_turkish() {
        assert_eq!(parse("ses"), vec![Audio]);
        assert_eq!(parse("Sound"), vec![Audio]);
        assert_eq!(parse("volume"), vec![Audio]);
        assert_eq!(parse("hoparlör"), vec![Audio]);
        assert_eq!(parse("hoparlor"), vec![Audio]);
        assert_eq!(parse("KULAKLIK"), vec![Audio]);
        assert_eq!(parse("aud"), vec![Audio]);
        // Two-letter prefixes must not trigger commands.
        assert!(parse("se").is_empty());
        assert_eq!(parse("sessiz"), vec![MuteToggle]);
        assert_eq!(parse("mute"), vec![MuteToggle]);
        assert_eq!(parse("unmute"), vec![MuteToggle]);
    }

    #[test]
    fn volume_numbers_accept_percent_signs_and_clamp_to_range() {
        assert_eq!(parse("ses 40"), vec![SetVolume(40)]);
        assert_eq!(parse("volume 75"), vec![SetVolume(75)]);
        assert_eq!(parse("sound 20"), vec![SetVolume(20)]);
        assert_eq!(parse("ses %30"), vec![SetVolume(30)]);
        assert_eq!(parse("ses 30%"), vec![SetVolume(30)]);
        assert_eq!(parse("ses 150"), vec![SetVolume(100)]);
        assert_eq!(parse("ses 99999999999999999999999"), vec![SetVolume(100)]);
        assert_eq!(parse("ses -5"), vec![SetVolume(0)]);
        assert_eq!(parse("ses 0"), vec![SetVolume(0)]);
    }

    #[test]
    fn brightness_requires_three_letters_and_folds_turkish() {
        assert_eq!(parse("parlaklık"), vec![Brightness(None)]);
        assert_eq!(parse("parlaklik 60"), vec![Brightness(Some(60))]);
        assert_eq!(parse("PARLAKLIK 60"), vec![Brightness(Some(60))]);
        assert_eq!(parse("parlak 200"), vec![Brightness(Some(100))]);
        assert_eq!(parse("brightness 5"), vec![Brightness(Some(5))]);
        // Two letters must not trigger WMI/DDC probing ("pa" for Paint).
        assert!(parse("pa").is_empty());
        assert_eq!(parse("par"), vec![Brightness(None)]);
        // Unsupported display yields no brightness rows.
        assert!(rows("parlaklık 60", &CommandState::default()).is_empty());
        let supported = CommandState { brightness: Some(80), ..CommandState::default() };
        assert_eq!(rows("parlaklık 60", &supported)[0].target, Target::Command(Command::SetBrightness(60)));
    }

    #[test]
    fn theme_keywords_only_offer_a_change_from_the_current_theme() {
        assert_eq!(parse("karanlık"), vec![Theme(Dark)]);
        assert_eq!(parse("karanlik mod"), vec![Theme(Dark)]);
        assert_eq!(parse("koyu"), vec![Theme(Dark)]);
        assert_eq!(parse("dark"), vec![Theme(Dark)]);
        assert_eq!(parse("aydınlık"), vec![Theme(Light)]);
        assert_eq!(parse("Açık tema"), vec![Theme(Light)]);
        assert_eq!(parse("light"), vec![Theme(Light)]);
        assert_eq!(parse("tema"), vec![Theme(Toggle)]);
        assert_eq!(parse("theme"), vec![Theme(Toggle)]);

        assert_eq!(theme_target(Dark, true), Some(false));
        assert_eq!(theme_target(Dark, false), None);
        assert_eq!(theme_target(Light, false), Some(true));
        assert_eq!(theme_target(Light, true), None);
        assert_eq!(theme_target(Toggle, true), Some(false));
        assert_eq!(theme_target(Toggle, false), Some(true));

        let dark_now = CommandState { light_theme: Some(false), ..CommandState::default() };
        assert!(rows("karanlık", &dark_now).is_empty());
        assert_eq!(rows("aydınlık", &dark_now)[0].target, Target::Command(Command::SetTheme { light: true }));
        assert_eq!(rows("tema", &dark_now)[0].target, Target::Command(Command::SetTheme { light: true }));
    }

    #[test]
    fn note_and_todo_commands_require_a_body_and_leave_bare_words_alone() {
        assert_eq!(parse("not deneme"), vec![AddNote("deneme".into())]);
        assert_eq!(parse("note  buy milk "), vec![AddNote("buy milk".into())]);
        assert_eq!(parse("NOT toplantı notu"), vec![AddNote("toplantı notu".into())]);
        assert_eq!(parse("yap ekmek al"), vec![AddTodo("ekmek al".into())]);
        assert_eq!(parse("todo pay rent friday"), vec![AddTodo("pay rent friday".into())]);
        assert!(parse("not").is_empty());
        assert!(parse("note").is_empty());
        assert!(parse("yap").is_empty());
        assert!(parse("todo").is_empty());
        assert!(parse("notepad").is_empty());
    }

    #[test]
    fn too_short_and_unrelated_queries_produce_no_commands() {
        for q in ["", "s", "ko", "li", "ta", "mu", "pa", "se", "da", "te", "se 40", "40", "chrome", "tema 40", "sessiz 40"] {
            assert!(parse(q).is_empty(), "{q:?}");
        }
    }

    #[test]
    fn theme_registry_dword_maps_zero_and_missing_to_dark() {
        assert!(!light_from_dword(None));
        assert!(!light_from_dword(Some(0)));
        assert!(light_from_dword(Some(1)));
        assert!(light_from_dword(Some(2)));
    }

    #[test]
    fn volume_rows_are_hidden_without_a_device_and_shown_while_it_is_not_yet_read() {
        let none = CommandState { audio: AudioState::Unavailable, ..CommandState::default() };
        assert!(rows("ses 40", &none).is_empty());
        assert!(rows("ses", &none).is_empty());
        // Until the device has answered, setting a volume is offered but the plain word is not.
        let unknown = CommandState::default();
        assert_eq!(rows("ses 40", &unknown)[0].target, Target::Command(Command::SetVolume(40)));
        assert!(rows("ses", &unknown).is_empty());
        let ready = CommandState { audio: AudioState::Ready(30, true), ..CommandState::default() };
        assert_eq!(rows("ses", &ready)[0].target, Target::Command(Command::ToggleMute));
        assert_eq!(rows("ses", &ready)[0].detail, "Unmute");
    }

    #[test]
    fn turkish_capitals_and_dotless_letters_fold_to_ascii() {
        assert_eq!(fold("İŞÇĞÜÖI"), "iscguoi");
        assert_eq!(fold("ıüşöçğ"), "iusocg");
        assert_eq!(parse("KARANLIK"), vec![Theme(Dark)]);
        assert_eq!(parse("PARLAKLIK"), vec![Brightness(None)]);
        assert_eq!(parse("AYDINLIK"), vec![Theme(Light)]);
    }

    #[test]
    fn the_same_theme_is_never_offered_twice_for_one_query() {
        let light_now = CommandState { light_theme: Some(true), ..CommandState::default() };
        // "d" has no command, "dark" and "koyu tema" both only switch to dark.
        assert_eq!(rows("dark", &light_now).len(), 1);
        assert_eq!(rows("koyu tema", &light_now).len(), 1);
        // Neither changes anything when the theme is already dark.
        let dark_now = CommandState { light_theme: Some(false), ..CommandState::default() };
        assert!(rows("dark", &dark_now).is_empty());
        // Until the theme is read, no theme row is offered.
        assert!(rows("dark", &CommandState::default()).is_empty());
    }

    #[test]
    fn a_note_keeps_the_text_as_typed() {
        let rows = rows("NOT Toplantı ÇARŞAMBA 14:00", &CommandState::default());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].target, Target::Command(Command::AddNote("Toplantı ÇARŞAMBA 14:00".into())));
        assert_eq!(rows[0].detail, "Notes");
    }
}
