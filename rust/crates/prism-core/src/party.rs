#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedSong {
    pub id: String,
    pub seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartyWhere {
    Waiting {
        in_ms: i64,
    },
    On {
        index: usize,
        position_ms: i64,
        left_ms: i64,
    },
    Over,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyPlan {
    pub start_ms: i64,
    pub songs: Vec<PlannedSong>,
}

impl PartyPlan {
    pub fn length_ms(&self) -> i64 {
        self.songs.iter().fold(0_i64, |length, song| {
            length.saturating_add(i64::from(song.seconds).saturating_mul(1_000))
        })
    }

    pub fn end_ms(&self) -> i64 {
        self.start_ms.saturating_add(self.length_ms())
    }

    pub fn where_at(&self, now_ms: i64) -> PartyWhere {
        let elapsed = now_ms.saturating_sub(self.start_ms);
        if elapsed < 0 {
            return PartyWhere::Waiting {
                in_ms: elapsed.saturating_neg(),
            };
        }

        if elapsed >= self.length_ms() {
            return PartyWhere::Over;
        }

        let mut starts_at = 0_i64;
        for (index, song) in self.songs.iter().enumerate() {
            let duration = i64::from(song.seconds).saturating_mul(1_000);
            let ends_at = starts_at.saturating_add(duration);
            if elapsed < ends_at {
                return PartyWhere::On {
                    index,
                    position_ms: elapsed - starts_at,
                    left_ms: ends_at - elapsed,
                };
            }
            starts_at = ends_at;
        }

        PartyWhere::Over
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> PartyPlan {
        PartyPlan {
            start_ms: 1_800_000_000_000,
            songs: vec![
                PlannedSong {
                    id: "first".to_owned(),
                    seconds: 100,
                },
                PlannedSong {
                    id: "second".to_owned(),
                    seconds: 1,
                },
                PlannedSong {
                    id: "third".to_owned(),
                    seconds: 60,
                },
            ],
        }
    }

    #[test]
    fn party_clock_reports_waiting_and_song_boundaries() {
        let plan = plan();
        let start = plan.start_ms;

        assert_eq!(
            plan.where_at(start - 300_000),
            PartyWhere::Waiting { in_ms: 300_000 }
        );
        assert_eq!(plan.where_at(start - 1), PartyWhere::Waiting { in_ms: 1 });
        assert_eq!(
            plan.where_at(start),
            PartyWhere::On {
                index: 0,
                position_ms: 0,
                left_ms: 100_000
            }
        );
        assert_eq!(
            plan.where_at(start + 99_999),
            PartyWhere::On {
                index: 0,
                position_ms: 99_999,
                left_ms: 1
            }
        );
        assert_eq!(
            plan.where_at(start + 100_000),
            PartyWhere::On {
                index: 1,
                position_ms: 0,
                left_ms: 1_000
            }
        );
        assert_eq!(
            plan.where_at(start + 101_000),
            PartyWhere::On {
                index: 2,
                position_ms: 0,
                left_ms: 60_000
            }
        );
        assert_eq!(
            plan.where_at(start + 160_999),
            PartyWhere::On {
                index: 2,
                position_ms: 59_999,
                left_ms: 1
            }
        );
        assert_eq!(plan.where_at(start + 161_000), PartyWhere::Over);
    }

    #[test]
    fn party_plan_length_and_end_are_derived_from_song_durations() {
        let plan = plan();
        assert_eq!(plan.length_ms(), 161_000);
        assert_eq!(plan.end_ms(), plan.start_ms + 161_000);
    }

    #[test]
    fn empty_plan_is_over_at_its_start() {
        let plan = PartyPlan {
            start_ms: 10,
            songs: Vec::new(),
        };
        assert_eq!(plan.where_at(9), PartyWhere::Waiting { in_ms: 1 });
        assert_eq!(plan.where_at(10), PartyWhere::Over);
    }
}
