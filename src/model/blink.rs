//! Slow blink for the create/rename placeholder text ("session name",
//! "window name", "group name"): hand-rolled by periodically hiding the
//! placeholder for one tick out of every two, rather than relying on the
//! ANSI `SLOW_BLINK` attribute, whose actual on-screen rendering varies by
//! terminal (and can't be detected at runtime) -- see the `main::BLINK_TICK`
//! doc comment for how the event loop wakes up to redraw it. A single
//! free-running clock anchored to when this `PickerState` was constructed,
//! shared by every placeholder rather than a per-prompt timer, so it stays
//! in phase across create/rename/quick-create.

use super::PickerState;
use std::time::Duration;

const BLINK_PERIOD: Duration = Duration::from_millis(500);

/// A look for the working state: `frames` play in a loop, one per `period`,
/// and `still` stands in wherever the glyph doesn't move.
#[derive(Debug, PartialEq, Eq)]
pub struct WorkingAnimation {
    pub name: &'static str,
    pub still: &'static str,
    pub frames: &'static [&'static str],
    pub period: Duration,
}

/// The animations a user can cycle through (`SettingsRow::WorkingAnimation`). Index 0 is the default.
pub static WORKING_ANIMATIONS: [WorkingAnimation; 5] = [
    // Claude Code's twinkle, played forward then back so it pulses rather than wraps.
    WorkingAnimation { name: "Twinkle", still: "✻", frames: &["·", "✢", "✳", "✶", "✻", "✽", "✻", "✶", "✳", "✢"], period: Duration::from_millis(120) },
    WorkingAnimation { name: "Pie", still: "◑", frames: &["○", "◔", "◑", "◕", "●", "◕", "◑", "◔"], period: Duration::from_millis(150) },
    // Three dots winding down all four rows of the cell and back up.
    WorkingAnimation { name: "Braille", still: "⠦", frames: &["⠙", "⠚", "⠖", "⠦", "⢤", "⣠", "⣄", "⡤", "⠴", "⠲", "⠓", "⠋"], period: Duration::from_millis(100) },
    WorkingAnimation { name: "Notes", still: "♫", frames: &["♩", "♪", "♫", "♬"], period: Duration::from_millis(150) },
    // Out of order, so it tumbles rather than counts.
    WorkingAnimation { name: "Dice", still: "⚄", frames: &["⚀", "⚃", "⚁", "⚅", "⚂", "⚄"], period: Duration::from_millis(200) },
];

impl WorkingAnimation {
    /// The animation saved as `name`, or the default for a name this version doesn't know.
    pub fn from_config_str(name: &str) -> &'static WorkingAnimation {
        WORKING_ANIMATIONS.iter().find(|a| a.name.eq_ignore_ascii_case(name)).unwrap_or(&WORKING_ANIMATIONS[0])
    }

    /// The animation `delta` places along, wrapping in both directions.
    pub fn step(&self, delta: i32) -> &'static WorkingAnimation {
        let idx = WORKING_ANIMATIONS.iter().position(|a| a == self).unwrap_or(0) as i32;
        &WORKING_ANIMATIONS[(idx + delta).rem_euclid(WORKING_ANIMATIONS.len() as i32) as usize]
    }
}

/// Watching-agent pulse: a dotted ring then a solid one, each held for two frames, so it reads as paused rather than busy.
const WATCHING_FRAMES: [&str; 4] = ["◌", "◌", "○", "○"];
const WATCHING_PERIOD: Duration = Duration::from_millis(500);

impl PickerState {
    /// Whether a blinking placeholder should render its text this frame.
    /// Toggles every `BLINK_PERIOD`.
    pub fn blink_visible(&self) -> bool {
        (self.blink_since.elapsed().as_millis() / BLINK_PERIOD.as_millis()).is_multiple_of(2)
    }

    /// The working-agent spinner glyph for this frame, on the same clock as the blink.
    pub fn spinner_frame(&self) -> &'static str {
        let WorkingAnimation { frames, period, .. } = self.working_animation;
        frames[(self.blink_since.elapsed().as_millis() / period.as_millis()) as usize % frames.len()]
    }

    /// The watching-agent glyph for this frame, on the same clock as the blink.
    pub fn watching_frame(&self) -> &'static str {
        WATCHING_FRAMES[(self.blink_since.elapsed().as_millis() / WATCHING_PERIOD.as_millis()) as usize % WATCHING_FRAMES.len()]
    }

    /// Test-only: back-date the blink clock by `ago`, so tests can exercise
    /// the on/off phases deterministically instead of sleeping in real time.
    #[cfg(test)]
    pub(crate) fn backdate_blink(&mut self, ago: Duration) {
        self.blink_since -= ago;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_support::*;

    #[test]
    fn blink_visible_starts_true_and_flips_each_period() {
        let mut st = state_with_two_groups();
        assert!(st.blink_visible(), "visible immediately after construction");

        st.backdate_blink(Duration::from_millis(600));
        assert!(!st.blink_visible(), "hidden during the second half of the cycle");

        st.backdate_blink(Duration::from_millis(500)); // now 1100ms total elapsed
        assert!(st.blink_visible(), "visible again in the next cycle");
    }

    #[test]
    fn spinner_advances_each_period_and_pulses_back() {
        let mut st = state_with_two_groups();
        let period = st.working_animation.period;
        assert_eq!(st.spinner_frame(), "·");
        st.backdate_blink(period * 4 + period / 2);
        assert_eq!(st.spinner_frame(), "✻");
        st.backdate_blink(period * 4);
        assert_eq!(st.spinner_frame(), "✳", "plays back toward the dot");
        st.backdate_blink(period * 2);
        assert_eq!(st.spinner_frame(), "·", "wraps after a full pulse");
    }

    #[test]
    fn each_working_animation_plays_its_own_frames_at_its_own_pace() {
        for animation in &WORKING_ANIMATIONS {
            let mut st = state_with_two_groups();
            st.working_animation = animation;
            st.backdate_blink(animation.period / 2);
            for frame in animation.frames.iter().chain(&animation.frames[..1]) {
                assert_eq!(st.spinner_frame(), *frame, "{}", animation.name);
                st.backdate_blink(animation.period);
            }
            assert!(animation.frames.contains(&animation.still), "{}", animation.name);
        }
    }

    #[test]
    fn unknown_working_animation_names_fall_back_to_twinkle() {
        assert_eq!(WorkingAnimation::from_config_str("dice").name, "Dice");
        assert_eq!(WorkingAnimation::from_config_str("lava lamp").name, "Twinkle");
    }

    #[test]
    fn watching_holds_each_ring_for_a_second() {
        let mut st = state_with_two_groups();
        let rings: Vec<_> = (0..5).map(|_| { let f = st.watching_frame(); st.backdate_blink(WATCHING_PERIOD); f }).collect();
        assert_eq!(rings, ["◌", "◌", "○", "○", "◌"]);
    }
}
