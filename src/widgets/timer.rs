//! A countdown: runs, pauses, ends. Times are in ms on Windows' uptime
//! clock, which also runs while the PC sleeps.

use std::time::Duration;

use windows::Win32::System::SystemInformation::GetTickCount64;

use crate::events::{AppEvent, EventSender};

const MINUTE_MS: u64 = 60_000;
/// The waiting thread looks at the clock at least this often, so a timer
/// that ran out while the PC slept is noticed soon after it wakes.
const LOOK_MS: u64 = 20_000;

pub const DEFAULT_FOCUS_MINUTES: u32 = 25;
pub const DEFAULT_BREAK_MINUTES: u32 = 5;
pub const MIN_MINUTES: u32 = 1;
pub const MAX_MINUTES: u32 = 180;

pub fn clamp_minutes(minutes: u32) -> u32 {
    minutes.clamp(MIN_MINUTES, MAX_MINUTES)
}

/// Whether a countdown is a plain timer or part of a focus/break cycle.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TimerKind {
    #[default]
    Plain,
    Focus,
    Break,
}

/// What just finished when a timer ran out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Finished {
    Plain { minutes: u32 },
    /// A focus session ended and a break of `break_minutes` has started.
    Focus { minutes: u32, break_minutes: u32 },
    /// A break ended; the timer stays in `State::Done`.
    Break { minutes: u32 },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum State {
    #[default]
    Idle,
    Running { end: u64 },
    Paused { left: u64 },
    /// Ran out, not yet dismissed.
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Timer {
    pub state: State,
    pub kind: TimerKind,
    pub minutes: u32,
    /// Counts starts, so an end set before a pause or a stop is ignored.
    pub run: u64,
}

impl Timer {
    pub fn start(self, minutes: u32, now: u64) -> Timer {
        self.start_kind(TimerKind::Plain, minutes, now)
    }

    pub fn start_kind(self, kind: TimerKind, minutes: u32, now: u64) -> Timer {
        let minutes = clamp_minutes(minutes);
        Timer {
            state: State::Running { end: now + u64::from(minutes) * MINUTE_MS },
            kind,
            minutes,
            run: self.run + 1,
        }
    }

    pub fn pause_or_go_on(self, now: u64) -> Timer {
        match self.state {
            State::Running { end } => Timer { state: State::Paused { left: end.saturating_sub(now) }, ..self },
            State::Paused { left } => Timer { state: State::Running { end: now + left }, run: self.run + 1, ..self },
            _ => self,
        }
    }

    pub fn stop(self) -> Timer {
        Timer { state: State::Idle, kind: TimerKind::Plain, ..self }
    }

    /// The wait begun as `run` is over: the timer's end, unless it was
    /// paused, stopped or started again since.
    pub fn ended(self, run: u64) -> Option<Timer> {
        (run == self.run && matches!(self.state, State::Running { .. })).then_some(Timer { state: State::Done, ..self })
    }

    /// The wait begun as `run` is over. A focus session rolls straight into a
    /// break of `break_minutes`; plain timers and breaks stop in `State::Done`.
    pub fn finish(self, run: u64, break_minutes: u32, now: u64) -> Option<(Timer, Finished)> {
        if run != self.run || !matches!(self.state, State::Running { .. }) {
            return None;
        }
        match self.kind {
            TimerKind::Plain => Some((Timer { state: State::Done, ..self }, Finished::Plain { minutes: self.minutes })),
            TimerKind::Focus => {
                let brk = clamp_minutes(break_minutes);
                let next = self.start_kind(TimerKind::Break, brk, now);
                Some((next, Finished::Focus { minutes: self.minutes, break_minutes: brk }))
            }
            TimerKind::Break => Some((Timer { state: State::Done, ..self }, Finished::Break { minutes: self.minutes })),
        }
    }

    /// What is left, while there is a countdown.
    pub fn left(self, now: u64) -> Option<u64> {
        match self.state {
            State::Running { end } => Some(end.saturating_sub(now)),
            State::Paused { left } => Some(left),
            State::Idle | State::Done => None,
        }
    }

    /// How much is left, 1 to 0.
    pub fn fraction(self, now: u64) -> f32 {
        let total = u64::from(self.minutes.max(1)) * MINUTE_MS;
        self.left(now).map_or(0.0, |l| l as f32 / total as f32).clamp(0.0, 1.0)
    }
}

/// "24:59", "1:00:00"; a started second counts whole.
pub fn left_text(ms: u64) -> String {
    let s = ms.div_ceil(1000);
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

static ACTIVE_WAIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Cancels any earlier timer wait thread so stopped/paused runs don't stay alive.
pub fn cancel_wait() {
    ACTIVE_WAIT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Sends `TimerEnded` when the running `t` runs out.
pub fn wait(t: Timer, tx: EventSender) {
    let State::Running { end } = t.state else {
        cancel_wait();
        return;
    };
    let seq = ACTIVE_WAIT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    crate::net::spawn("timer", move || {
        loop {
            if ACTIVE_WAIT.load(std::sync::atomic::Ordering::Relaxed) != seq {
                return;
            }
            let left = end.saturating_sub(now_ms());
            if left == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(left.min(2000).min(LOOK_MS)));
        }
        if ACTIVE_WAIT.load(std::sync::atomic::Ordering::Relaxed) == seq {
            tx.send(AppEvent::TimerEnded(t.run));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pausing_keeps_what_is_left() {
        let t = Timer::default().start(5, 1_000);
        assert_eq!(t.left(61_000), Some(240_000));
        let p = t.pause_or_go_on(61_000);
        assert_eq!(p.left(900_000), Some(240_000));
        let on = p.pause_or_go_on(900_000);
        assert_eq!((on.left(900_000), on.left(1_020_000)), (Some(240_000), Some(120_000)));
        assert!((on.fraction(900_000) - 0.8).abs() < 0.001);
    }

    #[test]
    fn only_the_current_runs_end_counts() {
        let t = Timer::default().start(5, 0);
        assert_eq!(t.ended(t.run).map(|t| t.state), Some(State::Done));
        assert_eq!(t.pause_or_go_on(10).ended(t.run), None);
        let resumed = t.pause_or_go_on(10).pause_or_go_on(20);
        assert_eq!(resumed.ended(t.run), None);
        assert_eq!(t.stop().ended(t.run), None);
        assert_eq!(t.start(15, 50).ended(t.run), None);
    }

    #[test]
    fn the_countdown_reads_like_a_clock() {
        assert_eq!(left_text(25 * 60_000), "25:00");
        assert_eq!(left_text(59_001), "1:00");
        assert_eq!(left_text(9_000), "0:09");
        assert_eq!(left_text(60 * 60_000), "1:00:00");
        assert_eq!(left_text(0), "0:00");
    }

    #[test]
    fn finishing_focus_starts_a_break_using_the_configured_minutes() {
        let focus = Timer::default().start_kind(TimerKind::Focus, 25, 1_000);
        let (brk, finished) = focus.finish(focus.run, 10, 1_501_000).expect("focus ends");
        assert_eq!(finished, Finished::Focus { minutes: 25, break_minutes: 10 });
        assert_eq!(brk.kind, TimerKind::Break);
        assert_eq!(brk.minutes, 10);
        assert_eq!(brk.run, focus.run + 1);
        assert_eq!(brk.state, State::Running { end: 1_501_000 + 10 * MINUTE_MS });
        // An old run from the focus session cannot finish the running break.
        assert_eq!(brk.finish(focus.run, 10, 2_000_000), None);
    }

    #[test]
    fn finishing_a_break_stops_in_done_without_starting_another_focus() {
        let brk = Timer::default().start_kind(TimerKind::Break, 5, 0);
        let (done, finished) = brk.finish(brk.run, 5, 300_000).expect("break ends");
        assert_eq!(finished, Finished::Break { minutes: 5 });
        assert_eq!(done.state, State::Done);
        assert_eq!(done.kind, TimerKind::Break);
        assert_eq!(done.run, brk.run);
        assert_eq!(done.finish(done.run, 5, 400_000), None);
    }

    #[test]
    fn pausing_and_resuming_keep_the_timer_kind() {
        for kind in [TimerKind::Plain, TimerKind::Focus, TimerKind::Break] {
            let t = Timer::default().start_kind(kind, 25, 1_000);
            let paused = t.pause_or_go_on(61_000);
            assert_eq!(paused.kind, kind);
            let resumed = paused.pause_or_go_on(120_000);
            assert_eq!(resumed.kind, kind);
            assert_eq!(resumed.run, t.run + 1);
            assert_eq!(resumed.finish(t.run, 5, 200_000), None);
        }
    }

    #[test]
    fn minutes_are_clamped_to_one_through_180() {
        assert_eq!(clamp_minutes(0), 1);
        assert_eq!(clamp_minutes(1), 1);
        assert_eq!(clamp_minutes(180), 180);
        assert_eq!(clamp_minutes(500), 180);
        assert_eq!(Timer::default().start_kind(TimerKind::Focus, 0, 0).minutes, 1);
        assert_eq!(Timer::default().start_kind(TimerKind::Focus, 500, 0).minutes, 180);
        let focus = Timer::default().start_kind(TimerKind::Focus, 25, 0);
        let (brk, finished) = focus.finish(focus.run, 0, 1_000).unwrap();
        assert_eq!(brk.minutes, 1);
        assert_eq!(finished, Finished::Focus { minutes: 25, break_minutes: 1 });
        let (brk, finished) = focus.finish(focus.run, 999, 1_000).unwrap();
        assert_eq!(brk.minutes, 180);
        assert_eq!(finished, Finished::Focus { minutes: 25, break_minutes: 180 });
    }

    #[test]
    fn a_paused_or_stopped_focus_does_not_roll_into_a_break() {
        let focus = Timer::default().start_kind(TimerKind::Focus, 25, 0);
        assert_eq!(focus.pause_or_go_on(10).finish(focus.run, 5, 20), None);
        assert_eq!(focus.stop().finish(focus.run, 5, 20), None);
        // Resumed, its new run ends it into a break; the old run still does nothing.
        let resumed = focus.pause_or_go_on(10).pause_or_go_on(20);
        assert_eq!(resumed.finish(focus.run, 5, 30), None);
        let (brk, finished) = resumed.finish(resumed.run, 5, 30).expect("resumed focus ends");
        assert_eq!((brk.kind, finished), (TimerKind::Break, Finished::Focus { minutes: 25, break_minutes: 5 }));
    }

    #[test]
    fn stopping_during_a_break_goes_idle_and_forgets_the_kind() {
        let focus = Timer::default().start_kind(TimerKind::Focus, 25, 0);
        let (brk, _) = focus.finish(focus.run, 5, 1_000).unwrap();
        let stopped = brk.stop();
        assert_eq!((stopped.state, stopped.kind), (State::Idle, TimerKind::Plain));
        assert_eq!(stopped.finish(brk.run, 5, 2_000), None);
        // A plain timer started afterwards is plain, and ends as one.
        let plain = stopped.start(5, 3_000);
        assert_eq!(plain.kind, TimerKind::Plain);
        assert_eq!(plain.finish(plain.run, 5, 4_000).map(|(_, f)| f), Some(Finished::Plain { minutes: 5 }));
    }

    #[test]
    fn a_focus_started_again_ignores_the_ending_of_the_one_before() {
        let first = Timer::default().start_kind(TimerKind::Focus, 25, 0);
        let second = first.start_kind(TimerKind::Focus, 50, 10);
        assert_eq!(second.finish(first.run, 5, 20), None);
        // A finished break leaves Done behind; starting a focus from it works.
        let brk = second.finish(second.run, 5, 30).unwrap().0;
        let done = brk.finish(brk.run, 5, 40).unwrap().0;
        let again = done.start_kind(TimerKind::Focus, 25, 50);
        assert_eq!((again.kind, again.run), (TimerKind::Focus, done.run + 1));
    }
}
