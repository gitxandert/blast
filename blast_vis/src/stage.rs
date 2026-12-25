//! The stage: a show's pictures fitted to the screen, and the buffers a
//! frame is drawn in.

use crate::{
    morph::Canvas,
    picture::Picture,
    pixels::Pixels,
    render::{self, Look, Origin},
    show::{Frame, Show},
};

/// A rectangle of the screen in cells, 0-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub row: u16,
    pub col: u16,
    pub cols: u16,
    pub rows: u16,
}

/// Pictures and the drawing state for one screen size. A picture is fitted
/// once per size, when it is first drawn, so a frame only blends and renders.
pub struct Stage {
    pictures: Vec<Option<Picture>>,
    // `pictures` fitted to `size`, those drawn so far
    fitted: Vec<Option<Pixels>>,
    // the pixel size `fitted` is for
    size: (usize, usize),
    // the frame being blended
    canvas: Canvas,
    // stands in for a picture the stage doesn't have
    black: Pixels,
    pub look: Look,
}

impl Stage {
    /// A stage for `pictures` (a show's picture numbers index into them).
    pub fn new(pictures: Vec<Picture>, look: Look) -> Self {
        let mut stage = Self::empty(pictures.len(), look);
        stage.pictures = pictures.into_iter().map(Some).collect();
        stage
    }

    /// A stage with room for `len` pictures, to be `put` there.
    pub fn empty(len: usize, look: Look) -> Self {
        Self {
            pictures: vec![None; len],
            fitted: vec![None; len],
            size: (0, 0),
            canvas: Canvas::new(0, 0),
            black: Pixels::black(0, 0),
            look,
        }
    }

    /// Gives the stage picture `at`.
    pub fn put(&mut self, at: usize, picture: Picture) {
        if let (Some(p), Some(f)) = (self.pictures.get_mut(at), self.fitted.get_mut(at)) {
            *p = Some(picture);
            *f = None;
        }
    }

    /// Forgets picture `at`.
    pub fn drop(&mut self, at: usize) {
        if let (Some(p), Some(f)) = (self.pictures.get_mut(at), self.fitted.get_mut(at)) {
            (*p, *f) = (None, None);
        }
    }

    /// Whether it has picture `at`.
    pub fn has(&self, at: usize) -> bool {
        self.pictures.get(at).is_some_and(Option::is_some)
    }

    /// How many pictures it has room for.
    pub fn len(&self) -> usize {
        self.pictures.len()
    }

    /// Whether it holds no pictures.
    pub fn is_empty(&self) -> bool {
        self.pictures.is_empty()
    }

    /// Appends `show` at `beat`, drawn into `area`, to `out`. A picture the
    /// stage doesn't have draws black.
    pub fn draw(&mut self, show: &Show, beat: f64, area: Area, out: &mut String) {
        self.draw_frame(&show.at(beat), area, out);
    }

    /// The same for a frame of a show.
    pub fn draw_frame(&mut self, frame: &Frame, area: Area, out: &mut String) {
        self.resize(usize::from(area.cols), 2 * usize::from(area.rows));
        let origin = Origin {
            row: area.row,
            col: area.col,
        };
        match *frame {
            Frame::Still { picture } => {
                self.fit(picture);
                render::draw(self.pixels(picture), None, &self.look, origin, out);
            }
            Frame::Morph {
                from,
                to,
                morph,
                at,
            } => {
                self.fit(from);
                self.fit(to);
                let mut canvas = std::mem::replace(&mut self.canvas, Canvas::new(0, 0));
                morph.blend(self.pixels(from), self.pixels(to), at, &mut canvas);
                let glyphs = Some(canvas.glyphs.as_slice());
                render::draw(&canvas.px, glyphs, &self.look, origin, out);
                self.canvas = canvas;
            }
        }
    }

    fn pixels(&self, at: usize) -> &Pixels {
        self.fitted
            .get(at)
            .and_then(Option::as_ref)
            .unwrap_or(&self.black)
    }

    fn fit(&mut self, at: usize) {
        if let (Some(Some(p)), Some(f @ None)) = (self.pictures.get(at), self.fitted.get_mut(at)) {
            *f = Some(Pixels::fit(p, self.size.0, self.size.1));
        }
    }

    fn resize(&mut self, width: usize, height: usize) {
        if self.size == (width, height) {
            return;
        }
        self.size = (width, height);
        self.fitted.fill(None);
        self.canvas = Canvas::new(width, height);
        self.black = Pixels::black(width, height);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        morph::{Curve, Disorder, Morph, Pattern},
        show::{Dur, Timing},
    };

    fn solid(rgb: [u8; 3]) -> Picture {
        Picture {
            width: 4,
            height: 4,
            rgb: rgb.repeat(16),
        }
    }

    // two pictures, a change every 4 beats over 2, linear fade
    fn show(disorder: Disorder) -> Show {
        let timing = Timing {
            period: 4.0,
            every: Dur::Periods(1.0),
            over: Dur::Beats(2.0),
        };
        let morph = Morph {
            curve: Curve::Linear,
            pattern: Pattern::Fade,
            disorder,
        };
        Show::new(2, timing, morph).expect("show")
    }

    fn draw_show(stage: &mut Stage, show: &Show, beat: f64, cols: u16, rows: u16) -> String {
        let mut out = String::new();
        let area = Area {
            row: 0,
            col: 0,
            cols,
            rows,
        };
        stage.draw(show, beat, area, &mut out);
        out
    }

    fn draw(stage: &mut Stage, beat: f64, cols: u16, rows: u16) -> String {
        draw_show(stage, &show(Disorder::NONE), beat, cols, rows)
    }

    #[test]
    fn draws_stills_and_morphs() {
        let mut stage = Stage::new(
            vec![solid([200, 0, 0]), solid([0, 0, 200])],
            Look::default(),
        );
        let still = draw(&mut stage, 1.0, 4, 2);
        assert!(still.contains("38;2;200;0;0;48;2;200;0;0m"), "{still:?}");
        let halfway = draw(&mut stage, 5.0, 4, 2);
        assert!(
            halfway.contains("38;2;100;0;100;48;2;100;0;100m"),
            "{halfway:?}"
        );
        assert_eq!(halfway.matches('▀').count(), 8);
    }

    #[test]
    fn scramble_reaches_the_screen() {
        let mut stage = Stage::new(vec![solid([9, 9, 9]), solid([9, 9, 9])], Look::default());
        let scramble = Disorder {
            scramble: 1.0,
            ..Disorder::NONE
        };
        let out = draw_show(&mut stage, &show(scramble), 5.0, 4, 2);
        assert!(out.matches('▀').count() < 8, "{out:?}");
        // a still never scrambles
        let out = draw_show(&mut stage, &show(scramble), 7.0, 4, 2);
        assert_eq!(out.matches('▀').count(), 8);
    }

    #[test]
    fn refits_when_the_area_changes() {
        let mut stage = Stage::new(vec![solid([9, 9, 9]), solid([9, 9, 9])], Look::default());
        assert_eq!(draw(&mut stage, 1.0, 4, 2).matches('▀').count(), 8);
        assert_eq!(draw(&mut stage, 1.0, 10, 3).matches('▀').count(), 30);
        assert_eq!(draw(&mut stage, 1.0, 0, 0), "");
    }

    #[test]
    fn missing_pictures_draw_black() {
        let mut stage = Stage::new(vec![solid([200, 0, 0])], Look::default());
        let out = draw(&mut stage, 5.0, 2, 1);
        assert!(out.contains("38;2;100;0;0;48;2;100;0;0m"), "{out:?}");
        let out = draw(&mut stage, 7.0, 2, 1);
        assert!(out.contains("38;2;0;0;0;48;2;0;0;0m"), "{out:?}");
    }
}
