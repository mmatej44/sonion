//! How things move that have some weight. Everything else follows [`super::theme::ease`].

/// The longest step one frame may take. After a slow frame things move on from where they were,
/// instead of being there at once.
const FRAME: f32 = 1.0 / 30.0;

/// The time since the last frame, for things that move.
pub fn step(ctx: &eframe::egui::Context) -> f32 {
    ctx.input(|input| input.stable_dt).min(FRAME)
}

/// A value that is pulled to its place and swings in.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spring {
    pub value: f32,
    speed: f32,
}

impl Spring {
    pub fn at(value: f32) -> Self {
        Self { value, speed: 0.0 }
    }

    /// Moves on by `time` seconds. A higher `pull` is faster. With a `hold` of 1 it does not
    /// swing at all, with less it goes a little too far first. True while it moves.
    pub fn follow(&mut self, target: f32, time: f32, pull: f32, hold: f32) -> bool {
        const STEP: f32 = 1.0 / 480.0;
        let mut left = time;
        while left > 0.0 {
            let step = left.min(STEP);
            let force = pull * pull * (target - self.value) - 2.0 * hold * pull * self.speed;
            self.speed += force * step;
            self.value += self.speed * step;
            left -= STEP;
        }
        if (target - self.value).abs() < 0.05 && self.speed.abs() < 1.0 {
            *self = Self::at(target);
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn springs_arrive_and_rest() {
        let mut spring = Spring::at(0.0);
        let (mut furthest, mut frames) = (0.0_f32, 0);
        while spring.follow(100.0, 1.0 / 60.0, 20.0, 0.8) {
            furthest = furthest.max(spring.value);
            frames += 1;
            assert!(frames < 60, "still moving at {}", spring.value);
        }
        assert!((spring.value - 100.0).abs() < f32::EPSILON);
        assert!(furthest > 100.5 && furthest < 103.0, "{furthest}");
        // A stiff one does not go too far.
        let mut spring = Spring::at(0.0);
        while spring.follow(100.0, 1.0 / 60.0, 20.0, 1.0) {
            assert!(spring.value <= 100.01);
        }
    }
}
