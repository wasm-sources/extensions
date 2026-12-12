use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct RateLimit(Mutex<VecDeque<Instant>>);

impl RateLimit {
    pub fn wait(&self, permits: usize, seconds: u64) {
        if permits == 0 || seconds == 0 {
            return;
        }
        let period = Duration::from_secs(seconds);
        loop {
            let wait = {
                let Ok(mut dispatches) = self.0.lock() else {
                    return;
                };
                let now = Instant::now();
                while dispatches
                    .front()
                    .is_some_and(|first| now.duration_since(*first) >= period)
                {
                    dispatches.pop_front();
                }
                if dispatches.len() < permits {
                    dispatches.push_back(now);
                    return;
                }
                dispatches
                    .front()
                    .map(|first| period.saturating_sub(now.duration_since(*first)))
            };
            if let Some(wait) = wait {
                std::thread::sleep(wait);
            }
        }
    }
}
