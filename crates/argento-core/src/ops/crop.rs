//! Stage 0, crop: cuts the source to a rectangle. It runs before every other
//! stage, and the rectangle is given as fractions of the source, so the
//! preview proxy and the full-resolution export are cropped alike.

use serde::{Deserialize, Serialize};

use crate::image::RgbImage;

/// The kept rectangle, as fractions of the source's width and height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CropParams {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Default for CropParams {
    /// The whole source.
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        }
    }
}

impl CropParams {
    /// Keeps the rectangle inside the source and at least a pixel wide.
    pub fn clamped(self) -> Self {
        let x = self.x.clamp(0.0, 0.999);
        let y = self.y.clamp(0.0, 0.999);
        Self {
            x,
            y,
            width: self.width.clamp(0.001, 1.0 - x),
            height: self.height.clamp(0.001, 1.0 - y),
        }
    }
}

pub fn apply(source: &RgbImage, crop: &CropParams) -> RgbImage {
    let (w, h) = (source.width(), source.height());
    let crop = crop.clamped();
    let x0 = ((crop.x * w as f32).round() as u32).min(w - 1);
    let x1 = (((crop.x + crop.width) * w as f32).round() as u32).clamp(x0 + 1, w);
    let y0 = ((crop.y * h as f32).round() as u32).min(h - 1);
    let y1 = (((crop.y + crop.height) * h as f32).round() as u32).clamp(y0 + 1, h);
    if (x0, y0, x1, y1) == (0, 0, w, h) {
        return source.clone();
    }

    let (cw, ch) = (x1 - x0, y1 - y0);
    let row = cw as usize * 3;
    let data = source.data();
    let mut out = Vec::with_capacity(row * ch as usize);
    for y in y0..y1 {
        let start = (y as usize * w as usize + x0 as usize) * 3;
        out.extend_from_slice(&data[start..start + row]);
    }
    RgbImage::from_linear(cw, ch, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4x2 image whose red channel is the pixel's index.
    fn numbered() -> RgbImage {
        let data = (0..8).flat_map(|i| [i as f32, 0.0, 0.0]).collect();
        RgbImage::from_linear(4, 2, data)
    }

    fn reds(img: &RgbImage) -> Vec<f32> {
        img.data().chunks(3).map(|p| p[0]).collect()
    }

    #[test]
    fn the_whole_source_is_kept_as_it_is() {
        let img = numbered();
        let out = apply(&img, &CropParams::default());
        assert_eq!((out.width(), out.height()), (4, 2));
        assert_eq!(out.data(), img.data());
    }

    #[test]
    fn a_rectangle_keeps_its_pixels() {
        // Right half of the bottom row only: pixels 6 and 7.
        let crop = CropParams {
            x: 0.5,
            y: 0.5,
            width: 0.5,
            height: 0.5,
        };
        let out = apply(&numbered(), &crop);
        assert_eq!((out.width(), out.height()), (2, 1));
        assert_eq!(reds(&out), [6.0, 7.0]);
    }

    #[test]
    fn out_of_range_crops_are_clamped() {
        let crop = CropParams {
            x: 0.75,
            y: 0.0,
            width: 5.0,
            height: 0.0,
        }
        .clamped();
        assert_eq!(crop.width, 0.25);
        assert!(crop.height > 0.0);
        let out = apply(
            &numbered(),
            &CropParams {
                x: 0.75,
                y: 0.0,
                width: 5.0,
                height: 1.0,
            },
        );
        assert_eq!((out.width(), out.height()), (1, 2));
        assert_eq!(reds(&out), [3.0, 7.0]);
    }
}
