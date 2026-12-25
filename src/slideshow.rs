//! When to move on to the next image.

use std::time::{Duration, Instant};

pub struct Slideshow {
    pub on: bool,
    pub delay: Duration,
    /// Set once the image is on screen, so that loading does not count.
    pub due: Option<Instant>,
}

impl Slideshow {
    /// Starts at once if `on`.
    pub fn new(on: bool, delay: Duration) -> Self {
        Slideshow {
            on,
            delay,
            due: None,
        }
    }

    /// Switches on or off; a number of seconds always switches on.
    pub fn toggle(&mut self, seconds: Option<u32>) {
        match seconds.filter(|&s| s > 0) {
            Some(s) => (self.on, self.delay) = (true, Duration::from_secs(s.into())),
            None => self.on = !self.on,
        }
        self.due = None;
    }

    /// Starts the wait. A bad file is waited for like any other.
    pub fn shown(&mut self, now: Instant) {
        self.due = self.on.then(|| now + self.delay);
    }

    /// Stops the wait until the next image is shown.
    pub fn loading(&mut self) {
        self.due = None;
    }

    /// Whether to move on now.
    pub fn tick(&mut self, now: Instant) -> bool {
        self.due.take_if(|due| *due <= now).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_from_the_moment_an_image_is_shown() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut s = Slideshow::new(true, ms(2500));
        assert_eq!(s.due, None, "nothing shown yet");
        s.shown(t);
        assert!(!s.tick(t + ms(2499)));
        assert!(s.tick(t + ms(2500)));
        assert_eq!((s.tick(t + ms(9999)), s.due), (false, None));
        s.shown(t + ms(4000));
        assert_eq!(s.due, Some(t + ms(6500)));
        s.loading();
        assert!(!s.tick(t + ms(9999)));
    }

    #[test]
    fn switches_on_and_off() {
        let t = Instant::now();
        let mut s = Slideshow::new(false, Duration::from_secs(5));
        s.shown(t);
        assert_eq!(s.due, None);
        s.toggle(None);
        assert!(s.on && s.delay == Duration::from_secs(5));
        s.toggle(Some(2));
        assert!(
            s.on && s.delay == Duration::from_secs(2),
            "a count restarts"
        );
        s.shown(t);
        s.toggle(None);
        assert_eq!((s.on, s.due), (false, None));
        s.toggle(Some(0));
        assert!(s.on && s.delay == Duration::from_secs(2));
    }
}
