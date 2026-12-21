//! A log source for the stress test: an OS thread writes lines at a set rate into a channel; the UI drains it
//! once per frame into a bounded ring, so the view costs the same at 100 or 100 000 lines a second.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

pub struct LogFeed {
    rate: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    rx: Receiver<String>,
}

const LEVELS: [&str; 4] = ["INFO", "DEBUG", "WARN", "INFO"];
const MSGS: [&str; 5] = [
    "outbound/hysteria2[proxy-a]: connection established 203.0.113.7:443",
    "router: match rule_set[geosite-kr] → direct",
    "dns: exchanged A www.example.com 93.184.215.14 (12ms)",
    "inbound/mixed[0]: 127.0.0.1:52144 → api.github.com:443",
    "outbound/direct: 한국어 로그 줄도 섞어서 글꼴 대체가 되는지 본다",
];

impl LogFeed {
    /// Starts the producer thread at `rate` lines a second (0 = paused).
    pub fn start(rate: u32) -> Self {
        let (tx, rx) = channel();
        let rate = Arc::new(AtomicU32::new(rate));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, s) = (rate.clone(), stop.clone());
        thread::Builder::new().name("log-feed".into()).spawn(move || produce(tx, r, s)).expect("log thread");
        Self { rate, stop, rx }
    }

    pub fn set_rate(&self, rate: u32) {
        self.rate.store(rate, Ordering::Relaxed);
    }

    /// Moves everything written so far into `ring` (keeping at most `cap` lines); returns how many came.
    pub fn drain_into(&self, ring: &mut VecDeque<String>, cap: usize) -> usize {
        let mut n = 0;
        for line in self.rx.try_iter() {
            if ring.len() == cap {
                ring.pop_front();
            }
            ring.push_back(line);
            n += 1;
        }
        n
    }
}

impl Drop for LogFeed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn produce(tx: Sender<String>, rate: Arc<AtomicU32>, stop: Arc<AtomicBool>) {
    let start = Instant::now();
    let mut seq: u64 = 0;
    let mut owed = 0.0f64;
    let mut last = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(5));
        let now = Instant::now();
        owed += rate.load(Ordering::Relaxed) as f64 * (now - last).as_secs_f64();
        last = now;
        while owed >= 1.0 {
            owed -= 1.0;
            seq += 1;
            let t = start.elapsed().as_secs_f64();
            let i = seq as usize;
            let line = format!("{t:>10.3}  {:<5}  #{seq:<8} {}", LEVELS[i % 4], MSGS[i % 5]);
            if tx.send(line).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_newest_lines() {
        let feed = LogFeed::start(20_000);
        thread::sleep(Duration::from_millis(200));
        feed.set_rate(0);
        let mut ring = VecDeque::new();
        let n = feed.drain_into(&mut ring, 100);
        assert!(n > 100, "{n}");
        assert_eq!(ring.len(), 100);
        let seq = |s: &str| s.split('#').nth(1).unwrap().split_whitespace().next().unwrap().parse::<u64>().unwrap();
        assert_eq!(seq(ring.back().unwrap()), n as u64);
    }
}
