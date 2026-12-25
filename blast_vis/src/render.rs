//! Pixels to terminal text: half-block cells or ASCII characters.
//!
//! Each row is placed with an absolute cursor move, so a frame can be drawn
//! anywhere on the screen (a pane, the whole screen) whatever the terminal's
//! newline handling. A color code is written only when the color changes.

use std::fmt::Write;

use crate::pixels::Pixels;

/// How pixels become characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `▀` with the top pixel as foreground and the bottom as background:
    /// two truecolor pixels per cell.
    Half,
    /// One character per cell, picked by brightness from the ramp.
    Ascii,
}

named!(Mode, "mode", {
    Half => "half",
    Ascii => "ascii",
});

/// Everything about how a frame is drawn except its pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub mode: Mode,
    /// ASCII only: color each character with its pixels' hue.
    pub color: bool,
    /// ASCII only: characters from darkest to brightest.
    pub ramp: Vec<char>,
}

/// The default ASCII ramp, darkest first.
pub const RAMP: &str = " .:-=+*#%@";

/// What a scrambled cell shows in ASCII mode.
pub const SCRAMBLE_GLYPHS: &str = "!#$%&*+/<=>?@[]{}~^0123456789ABCDEFGHXYZ";
/// What a scrambled cell shows in half-block mode.
pub const SCRAMBLE_BLOCKS: &str = "▀▄█▌▐▖▗▘▝▚▞▙▛▜▟░▒▓";

impl Default for Look {
    fn default() -> Self {
        Self {
            mode: Mode::Half,
            color: true,
            ramp: RAMP.chars().collect(),
        }
    }
}

/// Where on the screen to draw: 0-based cell coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    pub row: u16,
    pub col: u16,
}

/// Appends `px` drawn with `look` at `origin` to `out`. `px` is two pixel
/// rows per text row (an odd last row is dropped). `glyphs`, when given,
/// has one entry per cell: 0 draws the cell as usual, anything else draws a
/// scramble glyph picked by it. Ends with the colors reset.
pub fn draw(px: &Pixels, glyphs: Option<&[u32]>, look: &Look, origin: Origin, out: &mut String) {
    let scramble: Vec<char> = match look.mode {
        Mode::Half => SCRAMBLE_BLOCKS.chars().collect(),
        Mode::Ascii => SCRAMBLE_GLYPHS.chars().collect(),
    };
    for row in 0..px.height / 2 {
        // writing to a String can't fail
        let _ = write!(
            out,
            "\x1b[{};{}H",
            usize::from(origin.row) + row + 1,
            usize::from(origin.col) + 1
        );
        let row_glyphs = glyphs.and_then(|g| g.get(row * px.width..(row + 1) * px.width));
        let glyph = |x: usize| {
            row_glyphs
                .and_then(|g| g.get(x))
                .filter(|&&g| g != 0)
                .map(|&g| scramble[g as usize % scramble.len()])
        };
        match look.mode {
            Mode::Half => half_row(px, row, glyph, out),
            Mode::Ascii => ascii_row(px, row, look, glyph, out),
        }
        out.push_str("\x1b[0m");
    }
}

fn half_row(px: &Pixels, row: usize, glyph: impl Fn(usize) -> Option<char>, out: &mut String) {
    let mut last = None;
    for x in 0..px.width {
        let (top, bottom) = (px.get(x, 2 * row), px.get(x, 2 * row + 1));
        let (ch, colors) = match glyph(x) {
            // the shape in the cell's hue, on a dim version of it, so it
            // shows even where both pixels match
            Some(ch) => {
                let mean = average(top, bottom);
                (ch, (full_strength(mean), to_u8(mean.map(|c| c * 0.25))))
            }
            None => ('▀', (to_u8(top), to_u8(bottom))),
        };
        if last != Some(colors) {
            let ([r, g, b], [br, bg, bb]) = colors;
            let _ = write!(out, "\x1b[38;2;{r};{g};{b};48;2;{br};{bg};{bb}m");
            last = Some(colors);
        }
        out.push(ch);
    }
}

fn ascii_row(
    px: &Pixels,
    row: usize,
    look: &Look,
    glyph: impl Fn(usize) -> Option<char>,
    out: &mut String,
) {
    let top = look.ramp.len().saturating_sub(1) as f32;
    let mut last = None;
    for x in 0..px.width {
        let rgb = average(px.get(x, 2 * row), px.get(x, 2 * row + 1));
        let luma = 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2];
        let ch = glyph(x).unwrap_or_else(|| {
            look.ramp
                .get((luma / 255.0 * top).round() as usize)
                .copied()
                .unwrap_or(' ')
        });
        if look.color && ch != ' ' {
            // the character's density already shows brightness, so it takes
            // its hue at full strength
            let fg = full_strength(rgb);
            if last != Some(fg) {
                let [r, g, b] = fg;
                let _ = write!(out, "\x1b[38;2;{r};{g};{b}m");
                last = Some(fg);
            }
        }
        out.push(ch);
    }
}

fn average(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| ((a[c] + b[c]) * 0.5).clamp(0.0, 255.0))
}

// the hue with its brightest channel at 255
fn full_strength(rgb: [f32; 3]) -> [u8; 3] {
    let max = rgb[0].max(rgb[1]).max(rgb[2]).max(1.0);
    to_u8(rgb.map(|c| c * 255.0 / max))
}

fn to_u8(p: [f32; 3]) -> [u8; 3] {
    p.map(|c| c.round().clamp(0.0, 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(width: usize, height: usize, f: impl Fn(usize, usize) -> [f32; 3]) -> Pixels {
        let data = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| f(x, y))
            .collect();
        Pixels {
            width,
            height,
            data,
        }
    }

    fn render(px: &Pixels, look: &Look) -> String {
        render_with(px, None, look)
    }

    fn render_with(px: &Pixels, glyphs: Option<&[u32]>, look: &Look) -> String {
        let mut out = String::new();
        draw(px, glyphs, look, Origin { row: 2, col: 4 }, &mut out);
        out
    }

    fn ascii(color: bool) -> Look {
        Look {
            mode: Mode::Ascii,
            color,
            ..Look::default()
        }
    }

    #[test]
    fn half_blocks_carry_two_pixels_and_skip_repeated_colors() {
        // red on top, blue below, three columns
        let px = pixels(3, 2, |_, y| {
            if y == 0 {
                [255.0, 0.0, 0.0]
            } else {
                [0.0, 0.0, 255.0]
            }
        });
        let out = render(&px, &Look::default());
        assert_eq!(out, "\x1b[3;5H\x1b[38;2;255;0;0;48;2;0;0;255m▀▀▀\x1b[0m");
    }

    #[test]
    fn rows_are_placed_absolutely() {
        let px = pixels(1, 4, |_, _| [0.0; 3]);
        let out = render(&px, &Look::default());
        assert!(out.starts_with("\x1b[3;5H"));
        assert!(out.contains("\x1b[4;5H"));
        assert_eq!(out.matches('▀').count(), 2);
    }

    #[test]
    fn ascii_maps_brightness_to_the_ramp() {
        // 0, 127 and 254: the ramp's first, middle and last characters
        let px = pixels(3, 2, |x, _| [x as f32 * 127.0; 3]);
        assert_eq!(render(&px, &ascii(false)), "\x1b[3;5H =@\x1b[0m");
    }

    #[test]
    fn colored_ascii_uses_full_strength_hue() {
        let px = pixels(1, 2, |_, _| [100.0, 50.0, 0.0]);
        let out = render(&px, &ascii(true));
        assert!(out.contains("\x1b[38;2;255;128;0m"), "{out:?}");
    }

    #[test]
    fn out_of_range_pixels_are_clamped() {
        let px = pixels(1, 2, |_, y| if y == 0 { [-40.0; 3] } else { [300.0; 3] });
        let out = render(&px, &Look::default());
        assert!(out.contains("38;2;0;0;0;48;2;255;255;255m"), "{out:?}");
    }

    #[test]
    fn scrambled_cells_draw_glyphs_for_the_mode() {
        let px = pixels(3, 2, |_, _| [200.0, 100.0, 0.0]);
        let glyphs = [0, 1, 2];
        let out = render_with(&px, Some(&glyphs), &ascii(false));
        let ch: Vec<char> = SCRAMBLE_GLYPHS.chars().collect();
        // luma 118.5: the ramp's '=' where there's no glyph
        assert_eq!(out, format!("\x1b[3;5H={}{}\x1b[0m", ch[1], ch[2]));

        let out = render_with(&px, Some(&glyphs), &Look::default());
        let blocks: Vec<char> = SCRAMBLE_BLOCKS.chars().collect();
        assert!(
            out.contains(blocks[1]) && out.contains(blocks[2]),
            "{out:?}"
        );
        // the shape in full-strength hue on a dim background
        assert!(out.contains("38;2;255;128;0;48;2;50;25;0m"), "{out:?}");
    }

    #[test]
    fn modes_parse_by_name() {
        assert_eq!("half".parse::<Mode>(), Ok(Mode::Half));
        assert_eq!(Mode::Ascii.name().parse::<Mode>(), Ok(Mode::Ascii));
        assert!("sixel".parse::<Mode>().is_err());
    }
}
