use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

const OFF_MS: i64 = 2_000;
const SLOW_MS: i64 = 1_500;
const ENOUGH: usize = 2;
const KEPT: usize = 5;
const EARLIEST_MS: i64 = 1_796_083_200_000;

struct State {
    seen: VecDeque<i64>,
    correcting: bool,
    between: Option<i64>,
}

pub struct NetworkTime {
    wall_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    monotonic_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    sleeps: bool,
    state: Mutex<State>,
}

impl NetworkTime {
    pub fn new(
        wall_ms: impl Fn() -> i64 + Send + Sync + 'static,
        monotonic_ms: impl Fn() -> i64 + Send + Sync + 'static,
        sleeps: bool,
    ) -> Self {
        Self {
            wall_ms: Arc::new(wall_ms),
            monotonic_ms: Arc::new(monotonic_ms),
            sleeps,
            state: Mutex::new(State {
                seen: VecDeque::new(),
                correcting: false,
                between: None,
            }),
        }
    }

    pub fn now(&self) -> i64 {
        let mut state = self.lock_state();
        self.forget_after_sleep(&mut state);
        let wall = (self.wall_ms)();
        let mut offsets = state.seen.iter().copied().collect::<Vec<_>>();
        offsets.sort_unstable();
        let Some(middle) = offsets.get(offsets.len() / 2).copied() else {
            return wall;
        };
        if state
            .seen
            .iter()
            .filter(|offset| offset.abs_diff(middle) <= OFF_MS as u64)
            .count()
            < ENOUGH
        {
            return wall;
        }

        let network = (self.monotonic_ms)().saturating_add(middle);
        let drift = network.abs_diff(wall);
        let threshold = if state.correcting {
            OFF_MS - 500
        } else {
            OFF_MS
        };
        state.correcting = drift > threshold as u64;
        if state.correcting {
            network
        } else {
            wall
        }
    }

    pub fn on_date(&self, date_ms: i64, asked_ms: i64, got_ms: i64) {
        let mut state = self.lock_state();
        self.forget_after_sleep(&mut state);
        let Some(round_trip) = got_ms.checked_sub(asked_ms) else {
            return;
        };
        if !(0..=SLOW_MS).contains(&round_trip) || date_ms < EARLIEST_MS {
            return;
        }
        let midpoint = asked_ms.saturating_add(round_trip / 2);
        state
            .seen
            .push_back(date_ms.saturating_add(500).saturating_sub(midpoint));
        while state.seen.len() > KEPT {
            state.seen.pop_front();
        }
    }

    fn forget_after_sleep(&self, state: &mut State) {
        if !self.sleeps {
            return;
        }
        let between = (self.wall_ms)().saturating_sub((self.monotonic_ms)());
        if state
            .between
            .is_some_and(|previous| between.saturating_sub(previous) > OFF_MS)
        {
            state.seen.clear();
        }
        state.between = Some(between);
    }

    fn lock_state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    const NOW: i64 = 1_800_000_000_000;

    fn new_clock(
        wall: i64,
        monotonic: i64,
        sleeps: bool,
    ) -> (NetworkTime, Arc<AtomicI64>, Arc<AtomicI64>) {
        let wall_now = Arc::new(AtomicI64::new(wall));
        let monotonic_now = Arc::new(AtomicI64::new(monotonic));
        let wall_source = Arc::clone(&wall_now);
        let monotonic_source = Arc::clone(&monotonic_now);
        let clock = NetworkTime::new(
            move || wall_source.load(Ordering::Relaxed),
            move || monotonic_source.load(Ordering::Relaxed),
            sleeps,
        );
        (clock, wall_now, monotonic_now)
    }

    fn answer(clock: &NetworkTime, monotonic: i64, true_ms: i64) {
        clock.on_date(
            true_ms.div_euclid(1_000) * 1_000,
            monotonic - 100,
            monotonic,
        );
    }

    #[test]
    fn network_answers_correct_a_slow_clock_without_trusting_one_answer() {
        let (clock, wall, monotonic) = new_clock(NOW, 50_000, false);
        assert_eq!(clock.now(), NOW);

        answer(&clock, monotonic.load(Ordering::Relaxed), NOW + 900);
        wall.fetch_add(10_000, Ordering::Relaxed);
        monotonic.fetch_add(10_000, Ordering::Relaxed);
        answer(
            &clock,
            monotonic.load(Ordering::Relaxed),
            NOW + 10_000 + 900,
        );
        wall.fetch_add(10_000, Ordering::Relaxed);
        monotonic.fetch_add(10_000, Ordering::Relaxed);
        answer(
            &clock,
            monotonic.load(Ordering::Relaxed),
            NOW + 20_000 + 900,
        );
        assert_eq!(clock.now(), wall.load(Ordering::Relaxed));

        let (slow, _, _) = new_clock(NOW - 300_000, 50_000, false);
        slow.on_date(NOW.div_euclid(1_000) * 1_000, 49_900, 50_000);
        assert_eq!(slow.now(), NOW - 300_000);
        slow.on_date(NOW.div_euclid(1_000) * 1_000, 49_900, 50_000);
        assert!((slow.now() - NOW).abs() <= 1_000);
    }

    #[test]
    fn wall_clock_adjustments_do_not_change_network_time() {
        let (clock, wall, monotonic) = new_clock(NOW - 300_000, 50_000, false);
        clock.on_date(NOW, 49_900, 50_000);
        clock.on_date(NOW, 49_900, 50_000);
        let before = clock.now();
        wall.store(NOW + 500, Ordering::Relaxed);
        assert!((clock.now() - before).abs() <= 1_000);
        assert_eq!(monotonic.load(Ordering::Relaxed), 50_000);
    }

    #[test]
    fn implausible_or_slow_answers_are_ignored() {
        let (clock, _, _) = new_clock(NOW, 50_000, false);
        for _ in 0..5 {
            clock.on_date(NOW + 900_000, 10_000, 50_000);
            clock.on_date(0, 49_900, 50_000);
            clock.on_date(NOW + 900_000, 50_001, 50_000);
        }
        assert_eq!(clock.now(), NOW);
    }

    #[test]
    fn disagreeing_answers_are_not_believed() {
        let (clock, _, monotonic) = new_clock(NOW, 50_000, false);
        let mono = monotonic.load(Ordering::Relaxed);
        answer(&clock, mono, NOW);
        answer(&clock, mono, NOW + 3_600_000);
        assert_eq!(clock.now(), NOW);
        answer(&clock, mono, NOW);
        assert_eq!(clock.now(), NOW);

        let (consistent, _, _) = new_clock(NOW, 50_000, false);
        for _ in 0..2 {
            answer(&consistent, mono, NOW + 3_600_000);
        }
        assert!((consistent.now() - NOW - 3_600_000).abs() <= 2_000);
    }

    #[test]
    fn a_sleep_forgets_offsets_when_monotonic_time_stands_still() {
        let (clock, wall, _) = new_clock(NOW, 50_000, true);
        for _ in 0..3 {
            answer(&clock, 50_000, NOW);
        }
        assert_eq!(clock.now(), NOW);
        wall.fetch_add(8 * 3_600_000, Ordering::Relaxed);
        assert_eq!(clock.now(), wall.load(Ordering::Relaxed));
    }
}
