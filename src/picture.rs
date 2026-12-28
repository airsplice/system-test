//! A picture as the probes see it, and reading colours from it.

/// BGRA, rows packed.
#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub bgra: Vec<u8>,
}

/// Red, green, blue and alpha.
pub type Rgba = [u8; 4];

impl Picture {
    /// The colour around a point given in a `canvas` sized picture: the
    /// mean of a 5 by 5 block, so one odd pixel decides nothing.
    pub fn at(&self, (x, y): (u32, u32), canvas: (u32, u32)) -> Option<Rgba> {
        if self.width == 0 || self.height == 0 || self.bgra.len() < self.width * self.height * 4 {
            return None;
        }
        let cx = (x as usize * self.width / canvas.0.max(1) as usize).min(self.width - 1);
        let cy = (y as usize * self.height / canvas.1.max(1) as usize).min(self.height - 1);
        let (mut sum, mut n) = ([0u32; 4], 0u32);
        for py in cy.saturating_sub(2)..=(cy + 2).min(self.height - 1) {
            for px in cx.saturating_sub(2)..=(cx + 2).min(self.width - 1) {
                let p = &self.bgra[(py * self.width + px) * 4..][..4];
                for (s, v) in sum.iter_mut().zip([p[2], p[1], p[0], p[3]]) {
                    *s += v as u32;
                }
                n += 1;
            }
        }
        Some(sum.map(|s| (s / n) as u8))
    }

    /// As [`Picture::at`], for a picture of a monitor a Display fills with
    /// a `canvas` sized picture: the Display keeps the picture's
    /// proportions, so on a monitor of another shape it is centred with
    /// black bars, and the point is looked for inside it.
    pub fn at_fitted(&self, (x, y): (u32, u32), canvas: (u32, u32)) -> Option<Rgba> {
        let (cw, ch) = (canvas.0.max(1) as usize, canvas.1.max(1) as usize);
        // The largest canvas-shaped area that fits, in whole pixels.
        let (w, h) = if self.width * ch <= self.height * cw { (self.width, self.width * ch / cw) } else { (self.height * cw / ch, self.height) };
        let px = (self.width - w) / 2 + x as usize * w / cw;
        let py = (self.height - h) / 2 + y as usize * h / ch;
        self.at((px as u32, py as u32), (self.width as u32, self.height as u32))
    }

    /// The colour in the middle.
    pub fn middle(&self) -> Option<Rgba> {
        self.at((1, 1), (2, 2))
    }

    /// Whether the five points of a dice face are all near `rgb`: the
    /// whole picture is that colour, as far as a few samples can say.
    pub fn is_all(&self, rgb: [u8; 3], tolerance: u8) -> Result<(), String> {
        for (x, y) in [(1, 1), (3, 1), (2, 2), (1, 3), (3, 3)] {
            let Some(c) = self.at((x, y), (4, 4)) else { return Err("no picture".into()) };
            if !near([c[0], c[1], c[2]], rgb, tolerance) {
                return Err(format!("{} at {x}/4, {y}/4, not {}", hex(c), hex([rgb[0], rgb[1], rgb[2], 255])));
            }
        }
        Ok(())
    }

    pub fn save_png(&self, path: &std::path::Path) -> anyhow::Result<()> {
        let mut rgba = Vec::with_capacity(self.width * self.height * 4);
        for p in self.bgra.as_chunks::<4>().0.iter().take(self.width * self.height) {
            rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), self.width as u32, self.height as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(&rgba)?;
        Ok(())
    }
}

pub fn near(a: [u8; 3], b: [u8; 3], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= tolerance)
}

pub fn hex(c: Rgba) -> String {
    format!("#{:02X}{:02X}{:02X} alpha {}", c[0], c[1], c[2], c[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, bgra: [u8; 4]) -> Picture {
        Picture { width: w, height: h, bgra: bgra.repeat(w * h) }
    }

    #[test]
    fn a_point_is_found_inside_a_picture_shown_with_bars() {
        // A 16 by 9 picture on a 16 by 10 monitor: bars of 10 rows above
        // and below, white inside.
        let (w, h) = (320usize, 200usize);
        let mut monitor = solid(w, h, [0, 0, 0, 255]);
        for y in 10..190 {
            for x in 0..w {
                monitor.bgra[(y * w + x) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        // Near the picture's top edge: stretched to the monitor it would
        // be read from the bar.
        assert_eq!(monitor.at_fitted((640, 12), (1280, 720)), Some([255, 255, 255, 255]));
        assert_eq!(monitor.at((640, 12), (1280, 720)).map(|c| c[0] < 255), Some(true));
        // A monitor of the picture's own shape is read as before.
        let same = solid(160, 90, [1, 2, 3, 255]);
        assert_eq!(same.at_fitted((640, 360), (1280, 720)), same.at((640, 360), (1280, 720)));
    }

    #[test]
    fn points_scale_from_the_canvas_to_the_picture() {
        let mut p = solid(64, 36, [0, 0, 0, 255]);
        // A red block in the bottom right quarter.
        for y in 18..36 {
            for x in 32..64 {
                p.bgra[(y * 64 + x) * 4 + 2] = 255;
            }
        }
        assert_eq!(p.at((1000, 600), (1280, 720)), Some([255, 0, 0, 255]));
        assert_eq!(p.at((100, 100), (1280, 720)), Some([0, 0, 0, 255]));
    }

    #[test]
    fn one_colour_all_over() {
        let p = solid(32, 18, [200, 100, 50, 255]);
        assert!(p.is_all([50, 100, 200], 4).is_ok());
        assert!(p.is_all([0, 0, 0], 4).is_err());
        assert!(Picture::default().is_all([0, 0, 0], 4).is_err());
    }
}
