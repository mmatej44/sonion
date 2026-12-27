//! When to draw, and when to rest.

use std::time::{Duration, Instant};

use eframe::egui;

use crate::memory;

/// Without anything to do for this long, it is quiet. In seconds.
const QUIET: f64 = 6.0;

/// Draws no more often than the screen can show it.
///
/// Usually the driver of the graphics card waits for the screen after every frame. It can be told
/// not to, for all programs at once, and people who play games often do that. Then everything that
/// moves was drawn a thousand times a second, which only made the computer warm.
#[derive(Default)]
pub struct Pace {
    last: Option<Instant>,
}

impl Pace {
    /// Call it when a frame begins. Returns right away if the last one was long enough ago.
    pub fn wait(&mut self, ctx: &egui::Context) {
        let rate = ctx.input(|input| input.viewport().monitor_refresh_rate);
        if let Some(left) = self.last.and_then(|last| rest(last.elapsed(), rate)) {
            wait_for_screen(left);
        }
        self.last = Some(Instant::now());
    }
}

/// How long it takes until the screen shows the next frame, if this one is far too early for that.
/// Someone else is waiting for the screen already if it is only a little early.
fn rest(elapsed: Duration, rate: Option<f32>) -> Option<Duration> {
    let rate = rate.filter(|rate| *rate >= 24.0).unwrap_or(120.0);
    let period = Duration::from_secs_f32(1.0 / rate);
    (elapsed < period.mul_f32(0.75)).then(|| period - elapsed)
}

fn wait_for_screen(left: Duration) {
    #[cfg(windows)]
    {
        #[link(name = "dwmapi")]
        unsafe extern "system" {
            fn DwmFlush() -> i32;
        }

        // SAFETY: takes nothing, and returns once Windows has put the next picture together.
        if unsafe { DwmFlush() } >= 0 {
            return;
        }
    }
    std::thread::sleep(left);
}

/// Notices when nobody does anything any more, and tidies up once.
#[derive(Default)]
pub struct Rest {
    /// When something happened last.
    busy: f64,
    is_tidy: bool,
}

impl Rest {
    /// Call it on every frame. `is_busy` says whether something is going on by itself.
    pub fn check(&mut self, ctx: &egui::Context, is_busy: bool) {
        let (now, is_used) = ctx.input(|input| {
            let is_used = !input.events.is_empty() || input.pointer.any_down();
            (input.time, is_used)
        });
        match self.wait(now, is_busy || is_used) {
            Some(wait) if wait > 0.0 =>
            {
                #[expect(clippy::cast_possible_truncation, reason = "a few seconds")]
                ctx.request_repaint_after_secs(wait as f32)
            }
            Some(_) => memory::tidy_up(),
            None => {}
        }
    }

    /// How long until it is time to tidy up, or nothing if that is done.
    fn wait(&mut self, now: f64, is_busy: bool) -> Option<f64> {
        if is_busy {
            self.busy = now;
            self.is_tidy = false;
        }
        if self.is_tidy {
            return None;
        }
        let wait = self.busy + QUIET - now;
        self.is_tidy = wait <= 0.0;
        Some(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_waits_when_nobody_else_does() {
        let ms = Duration::from_millis;
        // The driver waits, which takes about as long as a frame is shown.
        assert_eq!(rest(ms(16), Some(60.0)), None);
        assert_eq!(rest(ms(13), Some(60.0)), None);
        assert_eq!(rest(ms(500), Some(60.0)), None);
        // It does not.
        let left = rest(ms(1), Some(60.0)).expect("too early");
        assert!(left > ms(15) && left < ms(16), "{left:?}");
        assert_eq!(rest(ms(4), Some(240.0)), None);
        assert!(rest(ms(1), Some(240.0)).is_some_and(|left| left < ms(4)));
        // Screens that do not say how fast they are, or tell nonsense.
        for rate in [None, Some(0.0)] {
            assert!(rest(ms(1), rate).is_some_and(|left| left < ms(8)));
        }
    }

    #[test]
    fn tidies_up_once_it_is_quiet() {
        let mut rest = Rest::default();
        assert_eq!(rest.wait(0.0, true), Some(QUIET));
        assert_eq!(rest.wait(QUIET - 1.0, false), Some(1.0));
        assert_eq!(rest.wait(QUIET - 1.0, true), Some(QUIET), "somebody moved");
        assert!(
            rest.wait(3.0 * QUIET, false)
                .is_some_and(|wait| wait <= 0.0)
        );
        assert_eq!(rest.wait(4.0 * QUIET, false), None, "once is enough");
        assert_eq!(rest.wait(5.0 * QUIET, true), Some(QUIET));
    }
}
