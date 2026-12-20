//! Typed quick commands in Search: volume, brightness, Windows theme, focus
//! and break timers, window arrangement, notes and tasks. Keywords are matched
//! in both English and Turkish with Turkish character folding.

use super::{Found, Target, fold};
use crate::config::WindowKeys;
use crate::controls::audio::Audio;
use crate::controls::display::Display;
pub use crate::controls::theme::{read_light_theme, set_light_theme};
use crate::i18n::{tr, trf};
use crate::widgets::timer::{MAX_MINUTES, MIN_MINUTES, TimerKind};
use crate::window::arrange;

/// An executable Search command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    SetVolume(u8),
    ToggleMute,
    SetMute(bool),
    SetBrightness(u8),
    /// Informational row when typing "brightness" without a number.
    BrightnessInfo,
    SetTheme { light: bool },
    StartTimer { kind: TimerKind, minutes: u32 },
    Window(arrange::Action),
    AddNote(String),
    AddTodo(String),
}

/// Requested speaker mute direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuteReq {
    Mute,
    Unmute,
    Toggle,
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
    Mute(MuteReq),
    Brightness(Option<u8>),
    Theme(ThemeReq),
    StartFocus(Option<u32>),
    StartBreak(Option<u32>),
    Window(arrange::Action),
    AddNote(String),
    AddTodo(String),
}

/// Target window snapshot captured before Search opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowState {
    pub hwnd: isize,
    pub topmost: bool,
    pub multi_monitor: bool,
    pub keys: WindowKeys,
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
    /// Default `(focus, break)` minutes when the Widgets tab is enabled; `None`
    /// hides focus/break commands in Search.
    pub timer: Option<(u32, u32)>,
    /// Eligible foreground window before Search opened; `None` hides window commands.
    pub window: Option<WindowState>,
}

const AUDIO_WORDS: &[&str] = &["ses", "sound", "volume", "audio", "hoparlör", "kulaklık"];
const MUTE_ON_WORDS: &[&str] = &["sessize al", "mute"];
const MUTE_OFF_WORDS: &[&str] = &["sesi aç", "unmute"];
const MUTE_TOGGLE_WORDS: &[&str] = &["sessiz"];
const BRIGHT_WORDS: &[&str] = &["parlaklık", "parlak", "brightness"];
const DARK_WORDS: &[&str] = &["karanlık", "karanlık mod", "koyu", "koyu tema", "dark", "dark mode"];
const LIGHT_WORDS: &[&str] = &["aydınlık", "aydınlık mod", "açık tema", "light", "light mode"];
const THEME_WORDS: &[&str] = &["tema", "theme"];
const FOCUS_WORDS: &[&str] = &["odak", "pomodoro", "focus"];
const BREAK_WORDS: &[&str] = &["mola", "break"];
const WINDOW_ALL_WORDS: &[&str] = &["pencere", "window"];

struct WindowCmdSpec {
    action: arrange::Action,
    words: &'static [&'static str],
}

const WINDOW_CMDS: &[WindowCmdSpec] = &[
    WindowCmdSpec { action: arrange::Action::LeftHalf, words: &["sol yarı", "left half"] },
    WindowCmdSpec { action: arrange::Action::RightHalf, words: &["sağ yarı", "right half"] },
    WindowCmdSpec { action: arrange::Action::TopHalf, words: &["üst yarı", "top half"] },
    WindowCmdSpec { action: arrange::Action::BottomHalf, words: &["alt yarı", "bottom half"] },
    WindowCmdSpec { action: arrange::Action::TopLeft, words: &["sol üst", "üst sol", "top left"] },
    WindowCmdSpec { action: arrange::Action::TopRight, words: &["sağ üst", "üst sağ", "top right"] },
    WindowCmdSpec { action: arrange::Action::BottomLeft, words: &["sol alt", "alt sol", "bottom left"] },
    WindowCmdSpec { action: arrange::Action::BottomRight, words: &["sağ alt", "alt sağ", "bottom right"] },
    WindowCmdSpec { action: arrange::Action::Maximize, words: &["büyüt", "maximize", "maximise"] },
    WindowCmdSpec { action: arrange::Action::Center, words: &["ortala", "center", "centre"] },
    WindowCmdSpec { action: arrange::Action::NextMonitor, words: &["diğer monitör", "monitör", "next monitor", "monitor"] },
    WindowCmdSpec { action: arrange::Action::ToggleTopmost, words: &["her zaman üstte", "üstte tut", "always on top", "sabitle", "pin"] },
];

/// Parses a duration token into `1..=180` (clamping `<= 0` to 1 and large
/// numbers to 180).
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
    // Focus/break take minutes in 1..=180 rather than a 0..=100 percentage.
    if words.len() == 2 && words[0].chars().count() >= 3
        && let Some(mins) = parse_minutes(words[1])
    {
        let hit_word = |list: &[&str]| list.iter().any(|w| fold(w).starts_with(words[0]));
        if hit_word(FOCUS_WORDS) {
            return vec![CommandQuery::StartFocus(Some(mins))];
        }
        if hit_word(BREAK_WORDS) {
            return vec![CommandQuery::StartBreak(Some(mins))];
        }
    }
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
            // The audio row already offers mute/unmute; otherwise distinguish explicit mute/unmute.
            if !audio {
                if hit(MUTE_OFF_WORDS) {
                    out.push(CommandQuery::Mute(MuteReq::Unmute));
                } else if hit(MUTE_ON_WORDS) && !hit(MUTE_TOGGLE_WORDS) {
                    out.push(CommandQuery::Mute(MuteReq::Mute));
                } else if hit(MUTE_TOGGLE_WORDS) {
                    out.push(CommandQuery::Mute(MuteReq::Toggle));
                }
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
            if hit(FOCUS_WORDS) {
                out.push(CommandQuery::StartFocus(None));
            }
            if hit(BREAK_WORDS) {
                out.push(CommandQuery::StartBreak(None));
            }
            let all_win = hit(WINDOW_ALL_WORDS);
            for spec in WINDOW_CMDS {
                if all_win || hit(spec.words) {
                    out.push(CommandQuery::Window(spec.action));
                }
            }
        }
    }
    out
}

pub fn needs_audio(queries: &[CommandQuery]) -> bool {
    queries.iter().any(|c| matches!(c, CommandQuery::Audio | CommandQuery::SetVolume(_) | CommandQuery::Mute(_)))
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

fn window_action_name(action: arrange::Action, topmost: bool) -> &'static str {
    match action {
        arrange::Action::LeftHalf => tr("Snap left"),
        arrange::Action::RightHalf => tr("Snap right"),
        arrange::Action::TopHalf => tr("Snap top"),
        arrange::Action::BottomHalf => tr("Snap bottom"),
        arrange::Action::TopLeft => tr("Snap top left"),
        arrange::Action::TopRight => tr("Snap top right"),
        arrange::Action::BottomLeft => tr("Snap bottom left"),
        arrange::Action::BottomRight => tr("Snap bottom right"),
        arrange::Action::Maximize => tr("Maximise / restore"),
        arrange::Action::Center => tr("Centre window"),
        arrange::Action::NextMonitor => tr("Move to next monitor"),
        arrange::Action::ToggleTopmost if topmost => tr("Always on top: off"),
        arrange::Action::ToggleTopmost => tr("Always on top: on"),
    }
}

fn window_action_arrow(action: arrange::Action) -> Option<&'static str> {
    match action {
        arrange::Action::LeftHalf => Some("←"),
        arrange::Action::RightHalf => Some("→"),
        arrange::Action::Maximize => Some("↑"),
        arrange::Action::Center => Some("↓"),
        _ => None,
    }
}

fn window_action_detail(action: arrange::Action, keys: WindowKeys) -> String {
    match window_action_arrow(action).and_then(|arrow| keys.hint(arrow)) {
        Some(shortcut) => format!("{} · {shortcut}", tr("Window")),
        None => tr("Window").into(),
    }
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
            CommandQuery::Mute(req) => {
                let AudioState::Ready(v, muted) = state.audio else { continue };
                let next = match req {
                    MuteReq::Mute if !muted => true,
                    MuteReq::Unmute if muted => false,
                    MuteReq::Toggle => !muted,
                    _ => continue,
                };
                let name = if next { tr("Mute") } else { tr("Unmute") }.into();
                let cmd = match req {
                    MuteReq::Toggle => Command::ToggleMute,
                    MuteReq::Mute | MuteReq::Unmute => Command::SetMute(next),
                };
                out.push(Found { name, detail: trf("Volume {}%", &[&v]), target: Target::Command(cmd) });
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
            CommandQuery::StartFocus(mins) => {
                let Some((default_focus, _)) = state.timer else { continue };
                let m = mins.unwrap_or(default_focus);
                out.push(Found {
                    name: trf("Start focus: {} min", &[&m]),
                    detail: tr("Timer").into(),
                    target: Target::Command(Command::StartTimer { kind: TimerKind::Focus, minutes: m }),
                });
            }
            CommandQuery::StartBreak(mins) => {
                let Some((_, default_break)) = state.timer else { continue };
                let m = mins.unwrap_or(default_break);
                out.push(Found {
                    name: trf("Start break: {} min", &[&m]),
                    detail: tr("Timer").into(),
                    target: Target::Command(Command::StartTimer { kind: TimerKind::Break, minutes: m }),
                });
            }
            CommandQuery::Window(action) => {
                let Some(win) = state.window else { continue };
                if action == arrange::Action::NextMonitor && !win.multi_monitor {
                    continue;
                }
                out.push(Found {
                    name: window_action_name(action, win.topmost).into(),
                    detail: window_action_detail(action, win.keys),
                    target: Target::Command(Command::Window(action)),
                });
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

/// Sets speaker mute explicitly and returns the new `(volume, muted)`.
pub fn set_mute(muted: bool) -> Option<(u8, bool)> {
    let audio = Audio::new().ok()?;
    let (level, _) = audio.volume()?;
    audio.set_speaker_mute(muted).ok()?;
    Some(((level.clamp(0.0, 1.0) * 100.0).round() as u8, muted))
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

#[cfg(test)]
mod tests {
    use super::CommandQuery::*;
    use super::ThemeReq::*;
    use super::*;
    use crate::controls::theme::light_from_dword;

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
        assert_eq!(parse("sessiz"), vec![Mute(MuteReq::Toggle)]);
        assert_eq!(parse("sessize al"), vec![Mute(MuteReq::Mute)]);
        assert_eq!(parse("sesi aç"), vec![Mute(MuteReq::Unmute)]);
        assert_eq!(parse("mute"), vec![Mute(MuteReq::Mute)]);
        assert_eq!(parse("unmute"), vec![Mute(MuteReq::Unmute)]);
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
        // Directional mute/unmute only appear when they would change the current mute state.
        assert!(rows("mute", &ready).is_empty());
        assert!(rows("sessize al", &ready).is_empty());
        assert_eq!(rows("unmute", &ready)[0].target, Target::Command(Command::SetMute(false)));
        assert_eq!(rows("sesi aç", &ready)[0].target, Target::Command(Command::SetMute(false)));
        let unmuted = CommandState { audio: AudioState::Ready(30, false), ..CommandState::default() };
        assert!(rows("unmute", &unmuted).is_empty());
        assert_eq!(rows("mute", &unmuted)[0].target, Target::Command(Command::SetMute(true)));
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

    #[test]
    fn focus_and_break_commands_parse_and_clamp_minutes() {
        assert_eq!(parse("odak"), vec![StartFocus(None)]);
        assert_eq!(parse("pomodoro"), vec![StartFocus(None)]);
        assert_eq!(parse("focus"), vec![StartFocus(None)]);
        assert_eq!(parse("ODAK 50"), vec![StartFocus(Some(50))]);
        assert_eq!(parse("mola"), vec![StartBreak(None)]);
        assert_eq!(parse("mola 10"), vec![StartBreak(Some(10))]);
        assert_eq!(parse("break"), vec![StartBreak(None)]);
        assert_eq!(parse("break 3"), vec![StartBreak(Some(3))]);
        assert_eq!(parse("odak 0"), vec![StartFocus(Some(1))]);
        assert_eq!(parse("odak -5"), vec![StartFocus(Some(1))]);
        assert_eq!(parse("odak 500"), vec![StartFocus(Some(180))]);
        assert_eq!(parse("odak 99999999999999999999999"), vec![StartFocus(Some(180))]);
        assert!(parse("odak xyz").is_empty());
        assert!(parse("odak 25 fazla").is_empty());
        assert!(parse("od").is_empty());
        assert!(parse("mo").is_empty());
    }

    #[test]
    fn focus_and_break_rows_follow_widgets_availability_and_defaults() {
        // Hidden when the Widgets tab is off.
        let hidden = CommandState::default();
        for q in ["odak", "odak 50", "mola 10", "focus", "break 3"] {
            assert!(rows(q, &hidden).is_empty(), "{q}");
        }
        let enabled = CommandState { timer: Some((45, 10)), ..CommandState::default() };
        assert_eq!(rows("odak", &enabled)[0].target, Target::Command(Command::StartTimer { kind: TimerKind::Focus, minutes: 45 }));
        assert_eq!(rows("odak 50", &enabled)[0].target, Target::Command(Command::StartTimer { kind: TimerKind::Focus, minutes: 50 }));
        assert_eq!(rows("mola", &enabled)[0].target, Target::Command(Command::StartTimer { kind: TimerKind::Break, minutes: 10 }));
        assert_eq!(rows("mola 10", &enabled)[0].target, Target::Command(Command::StartTimer { kind: TimerKind::Break, minutes: 10 }));
        assert_eq!(rows("focus", &enabled)[0].target, Target::Command(Command::StartTimer { kind: TimerKind::Focus, minutes: 45 }));
        assert_eq!(rows("break 3", &enabled)[0].target, Target::Command(Command::StartTimer { kind: TimerKind::Break, minutes: 3 }));
        assert_eq!(rows("odak 0", &enabled)[0].target, Target::Command(Command::StartTimer { kind: TimerKind::Focus, minutes: 1 }));
        assert_eq!(rows("odak 500", &enabled)[0].target, Target::Command(Command::StartTimer { kind: TimerKind::Focus, minutes: 180 }));
        assert!(rows("odak xyz", &enabled).is_empty());
    }

    #[test]
    fn focus_and_break_words_match_from_three_letters_and_leave_other_commands_alone() {
        assert_eq!(parse("foc 5"), vec![StartFocus(Some(5))]);
        assert_eq!(parse("pom 30"), vec![StartFocus(Some(30))]);
        assert_eq!(parse("bre 3"), vec![StartBreak(Some(3))]);
        assert_eq!(parse("mol 2"), vec![StartBreak(Some(2))]);
        assert_eq!(parse("Mola 10"), vec![StartBreak(Some(10))]);
        assert_eq!(parse("pom"), vec![StartFocus(None)]);
        assert_eq!(parse("bre"), vec![StartBreak(None)]);
        assert!(parse("od 5").is_empty());
        // A percentage is not a duration, and a longer word is not a prefix.
        assert!(parse("odak %50").is_empty());
        assert!(parse("breeze 5").is_empty());
        assert!(parse("breeze").is_empty());
        // Volume and brightness numbers still parse as before.
        assert_eq!(parse("ses 40"), vec![SetVolume(40)]);
        assert_eq!(parse("parlaklık 150"), vec![Brightness(Some(100))]);
    }

    #[test]
    fn theme_words_still_offer_the_same_rows_after_the_theme_code_moved() {
        assert_eq!(parse("karanlık"), vec![Theme(ThemeReq::Dark)]);
        assert_eq!(parse("aydınlık"), vec![Theme(ThemeReq::Light)]);
        assert_eq!(parse("tema"), vec![Theme(ThemeReq::Toggle)]);
        assert!(needs_theme(&parse("dark")));
        assert!(!light_from_dword(None) && light_from_dword(Some(1)));
        let dark_now = CommandState { light_theme: Some(false), ..CommandState::default() };
        assert!(rows("karanlık", &dark_now).is_empty(), "already dark: nothing to offer");
        let r = rows("tema", &dark_now);
        assert_eq!(r[0].target, Target::Command(Command::SetTheme { light: true }));
    }

    #[test]
    fn window_commands_match_turkish_and_english_from_three_letters() {
        use arrange::Action::*;

        assert_eq!(parse("sol"), vec![Window(LeftHalf), Window(TopLeft), Window(BottomLeft)]);
        assert_eq!(parse("sağ ya"), vec![Window(RightHalf)]);
        assert_eq!(parse("SAĞ YARI"), vec![Window(RightHalf)]);
        assert_eq!(parse("SOL YARİ"), vec![Window(LeftHalf)]);
        assert_eq!(parse("DİĞER MONİTÖR"), vec![Window(NextMonitor)]);
        assert_eq!(parse("left half"), vec![Window(LeftHalf)]);
        assert_eq!(parse("right half"), vec![Window(RightHalf)]);
        assert_eq!(parse("top half"), vec![Window(TopHalf)]);
        assert_eq!(parse("bottom half"), vec![Window(BottomHalf)]);
        assert_eq!(parse("sol üst"), vec![Window(TopLeft)]);
        assert_eq!(parse("top right"), vec![Window(TopRight)]);
        assert_eq!(parse("sol alt"), vec![Window(BottomLeft)]);
        assert_eq!(parse("bottom right"), vec![Window(BottomRight)]);
        assert_eq!(parse("büyüt"), vec![Window(Maximize)]);
        assert_eq!(parse("maximize"), vec![Window(Maximize)]);
        assert_eq!(parse("ortala"), vec![Window(Center)]);
        assert_eq!(parse("center"), vec![Window(Center)]);
        assert_eq!(parse("her zaman üstte"), vec![Window(ToggleTopmost)]);
        assert_eq!(parse("always on top"), vec![Window(ToggleTopmost)]);

        assert_eq!(parse("pencere").len(), arrange::Action::ALL.len());
        assert_eq!(parse("window").len(), arrange::Action::ALL.len());

        // Two-letter prefixes never trigger window commands.
        for short in ["so", "sa", "pe", "wi", "to", "le", "bo", "or", "bu"] {
            assert!(parse(short).is_empty(), "{short:?}");
        }
    }

    #[test]
    fn window_rows_depend_on_valid_target_monitor_count_topmost_and_key_setting() {
        use arrange::Action::*;

        // Without a valid target window, no window rows are offered.
        assert!(rows("pencere", &CommandState::default()).is_empty());

        let single_not_top = CommandState {
            window: Some(WindowState { hwnd: 1, topmost: false, multi_monitor: false, keys: WindowKeys::CtrlAlt }),
            ..CommandState::default()
        };
        let all = rows("window", &single_not_top);
        assert_eq!(all.len(), arrange::Action::ALL.len() - 1, "NextMonitor hidden on one screen");
        assert!(all.iter().all(|f| f.target != Target::Command(Command::Window(NextMonitor))));
        assert_eq!(all[0].detail, "Window · Ctrl+Alt+←");
        let pin = all.iter().find(|f| f.target == Target::Command(Command::Window(ToggleTopmost))).unwrap();
        assert_eq!(pin.name, "Always on top: on");
        assert_eq!(pin.detail, "Window");

        let multi_top_off = CommandState {
            window: Some(WindowState { hwnd: 1, topmost: true, multi_monitor: true, keys: WindowKeys::Off }),
            ..CommandState::default()
        };
        let all = rows("pencere", &multi_top_off);
        assert_eq!(all.len(), arrange::Action::ALL.len());
        assert_eq!(all[0].detail, "Window", "shortcut hidden when window keys are off");
        let pin = all.iter().find(|f| f.target == Target::Command(Command::Window(ToggleTopmost))).unwrap();
        assert_eq!(pin.name, "Always on top: off");

        let win_alt = CommandState {
            window: Some(WindowState { hwnd: 1, topmost: false, multi_monitor: true, keys: WindowKeys::WinAlt }),
            ..CommandState::default()
        };
        assert_eq!(rows("ortala", &win_alt)[0].detail, "Window · Win+Alt+↓");
    }
}
