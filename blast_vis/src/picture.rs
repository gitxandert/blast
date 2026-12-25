//! Decoding PNG and JPEG files into 8-bit RGB.

use std::{fmt, fs, io, path::Path};

use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

/// A decoded image: 8-bit RGB, row by row, with any alpha composited over
/// black.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// `width * height * 3` bytes.
    pub rgb: Vec<u8>,
}

/// Why a picture couldn't be loaded.
#[derive(Debug)]
pub enum PictureErr {
    Io(io::Error),
    Png(png::DecodingError),
    Jpeg(zune_jpeg::errors::DecodeErrors),
    /// Neither PNG nor JPEG (judged by the first bytes, not the name).
    Unsupported,
    /// The decoder gave fewer bytes than the image's size, or a size of 0.
    Malformed,
}

impl fmt::Display for PictureErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "can't read it: {e}"),
            Self::Png(e) => write!(f, "bad PNG: {e}"),
            Self::Jpeg(e) => write!(f, "bad JPEG: {e}"),
            Self::Unsupported => write!(f, "not a PNG or JPEG"),
            Self::Malformed => write!(f, "the image data is incomplete"),
        }
    }
}

impl std::error::Error for PictureErr {}

impl From<io::Error> for PictureErr {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<png::DecodingError> for PictureErr {
    fn from(e: png::DecodingError) -> Self {
        Self::Png(e)
    }
}

impl From<zune_jpeg::errors::DecodeErrors> for PictureErr {
    fn from(e: zune_jpeg::errors::DecodeErrors) -> Self {
        Self::Jpeg(e)
    }
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG_MAGIC: &[u8] = &[0xFF, 0xD8, 0xFF];

impl Picture {
    /// Reads and decodes a PNG or JPEG file.
    pub fn load(path: &Path) -> Result<Self, PictureErr> {
        Self::decode(&fs::read(path)?)
    }

    /// Decodes PNG or JPEG bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, PictureErr> {
        if bytes.starts_with(PNG_MAGIC) {
            decode_png(bytes)
        } else if bytes.starts_with(JPEG_MAGIC) {
            decode_jpeg(bytes)
        } else {
            Err(PictureErr::Unsupported)
        }
    }

    /// The picture with neither side longer than `most` pixels (at least 1),
    /// blocks of pixels averaged into one.
    pub fn shrunk(self, most: usize) -> Self {
        let by = self.width.max(self.height).div_ceil(most.max(1));
        if by <= 1 {
            return self;
        }
        let (width, height) = (self.width.div_ceil(by), self.height.div_ceil(by));
        let mut rgb = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            let ys = y * by..((y + 1) * by).min(self.height);
            for x in 0..width {
                let xs = x * by..((x + 1) * by).min(self.width);
                let n = (ys.len() * xs.len()) as u64;
                let mut sum = [0u64; 3];
                for sy in ys.clone() {
                    for sx in xs.clone() {
                        for (s, c) in sum.iter_mut().zip(self.get(sx, sy)) {
                            *s += u64::from(c);
                        }
                    }
                }
                rgb.extend(sum.map(|s| ((s + n / 2) / n) as u8));
            }
        }
        Self { width, height, rgb }
    }

    /// The RGB of the pixel at `x`, `y`.
    pub fn get(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }

    /// A picture from rows of 1 (gray), 2 (gray, alpha), 3 (RGB) or 4
    /// (RGBA) channels, `stride` bytes apart.
    fn from_channels(
        width: usize,
        height: usize,
        data: &[u8],
        channels: usize,
        stride: usize,
    ) -> Result<Self, PictureErr> {
        if width == 0 || height == 0 || !(1..=4).contains(&channels) || stride == 0 {
            return Err(PictureErr::Malformed);
        }
        let row_len = width * channels;
        let mut rgb = Vec::with_capacity(width * height * 3);
        for row in data.chunks(stride).take(height) {
            let row = row.get(..row_len).ok_or(PictureErr::Malformed)?;
            for px in row.chunks_exact(channels) {
                let (r, g, b, a) = match *px {
                    [v] => (v, v, v, 255),
                    [v, a] => (v, v, v, a),
                    [r, g, b] => (r, g, b, 255),
                    [r, g, b, a, ..] => (r, g, b, a),
                    [] => unreachable!("chunks_exact never yields an empty chunk"),
                };
                let over_black = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
                rgb.extend([over_black(r), over_black(g), over_black(b)]);
            }
        }
        if rgb.len() != width * height * 3 {
            return Err(PictureErr::Malformed);
        }
        Ok(Self { width, height, rgb })
    }
}

fn decode_png(bytes: &[u8]) -> Result<Picture, PictureErr> {
    let mut decoder = png::Decoder::new(io::Cursor::new(bytes));
    // palettes expanded, 16 bits cut to 8: what's left is gray or RGB,
    // either with or without alpha
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let size = reader.output_buffer_size().ok_or(PictureErr::Malformed)?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf)?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err(PictureErr::Malformed),
    };
    Picture::from_channels(
        info.width as usize,
        info.height as usize,
        &buf,
        channels,
        info.line_size,
    )
}

fn decode_jpeg(bytes: &[u8]) -> Result<Picture, PictureErr> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let data = decoder.decode()?;
    let info = decoder.info().ok_or(PictureErr::Malformed)?;
    let channels = decoder
        .output_colorspace()
        .map_or(3, |c| c.num_components());
    let width = usize::from(info.width);
    Picture::from_channels(
        width,
        usize::from(info.height),
        &data,
        channels,
        width * channels,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_png(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(data).expect("data");
        writer.finish().expect("finish");
        out
    }

    #[test]
    fn decodes_rgb_png() {
        let data = [255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30];
        let pic = Picture::decode(&encode_png(2, 2, png::ColorType::Rgb, &data)).expect("png");
        assert_eq!((pic.width, pic.height), (2, 2));
        assert_eq!(pic.rgb, data);
        assert_eq!(pic.get(1, 1), [10, 20, 30]);
    }

    #[test]
    fn composites_png_alpha_over_black() {
        let data = [200, 100, 50, 255, 200, 100, 50, 0];
        let pic = Picture::decode(&encode_png(2, 1, png::ColorType::Rgba, &data)).expect("png");
        assert_eq!(pic.get(0, 0), [200, 100, 50]);
        assert_eq!(pic.get(1, 0), [0, 0, 0]);
    }

    #[test]
    fn expands_gray_png() {
        let pic =
            Picture::decode(&encode_png(1, 1, png::ColorType::Grayscale, &[77])).expect("png");
        assert_eq!(pic.get(0, 0), [77, 77, 77]);
    }

    #[test]
    fn refuses_other_formats() {
        assert!(matches!(
            Picture::decode(b"GIF89a..."),
            Err(PictureErr::Unsupported)
        ));
        assert!(matches!(Picture::decode(&[]), Err(PictureErr::Unsupported)));
    }

    #[test]
    fn broken_files_are_errors_not_panics() {
        let mut png = encode_png(4, 4, png::ColorType::Rgb, &[9; 48]);
        png.truncate(png.len() / 2);
        assert!(Picture::decode(&png).is_err());
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
        assert!(Picture::decode(&jpeg).is_err());
    }

    #[test]
    fn every_sample_decodes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
        // skips when the fixture is missing (plans/README.md §1.4)
        if !root.is_dir() {
            return;
        }
        // every picture at any depth; other files (credits) are skipped
        let mut dirs = vec![root.clone()];
        let mut decoded = 0;
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(&dir).expect("samples").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if !["png", "jpg", "jpeg"].contains(&ext.to_ascii_lowercase().as_str()) {
                    continue;
                }
                let pic =
                    Picture::load(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                assert!(pic.width >= 200 && pic.height >= 200, "{}", path.display());
                decoded += 1;
            }
        }
        assert!(decoded > 0, "no samples under {}", root.display());
    }

    #[test]
    fn short_data_is_malformed() {
        assert!(matches!(
            Picture::from_channels(2, 2, &[0; 9], 3, 6),
            Err(PictureErr::Malformed)
        ));
    }

    // ---- shrunk (VISb) ----

    /// A picture whose pixel at `x`, `y` is `f(x, y)`.
    fn drawn(width: usize, height: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Picture {
        let rgb = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| f(x, y))
            .collect();
        Picture { width, height, rgb }
    }

    #[test]
    fn shrunk_leaves_small_pictures_alone() {
        let pic = drawn(4, 3, |x, y| [x as u8, y as u8, 200]);
        for most in [4, 5, 1000] {
            assert_eq!(pic.clone().shrunk(most), pic, "{most}");
        }
    }

    #[test]
    fn shrunk_averages_and_keeps_the_shape() {
        // 2 by 2 blocks, each around its own colour
        let block = |x: usize, y: usize| [40 * (x / 2) as u8 + 20, 60 * (y / 2) as u8 + 20, 90];
        let off = |x: usize, y: usize| if (x + y).is_multiple_of(2) { 4 } else { 0 };
        for (w, h) in [(8, 4), (4, 8), (8, 8)] {
            let pic = drawn(w, h, |x, y| block(x, y).map(|c| c + off(x, y)));
            let small = pic.shrunk(w.max(h) / 2);
            assert_eq!((small.width, small.height), (w / 2, h / 2));
            assert_eq!(small.rgb.len(), w / 2 * (h / 2) * 3);
            for y in 0..h / 2 {
                for x in 0..w / 2 {
                    let (got, want) = (small.get(x, y), block(2 * x, 2 * y));
                    for (g, w) in got.iter().zip(want) {
                        assert!(g.abs_diff(w + 2) <= 1, "{x} {y}: {got:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn shrunk_fits_sizes_that_do_not_divide() {
        for (w, h) in [(5, 5), (7, 3), (3, 7), (1000, 1), (1, 1000), (101, 100)] {
            for most in [1, 2, 3, 4, 64] {
                let small = drawn(w, h, |_, _| [10, 100, 250]).shrunk(most);
                let (sw, sh) = (small.width, small.height);
                let what = format!("{w} by {h} to {most}: {sw} by {sh}");
                assert!((1..=most.min(w)).contains(&sw), "{what}");
                assert!((1..=most.min(h)).contains(&sh), "{what}");
                assert_eq!(small.rgb.len(), sw * sh * 3, "{what}");
                // one colour stays that colour, to the last row and column
                for px in small.rgb.chunks(3) {
                    let near = px
                        .iter()
                        .zip([10, 100, 250])
                        .all(|(a, b)| a.abs_diff(b) <= 1);
                    assert!(near, "{what}: {px:?}");
                }
            }
        }
    }
}
