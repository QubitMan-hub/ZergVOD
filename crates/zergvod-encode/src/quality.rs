//! Keeps fights as sharp as calm scenes. An encoder that aims at a bitrate gives both the same data,
//! which is too much for a walk through a city and too little for a big fight.

/// Holds one quantizer in fights, goes finer while a scene is easy, and coarser only when a fight
/// needs more data than there is.
///
/// Calm scenes save up data for fights. While there is some, a scene may take twice the bitrate for
/// [`Self::SAVED_SECS`]. After that it settles at a fifth above it, so the size of a file and of the
/// replay memory stays predictable.
#[derive(Debug)]
pub struct QualityGovernor {
    wanted: u32,
    quantizer: u32,
    bitrate: f64,
    fps: f64,
    /// Of the last seconds, in bits per second.
    rate: f64,
    /// From 0 to 1.
    saved: f64,
    frames: u32,
    frames_since_change: u32,
}

impl QualityGovernor {
    /// Of the bitrate, over a long time.
    pub const LONG_TERM: f64 = 1.2;
    /// Of the bitrate, in a fight.
    const SHORT_TERM: f64 = 2.0;
    /// Of the bitrate, for scenes that need less than the wanted quality costs.
    const EASY: f64 = 0.8;
    /// How many seconds at the bitrate can be saved up.
    pub const SAVED_SECS: f64 = 20.0;
    const RATE_SECS: f64 = 2.0;
    /// Finer than this looks the same and only costs data.
    const FINEST: u32 = 15;
    /// Six steps halve the bitrate. A picture this coarse is still better than a missing one.
    const MOST_STEPS: u32 = 14;

    pub fn new(quantizer: u32, bitrate_bps: u32, fps: f64) -> Self {
        Self {
            wanted: quantizer,
            quantizer,
            bitrate: f64::from(bitrate_bps.max(1)),
            fps: fps.max(1.0),
            rate: 0.0,
            saved: 1.0,
            frames: 0,
            frames_since_change: 0,
        }
    }

    /// Takes the size of the next picture. Returns the quantizer to go on with when it changes.
    pub fn add(&mut self, bytes: usize) -> Option<u32> {
        let now = bytes as f64 * 8.0 * self.fps;
        self.frames = self.frames.saturating_add(1);
        self.rate += (now - self.rate) / (self.fps * Self::RATE_SECS).min(f64::from(self.frames));
        let spent = (now / self.bitrate - Self::LONG_TERM) / (self.fps * Self::SAVED_SECS);
        self.saved = (self.saved - spent).clamp(0.0, 1.0);

        self.frames_since_change += 1;
        if f64::from(self.frames_since_change) < self.fps {
            return None;
        }
        let next = self.next();
        if next == self.quantizer {
            return None;
        }
        self.quantizer = next;
        self.frames_since_change = 0;
        Some(next)
    }

    fn next(&self) -> u32 {
        let easy = self.rate / (self.bitrate * Self::EASY);
        if self.quantizer < self.wanted && easy > 1.0 {
            // A fight begins: go to the right step at once.
            let steps = (easy.log2() * 6.0).ceil() as u32;
            return (self.quantizer + steps).min(self.wanted);
        }
        if easy < 0.85 {
            let steps = if easy < 0.5 { 2 } else { 1 };
            let finest = Self::FINEST.min(self.wanted);
            return self.quantizer.saturating_sub(steps).max(finest);
        }
        // The limit comes down slowly, so nobody sees the change.
        let room = (self.saved * 2.0).min(1.0) * (Self::SHORT_TERM - Self::LONG_TERM);
        let used = self.rate / (self.bitrate * (Self::LONG_TERM + room));
        if used > 1.0 {
            let steps = if used > 1.4 { 2 } else { 1 };
            (self.quantizer + steps).min(self.wanted + Self::MOST_STEPS)
        } else if self.quantizer > self.wanted && used < 0.85 {
            self.quantizer - 1
        } else {
            self.quantizer
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MBPS: f64 = 1e6;

    /// Records scenes given as seconds and Mbps at quantizer 22. Returns the Mbps and the average
    /// quantizer of each.
    fn record(governor: &mut QualityGovernor, scenes: &[(u32, f64)]) -> Vec<(f64, f64)> {
        let mut quantizer = governor.quantizer;
        let mut run = |&(secs, mbps): &(u32, f64)| {
            let (mut bits, mut sum) = (0.0, 0.0);
            for _ in 0..secs * 60 {
                let size = mbps * MBPS / 60.0 * f64::exp2((22.0 - f64::from(quantizer)) / 6.0);
                bits += size;
                sum += f64::from(quantizer);
                quantizer = governor.add((size / 8.0) as usize).unwrap_or(quantizer);
            }
            let secs = f64::from(secs);
            (bits / secs / MBPS, sum / secs / 60.0)
        };
        scenes.iter().map(&mut run).collect()
    }

    #[test]
    fn a_fight_after_a_walk_gets_all_the_data_it_needs() {
        let mut governor = QualityGovernor::new(22, 20_000_000, 60.0);
        let scenes = record(
            &mut governor,
            &[(60, 6.0), (15, 35.0), (60, 6.0), (15, 35.0)],
        );
        assert!(
            scenes.iter().all(|&(_, quantizer)| quantizer < 22.1),
            "{scenes:?}"
        );
    }

    #[test]
    fn an_endless_fight_stays_within_its_size() {
        let mut governor = QualityGovernor::new(22, 20_000_000, 60.0);
        let [first, later] = record(&mut governor, &[(60, 40.0), (600, 40.0)])[..] else {
            panic!("two scenes");
        };
        assert!(first.0 > 24.0 && first.0 < 34.0, "{first:?}");
        assert!(later.0 > 20.0 && later.0 < 24.5, "{later:?}");
        // The most that is ever in the replay memory.
        let mut governor = QualityGovernor::new(22, 20_000_000, 60.0);
        let two_minutes = record(&mut governor, &[(120, 40.0)])[0].0 * 120.0;
        let most = 20.0 * (QualityGovernor::LONG_TERM * 120.0 + QualityGovernor::SAVED_SECS);
        assert!(two_minutes < most * 1.02, "{two_minutes} of {most} Mbit");
    }

    #[test]
    fn the_quality_comes_back_after_a_fight_and_does_not_swing() {
        let mut governor = QualityGovernor::new(22, 20_000_000, 60.0);
        record(&mut governor, &[(120, 90.0)]);
        let mut changes = 0;
        for _ in 0..60 * 60 {
            let size =
                90.0 * MBPS / 480.0 * f64::exp2((22.0 - f64::from(governor.quantizer)) / 6.0);
            changes += u32::from(governor.add(size as usize).is_some());
        }
        assert!(changes <= 6, "{changes} changes in a minute");
        let after = record(&mut governor, &[(20, 5.0), (10, 5.0)]);
        assert!(after[1].1 < 22.1, "{after:?}");
    }

    #[test]
    fn easy_scenes_get_finer_and_still_stay_small() {
        let mut governor = QualityGovernor::new(22, 20_000_000, 60.0);
        let [_, calm, _, busy] = record(
            &mut governor,
            &[(15, 5.0), (60, 5.0), (15, 12.0), (60, 12.0)],
        )[..] else {
            panic!("four scenes");
        };
        assert!(calm.1 < 16.0 && calm.0 < 14.0, "{calm:?}");
        assert!(busy.1 < 22.1 && busy.0 < 16.5, "{busy:?}");
    }
}
