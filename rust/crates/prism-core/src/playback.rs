/// Stops an apparently broken playback run after ten consecutive refusals.
///
/// This is the Rust equivalent of the Kotlin `RefusalRun` behavior.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RefusalRun {
    in_a_row: u32,
}

impl RefusalRun {
    pub const MOST: u32 = 10;
    pub const NO_MORE_SONGS: u32 = 3;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn in_a_row(&self) -> u32 {
        self.in_a_row
    }

    pub fn holds_autoplay(&self) -> bool {
        self.in_a_row >= Self::NO_MORE_SONGS
    }

    /// Records one refused song. A return of `true` means the run reached
    /// `MOST` and was reset.
    pub fn refused(&mut self) -> bool {
        self.in_a_row = self
            .in_a_row
            .checked_add(1)
            .expect("refusal count overflow");
        if self.in_a_row < Self::MOST {
            false
        } else {
            self.in_a_row = 0;
            true
        }
    }

    /// Records that a song was heard or the listener started another item.
    pub fn over(&mut self) -> bool {
        let held = self.holds_autoplay();
        self.in_a_row = 0;
        held
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    struct ParityCase {
        actions: Vec<String>,
        held_after: bool,
        stopped_after_tenth: bool,
        count_after_over: u32,
    }

    #[test]
    fn stops_after_ten_and_starts_over() {
        let mut run = RefusalRun::new();
        for song in 1..=9 {
            assert!(!run.refused(), "song {song}");
        }
        assert!(run.refused(), "the tenth");
        assert_eq!(run.in_a_row(), 0);

        for _ in 0..9 {
            assert!(!run.refused());
        }
        assert!(run.refused());
    }

    #[test]
    fn a_song_heard_ends_the_run() {
        let mut run = RefusalRun::new();
        assert!(!run.over());
        run.refused();
        run.refused();
        assert!(!run.holds_autoplay());
        run.refused();
        assert!(run.holds_autoplay());
        assert!(run.over());
        for _ in 0..9 {
            assert!(!run.refused());
        }
    }

    #[test]
    fn no_refusal_count_overflow_in_practical_state() {
        let mut run = RefusalRun::new();
        for _ in 0..1_000 {
            if run.in_a_row() >= RefusalRun::MOST {
                run.over();
            } else {
                let _ = run.refused();
            }
        }
    }

    #[test]
    fn kotlin_parity_fixture() {
        let fixture: ParityCase =
            serde_json::from_str(include_str!("../../../tests/refusal_run.json")).unwrap();
        let mut run = RefusalRun::new();
        let mut stopped = false;
        for action in fixture.actions {
            if action == "refused" {
                stopped = run.refused();
            } else if action == "over" {
                let _ = run.over();
            } else {
                panic!("unknown parity action");
            }
        }
        assert_eq!(run.holds_autoplay(), fixture.held_after);
        assert_eq!(stopped, fixture.stopped_after_tenth);
        assert_eq!(run.in_a_row(), fixture.count_after_over);
    }
}
