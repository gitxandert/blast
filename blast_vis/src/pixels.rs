//! Pictures at the terminal's resolution.

use crate::picture::Picture;

/// An RGB image at the half-block grid's resolution: one pixel per column and
/// two per text row, so pixels are about square. Channels are `0.0..=255.0`
/// (morphs may overshoot; rendering clamps).
#[derive(Clone, Debug, PartialEq)]
pub struct Pixels {
    pub width: usize,
    pub height: usize,
    pub data: Vec<[f32; 3]>,
}

impl Pixels {
    /// All black.
    pub fn black(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![[0.0; 3]; width * height],
        }
    }

    /// The pixel at `x`, `y`.
    pub fn get(&self, x: usize, y: usize) -> [f32; 3] {
        self.data[y * self.width + x]
    }

    /// `picture` scaled to fit inside `width × height`, its aspect kept,
    /// centered on black. Shrinking averages every source pixel under a
    /// target pixel; enlarging is bilinear.
    pub fn fit(picture: &Picture, width: usize, height: usize) -> Self {
        let mut out = Self::black(width, height);
        if width == 0 || height == 0 {
            return out;
        }
        let scale =
            (width as f64 / picture.width as f64).min(height as f64 / picture.height as f64);
        let w = ((picture.width as f64 * scale).round() as usize).clamp(1, width);
        let h = ((picture.height as f64 * scale).round() as usize).clamp(1, height);
        let (left, top) = ((width - w) / 2, (height - h) / 2);
        for y in 0..h {
            for x in 0..w {
                let px = if scale < 1.0 {
                    box_average(picture, x, y, scale)
                } else {
                    bilinear(picture, x, y, scale)
                };
                out.data[(top + y) * width + left + x] = px;
            }
        }
        out
    }
}

// the mean of the source pixels a target pixel covers (at least one)
fn box_average(picture: &Picture, x: usize, y: usize, scale: f64) -> [f32; 3] {
    let span = |i: usize, len: usize| {
        let start = ((i as f64 / scale) as usize).min(len - 1);
        let end = (((i + 1) as f64 / scale).ceil() as usize).clamp(start + 1, len);
        start..end
    };
    let (xs, ys) = (span(x, picture.width), span(y, picture.height));
    let mut sum = [0u64; 3];
    for sy in ys.clone() {
        for sx in xs.clone() {
            for (s, c) in sum.iter_mut().zip(picture.get(sx, sy)) {
                *s += u64::from(c);
            }
        }
    }
    let n = (xs.len() * ys.len()) as f32;
    sum.map(|s| s as f32 / n)
}

fn bilinear(picture: &Picture, x: usize, y: usize, scale: f64) -> [f32; 3] {
    // the target pixel's center, in source pixel coordinates
    let sx = ((x as f64 + 0.5) / scale - 0.5).clamp(0.0, (picture.width - 1) as f64);
    let sy = ((y as f64 + 0.5) / scale - 0.5).clamp(0.0, (picture.height - 1) as f64);
    let (x0, y0) = (sx as usize, sy as usize);
    let (x1, y1) = (
        (x0 + 1).min(picture.width - 1),
        (y0 + 1).min(picture.height - 1),
    );
    let (fx, fy) = ((sx - x0 as f64) as f32, (sy - y0 as f64) as f32);
    let (a, b) = (picture.get(x0, y0), picture.get(x1, y0));
    let (c, d) = (picture.get(x0, y1), picture.get(x1, y1));
    std::array::from_fn(|i| {
        let top = f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * fx;
        let bottom = f32::from(c[i]) + (f32::from(d[i]) - f32::from(c[i])) * fx;
        top + (bottom - top) * fy
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: usize, height: usize, rgb: [u8; 3]) -> Picture {
        Picture {
            width,
            height,
            rgb: rgb.repeat(width * height),
        }
    }

    #[test]
    fn letterboxes_a_wide_picture() {
        let px = Pixels::fit(&solid(40, 10, [255, 255, 255]), 20, 20);
        // 40×10 into 20×20: scaled to 20×5, rows 7..12 lit
        let lit: Vec<usize> = (0..20).filter(|&y| px.get(10, y)[0] > 0.0).collect();
        assert_eq!(lit, (7..12).collect::<Vec<_>>());
        assert_eq!(px.get(0, 7), [255.0; 3]);
        assert_eq!(px.get(19, 11), [255.0; 3]);
    }

    #[test]
    fn pillarboxes_a_tall_picture() {
        let px = Pixels::fit(&solid(10, 40, [9, 9, 9]), 20, 20);
        let lit: Vec<usize> = (0..20).filter(|&x| px.get(x, 10)[0] > 0.0).collect();
        assert_eq!(lit, (7..12).collect::<Vec<_>>());
    }

    #[test]
    fn shrinking_averages() {
        // a 2×2 checkerboard of 0 and 200 shrunk to one pixel
        let pic = Picture {
            width: 2,
            height: 2,
            rgb: vec![0, 0, 0, 200, 200, 200, 200, 200, 200, 0, 0, 0],
        };
        assert_eq!(Pixels::fit(&pic, 1, 1).get(0, 0), [100.0; 3]);
    }

    #[test]
    fn enlarging_keeps_solid_colors_and_corners() {
        let px = Pixels::fit(&solid(3, 3, [10, 20, 30]), 9, 9);
        assert!(px.data.iter().all(|&p| p == [10.0, 20.0, 30.0]));
        let pic = Picture {
            width: 2,
            height: 1,
            rgb: vec![0, 0, 0, 255, 255, 255],
        };
        let px = Pixels::fit(&pic, 8, 4);
        assert_eq!(px.get(0, 1), [0.0; 3]);
        assert_eq!(px.get(7, 1), [255.0; 3]);
    }

    #[test]
    fn empty_targets_are_fine() {
        assert_eq!(Pixels::fit(&solid(4, 4, [1, 1, 1]), 0, 5).data.len(), 0);
        assert_eq!(
            Pixels::fit(&solid(1, 1000, [1, 1, 1]), 3, 2).get(1, 0),
            [1.0; 3]
        );
    }
}
