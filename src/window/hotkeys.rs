//! Keys that work in every app: "alt+space" in the settings, registered
//! with Windows for the island's window.

use std::fmt;

use serde::{Deserialize, Deserializer};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
    VK_DOWN, VK_F1, VK_INSERT, VK_LEFT, VK_OEM_3, VK_RIGHT, VK_SNAPSHOT, VK_SPACE, VK_UP,
};

/// What a key does; its number with Windows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Job {
    Search = 1,
    Screenshot = 2,
    WinLeft = 3,
    WinRight = 4,
    WinMaximize = 5,
    WinCenter = 6,
}

pub const JOBS: [Job; 6] = [
    Job::Search,
    Job::Screenshot,
    Job::WinLeft,
    Job::WinRight,
    Job::WinMaximize,
    Job::WinCenter,
];

impl Job {
    pub fn from_id(id: usize) -> Option<Job> {
        JOBS.into_iter().find(|j| *j as usize == id)
    }

    pub fn is_window(self) -> bool {
        matches!(self, Job::WinLeft | Job::WinRight | Job::WinMaximize | Job::WinCenter)
    }
}

/// A key with at least one of Ctrl, Alt, Shift and Win; or none at all.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Hotkey(Option<(u32, u16)>);

const MODS: [(&str, HOT_KEY_MODIFIERS); 4] = [("ctrl", MOD_CONTROL), ("alt", MOD_ALT), ("shift", MOD_SHIFT), ("win", MOD_WIN)];

fn key_code(name: &str) -> Option<u16> {
    match name {
        "space" => return Some(VK_SPACE.0),
        "printscreen" => return Some(VK_SNAPSHOT.0),
        "insert" => return Some(VK_INSERT.0),
        "`" => return Some(VK_OEM_3.0),
        "left" => return Some(VK_LEFT.0),
        "right" => return Some(VK_RIGHT.0),
        "up" => return Some(VK_UP.0),
        "down" => return Some(VK_DOWN.0),
        _ => {}
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=24).contains(&n).then(|| VK_F1.0 + n - 1);
    }
    let one = name.as_bytes();
    (one.len() == 1 && one[0].is_ascii_alphanumeric()).then(|| u16::from(one[0].to_ascii_uppercase()))
}

fn key_name(vk: u16) -> String {
    match vk {
        k if k == VK_SPACE.0 => "Space".into(),
        k if k == VK_SNAPSHOT.0 => "Print Screen".into(),
        k if k == VK_INSERT.0 => "Insert".into(),
        k if k == VK_OEM_3.0 => "`".into(),
        k if k == VK_LEFT.0 => "Left".into(),
        k if k == VK_RIGHT.0 => "Right".into(),
        k if k == VK_UP.0 => "Up".into(),
        k if k == VK_DOWN.0 => "Down".into(),
        k if (VK_F1.0..VK_F1.0 + 24).contains(&k) => format!("F{}", k - VK_F1.0 + 1),
        k => char::from(k as u8).to_string(),
    }
}

impl Hotkey {
    /// `"ctrl+shift+x"`, or `"off"`. A letter alone (or with Shift only)
    /// would be lost for typing, so it is refused.
    pub fn parse(s: &str) -> Option<Hotkey> {
        let s = s.trim().to_ascii_lowercase();
        if s == "off" {
            return Some(Hotkey(None));
        }
        let mut parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let vk = key_code(parts.pop()?)?;
        let mut mods = 0;
        for p in parts {
            mods |= MODS.iter().find(|(n, _)| *n == p)?.1.0;
        }
        (mods & !MOD_SHIFT.0 != 0).then_some(Hotkey(Some((mods, vk))))
    }

    /// As written in the settings file.
    pub fn is(&self, s: &str) -> bool {
        Hotkey::parse(s) == Some(*self)
    }
}

/// "Alt+Space", as people write it.
impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((mods, vk)) = self.0 else { return f.write_str("Off") };
        for (name, m) in MODS {
            if mods & m.0 != 0 {
                write!(f, "{}{}+", name[..1].to_uppercase(), &name[1..])?;
            }
        }
        f.write_str(&key_name(vk))
    }
}

impl<'de> Deserialize<'de> for Hotkey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Hotkey::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("unknown keys {s:?}, expected something like \"alt+space\" or \"off\"")))
    }
}

/// The keys registered now, one per job.
#[derive(Default)]
pub struct Hotkeys([Hotkey; JOBS.len()]);

impl Hotkeys {
    /// Registers `key` for `job` in place of its old one; false when
    /// another program has it.
    pub fn set(&mut self, hwnd: HWND, job: Job, key: Hotkey) -> bool {
        let slot = &mut self.0[job as usize - 1];
        if *slot == key {
            return true;
        }
        unsafe {
            if slot.0.is_some() {
                let _ = UnregisterHotKey(Some(hwnd), job as i32);
            }
            let ours = match key.0 {
                Some((mods, vk)) => RegisterHotKey(Some(hwnd), job as i32, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, u32::from(vk)).is_ok(),
                None => true,
            };
            // Refused: the next call tries again.
            *slot = if ours { key } else { Hotkey::default() };
            ours
        }
    }
}

/// Keys another program had, and how often they were asked for.
#[derive(Default)]
pub struct Refused(Vec<(Hotkey, u32)>);

impl Refused {
    /// The keys refused this time. Gives those to tell the user about: the
    /// second time only, as a copy of ours may just be closing.
    pub fn note(&mut self, now: &[Hotkey]) -> Vec<Hotkey> {
        let times = |k: &Hotkey| self.0.iter().find(|(o, _)| o == k).map_or(1, |(_, n)| n + 1);
        self.0 = now.iter().map(|k| (*k, times(k))).collect();
        self.0.iter().filter(|(_, n)| *n == 2).map(|(k, _)| *k).collect()
    }

    /// When to ask again (ms).
    pub fn wait(&self) -> Option<u32> {
        let least = self.0.iter().map(|(_, n)| *n).min()?;
        Some(if least == 1 { 3_000 } else { 30_000 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_key_is_asked_for_again_and_told_once() {
        let key = Hotkey::parse("alt+space").unwrap();
        let mut r = Refused::default();
        assert!(r.note(&[key]).is_empty() && r.wait() == Some(3_000));
        assert_eq!(r.note(&[key]), [key]);
        assert!(r.note(&[key]).is_empty() && r.wait() == Some(30_000));
        assert!(r.note(&[]).is_empty() && r.wait().is_none());
    }

    #[test]
    fn keys_are_read_as_people_write_them() {
        assert_eq!(Hotkey::parse("alt+space").unwrap().to_string(), "Alt+Space");
        assert_eq!(Hotkey::parse(" Ctrl + Shift + x ").unwrap().to_string(), "Ctrl+Shift+X");
        assert_eq!(Hotkey::parse("ctrl+printscreen").unwrap().to_string(), "Ctrl+Print Screen");
        assert_eq!(Hotkey::parse("win+f12").unwrap().to_string(), "Win+F12");
        assert_eq!(Hotkey::parse("off").unwrap(), Hotkey::default());
    }

    #[test]
    fn keys_needed_for_typing_are_refused() {
        for s in ["a", "space", "shift+a", "ctrl+", "ctrl+nonsense", "foo+a", "", "alt+f25"] {
            assert_eq!(Hotkey::parse(s), None, "{s:?}");
        }
    }

    #[test]
    fn jobs_come_back_from_their_numbers() {
        for j in JOBS {
            assert_eq!(Job::from_id(j as usize), Some(j));
        }
        assert_eq!(Job::from_id(0), None);
    }

    #[test]
    fn every_job_has_its_own_id_and_slot_and_only_four_are_window_jobs() {
        let mut ids: Vec<usize> = JOBS.iter().map(|j| *j as usize).collect();
        ids.sort_unstable();
        assert_eq!(ids, (1..=JOBS.len()).collect::<Vec<_>>());
        for job in JOBS {
            assert_eq!(Job::from_id(job as usize), Some(job));
        }
        assert_eq!(JOBS.iter().filter(|j| j.is_window()).count(), 4);
        assert!(!Job::Search.is_window() && !Job::Screenshot.is_window());
    }

    #[test]
    fn window_keys_give_four_distinct_hotkeys_or_none_when_off() {
        use crate::config::WindowKeys;
        for keys in [WindowKeys::CtrlAlt, WindowKeys::WinAlt] {
            let all = ["left", "right", "up", "down"].map(|d| keys.hotkey(d));
            for (i, a) in all.iter().enumerate() {
                assert_ne!(*a, Hotkey::default(), "{keys:?} {i}");
                for b in &all[i + 1..] {
                    assert_ne!(a, b);
                }
            }
        }
        assert_eq!(WindowKeys::Off.hotkey("left"), Hotkey::default());
        // Never collide with the Search and screenshot defaults.
        let search = Hotkey::parse("alt+space").unwrap();
        assert_ne!(WindowKeys::CtrlAlt.hotkey("up"), search);
    }

    #[test]
    fn arrow_keys_parse_with_modifiers_and_refuse_bare_arrows() {
        assert_eq!(Hotkey::parse("ctrl+alt+left").unwrap().to_string(), "Ctrl+Alt+Left");
        assert_eq!(Hotkey::parse("ctrl+alt+right").unwrap().to_string(), "Ctrl+Alt+Right");
        assert_eq!(Hotkey::parse("win+alt+up").unwrap().to_string(), "Alt+Win+Up");
        assert_eq!(Hotkey::parse("ctrl+alt+down").unwrap().to_string(), "Ctrl+Alt+Down");
        assert_eq!(Hotkey::parse("left"), None);
        assert_eq!(Hotkey::parse("shift+up"), None);
    }
}
