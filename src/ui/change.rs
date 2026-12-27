//! How one page takes the place of another: both are painted on sheets, and the sheets move.

use eframe::egui::{Vec2, vec2};

use super::{
    glass::Slide,
    theme::{ENTER, ease},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// To a tab further right or left.
    Right,
    Left,
    /// Closer to something, like a title from a list, and back.
    In,
    Out,
}

pub struct Change {
    /// The sheet the new page is painted on. The old one is on the other.
    pub sheet: usize,
    way: Way,
    progress: f32,
    /// Where the old page was when it had to go, which matters if it had just come.
    from: Slide,
}

impl Change {
    /// Starts to move. A change that was still going on hands its page over from where it is.
    pub fn new(running: Option<Self>, way: Way, window: Vec2) -> Self {
        let (sheet, from) = match running {
            Some(running) => {
                let from = running.new_page(window);
                (1 - running.sheet, from)
            }
            None => (1, Slide::still(0)),
        };
        Self {
            sheet,
            way,
            progress: 0.0,
            from,
        }
    }

    pub fn go_on(&mut self, time: f32) {
        self.progress = (self.progress + time / ENTER).min(1.0);
    }

    pub fn is_over(&self) -> bool {
        self.progress >= 1.0
    }

    /// Where both pages are now, the one that is below first.
    pub fn slides(&self, window: Vec2) -> Vec<Slide> {
        let mut slides = Vec::new();
        let old = self.old_page(window);
        if old.opacity > 0.0 {
            slides.push(old);
        }
        slides.push(self.new_page(window));
        slides
    }

    fn old_page(&self, window: Vec2) -> Slide {
        let moved = ease(self.progress);
        let (side, zoom) = self.way.leaves();
        Slide {
            sheet: 1 - self.sheet,
            offset: self.from.offset + vec2(side * reach(window) * moved, 0.0),
            zoom: self.from.zoom * (1.0 + zoom * moved),
            opacity: self.from.opacity * (1.0 - smooth(self.progress / 0.45)),
        }
    }

    fn new_page(&self, window: Vec2) -> Slide {
        let left = 1.0 - ease(self.progress);
        let (side, zoom) = self.way.leaves();
        Slide {
            sheet: self.sheet,
            // It comes from where the old one does not go.
            offset: vec2(-side * reach(window) * left, 0.0),
            zoom: 1.0 - zoom * left,
            opacity: smooth((self.progress - 0.06) / 0.5),
        }
    }
}

impl Way {
    /// To which side the old page goes, and how much it grows.
    fn leaves(self) -> (f32, f32) {
        match self {
            Self::Right => (-1.0, 0.0),
            Self::Left => (1.0, 0.0),
            Self::In => (0.0, 0.05),
            Self::Out => (0.0, -0.05),
        }
    }
}

/// How far pages move. Not across the whole window, which would be a lot to look at.
fn reach(window: Vec2) -> f32 {
    (window.x * 0.2).min(360.0)
}

fn smooth(progress: f32) -> f32 {
    let t = progress.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Vec2 = vec2(1280.0, 800.0);

    #[test]
    fn pages_go_to_the_side_of_their_tab() {
        let mut change = Change::new(None, Way::Right, WINDOW);
        change.go_on(0.08);
        let [old, new] = change.slides(WINDOW)[..] else {
            panic!("both pages should be there");
        };
        assert_eq!((old.sheet, new.sheet), (0, 1));
        assert!(old.offset.x < 0.0 && new.offset.x > 0.0);
        assert!(old.opacity < 1.0 && new.opacity > 0.0);
        while !change.is_over() {
            change.go_on(0.02);
        }
        let [new] = change.slides(WINDOW)[..] else {
            panic!("the old page should be gone");
        };
        assert!(new.offset.length() < 0.01 && (new.opacity - 1.0).abs() < 0.01);
    }

    #[test]
    fn a_page_that_just_came_goes_from_where_it_is() {
        let mut change = Change::new(None, Way::Right, WINDOW);
        change.go_on(0.1);
        let was = change.new_page(WINDOW);
        let next = Change::new(Some(change), Way::Left, WINDOW);
        let old = next.old_page(WINDOW);
        assert_eq!((old.sheet, next.sheet), (1, 0));
        assert!((old.offset - was.offset).length() < 0.01);
        assert!((old.opacity - was.opacity).abs() < 0.01);
    }
}
