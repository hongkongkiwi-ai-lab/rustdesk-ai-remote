//! Lease arithmetic. Pure functions over `Instant` so they are unit-tested without sleeping.

use std::time::{Duration, Instant};

/// Why a lease ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expiry {
    /// No successful call for `idle`.
    Idle,
    /// The session existed longer than `hard`.
    Hard,
}

impl Expiry {
    pub fn as_str(self) -> &'static str {
        match self {
            Expiry::Idle => "idle",
            Expiry::Hard => "hard",
        }
    }

    pub fn reason(self) -> String {
        match self {
            Expiry::Idle => "lease expired: idle".to_string(),
            Expiry::Hard => "lease expired: hard cap".to_string(),
        }
    }
}

/// A sliding idle lease bounded by a hard cap counted from creation.
#[derive(Clone, Copy, Debug)]
pub struct Lease {
    idle: Duration,
    hard: Duration,
    created: Instant,
    renewed: Instant,
}

impl Lease {
    pub fn new(idle: Duration, hard: Duration, now: Instant) -> Self {
        Lease {
            idle,
            hard,
            created: now,
            renewed: now,
        }
    }

    /// Extend the idle window from `now`. Never moves the hard cap.
    pub fn renew(&mut self, now: Instant) {
        if now > self.renewed {
            self.renewed = now;
        }
    }

    /// When the session ends if nothing renews it.
    pub fn expires_at(&self) -> Instant {
        let idle_at = self.renewed + self.idle;
        let hard_at = self.created + self.hard;
        idle_at.min(hard_at)
    }

    /// The expiry that is in effect at `now`, if any.
    pub fn expired(&self, now: Instant) -> Option<Expiry> {
        let hard_at = self.created + self.hard;
        if now >= hard_at {
            return Some(Expiry::Hard);
        }
        if now >= self.renewed + self.idle {
            return Some(Expiry::Idle);
        }
        None
    }

    pub fn idle_remaining(&self, now: Instant) -> Duration {
        (self.renewed + self.idle).saturating_duration_since(now)
    }

    pub fn hard_remaining(&self, now: Instant) -> Duration {
        (self.created + self.hard).saturating_duration_since(now)
    }

    /// Seconds with one decimal, for the API.
    pub fn idle_remaining_s(&self, now: Instant) -> f64 {
        (self.idle_remaining(now).as_millis() as f64 / 1000.0 * 10.0).round() / 10.0
    }

    pub fn hard_remaining_s(&self, now: Instant) -> f64 {
        (self.hard_remaining(now).as_millis() as f64 / 1000.0 * 10.0).round() / 10.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One fixed base so every test instant is on the same timeline.
    fn base() -> Instant {
        static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *BASE.get_or_init(Instant::now)
    }

    fn s(sec: u64) -> Instant {
        base() + Duration::from_secs(sec)
    }

    #[test]
    fn defaults_are_sixty_and_ten_minutes() {
        let l = Lease::new(Duration::from_secs(600), Duration::from_secs(3600), s(0));
        assert_eq!(l.expires_at(), s(600));
        assert_eq!(l.expired(s(599)), None);
        assert_eq!(l.expired(s(600)), Some(Expiry::Idle));
    }

    #[test]
    fn renew_extends_idle_but_not_hard_cap() {
        let mut l = Lease::new(Duration::from_secs(10), Duration::from_secs(100), s(0));
        l.renew(s(9));
        assert_eq!(l.expired(s(10)), None);
        assert_eq!(l.expired(s(18)), None);
        assert_eq!(l.expired(s(19)), Some(Expiry::Idle));
        l.renew(s(19));
        l.renew(s(95));
        assert_eq!(l.expires_at(), s(100));
        assert_eq!(l.expired(s(99)), None);
        assert_eq!(l.expired(s(100)), Some(Expiry::Hard));
        assert_eq!(l.expired(s(1000)), Some(Expiry::Hard));
    }

    #[test]
    fn hard_cap_wins_when_shorter_than_idle() {
        let l = Lease::new(Duration::from_secs(600), Duration::from_secs(60), s(0));
        assert_eq!(l.expired(s(60)), Some(Expiry::Hard));
        assert_eq!(l.idle_remaining(s(30)), Duration::from_secs(570));
        assert_eq!(l.hard_remaining(s(30)), Duration::from_secs(30));
    }

    #[test]
    fn renew_never_moves_backwards() {
        let mut l = Lease::new(Duration::from_secs(10), Duration::from_secs(100), s(0));
        l.renew(s(5));
        l.renew(s(2));
        assert_eq!(l.expired(s(14)), None);
        assert_eq!(l.expired(s(15)), Some(Expiry::Idle));
    }

    #[test]
    fn remaining_is_clamped_at_zero_and_rounded() {
        let l = Lease::new(Duration::from_millis(1500), Duration::from_secs(3), s(0));
        assert_eq!(l.idle_remaining_s(s(0)), 1.5);
        assert_eq!(l.idle_remaining_s(s(5)), 0.0);
        assert_eq!(l.hard_remaining_s(s(5)), 0.0);
        assert_eq!(l.hard_remaining_s(s(0) + Duration::from_millis(500)), 2.5);
    }
}
