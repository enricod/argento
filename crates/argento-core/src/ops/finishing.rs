//! Stage 6, finishing: vignetting, which darkens or lightens the edges of the
//! frame around a centre the user chooses.
//!
//! Distance from the centre is measured in two shapes and mixed by roundness:
//! one follows the frame (an ellipse that reaches the edges' midpoints at 1),
//! the other is a circle. Each is scaled so that the farthest corner is 1, and
//! the effect is applied to linear light, as every other stage.

use serde::{Deserialize, Serialize};

use crate::image::RgbImage;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FinishingParams {
    pub vignette: VignetteParams,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VignetteParams {
    /// From -1 (edges darkened to black) to 1 (edges brightened). 0 is none.
    pub amount: f32,
    /// Where the effect starts, from 0 (from the centre) to 1 (corners only).
    pub midpoint: f32,
    /// From -1 (follows the shape of the frame) to 1 (circular).
    pub roundness: f32,
    /// From 0 (a hard edge) to 1 (a long, soft falloff).
    pub feather: f32,
    /// The centre, as fractions of the width and of the height; (0.5, 0.5)
    /// is the middle of the frame.
    pub centre_x: f32,
    pub centre_y: f32,
}

impl Default for VignetteParams {
    fn default() -> Self {
        Self {
            amount: 0.0,
            midpoint: 0.5,
            roundness: 0.0,
            feather: 0.5,
            centre_x: 0.5,
            centre_y: 0.5,
        }
    }
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn apply(image: &RgbImage, params: &FinishingParams) -> RgbImage {
    let v = params.vignette;
    if v.amount == 0.0 {
        return image.clone();
    }
    let (w, h) = (image.width() as f32, image.height() as f32);
    let (cx, cy) = (
        v.centre_x.clamp(0.0, 1.0) * w,
        v.centre_y.clamp(0.0, 1.0) * h,
    );
    let frame = |x: f32, y: f32| ((x - cx) / w).hypot((y - cy) / h);
    let circle = |x: f32, y: f32| (x - cx).hypot(y - cy);
    let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)];
    let frame_max = corners
        .iter()
        .map(|&(x, y)| frame(x, y))
        .fold(0.0, f32::max);
    let circle_max = corners
        .iter()
        .map(|&(x, y)| circle(x, y))
        .fold(0.0, f32::max);

    let mix = (v.roundness.clamp(-1.0, 1.0) + 1.0) / 2.0;
    let start = v.midpoint.clamp(0.0, 1.0);
    let width = ((1.0 - start) * v.feather.clamp(0.0, 1.0)).max(0.01);
    let amount = v.amount.clamp(-1.0, 1.0);

    let mut data = image.data().to_vec();
    for (i, pixel) in data.chunks_mut(3).enumerate() {
        let x = (i as u32 % image.width()) as f32 + 0.5;
        let y = (i as u32 / image.width()) as f32 + 0.5;
        let distance = (1.0 - mix) * frame(x, y) / frame_max.max(f32::EPSILON)
            + mix * circle(x, y) / circle_max.max(f32::EPSILON);
        let gain = 1.0 + amount * smoothstep((distance - start) / width);
        for channel in pixel {
            *channel *= gain;
        }
    }
    RgbImage::from_linear(image.width(), image.height(), data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white(w: u32, h: u32) -> RgbImage {
        RgbImage::from_linear(w, h, vec![1.0; (w * h * 3) as usize])
    }

    fn with(amount: f32, midpoint: f32) -> FinishingParams {
        FinishingParams {
            vignette: VignetteParams {
                amount,
                midpoint,
                ..VignetteParams::default()
            },
        }
    }

    /// The red channel of the pixel at (x, y).
    fn at(img: &RgbImage, x: u32, y: u32) -> f32 {
        img.data()[(y * img.width() + x) as usize * 3]
    }

    #[test]
    fn zero_amount_changes_nothing() {
        let img = white(5, 5);
        assert_eq!(apply(&img, &with(0.0, 0.0)).data(), img.data());
    }

    #[test]
    fn negative_amount_darkens_the_corners_and_not_the_centre() {
        // A soft falloff, so that the edges are darker than the centre but
        // lighter than the corners.
        let mut params = with(-0.5, 0.0);
        params.vignette.feather = 1.0;
        let out = apply(&white(5, 5), &params);
        let (centre, edge, corner) = (at(&out, 2, 2), at(&out, 2, 0), at(&out, 0, 0));
        assert_eq!(centre, 1.0);
        assert!(
            edge < centre,
            "edge {edge} should be darker than the centre"
        );
        assert!(
            corner < edge,
            "corner {corner} should be darker than the edge"
        );
        assert!(corner > 0.0, "a -0.5 vignette never reaches black");
    }

    #[test]
    fn positive_amount_brightens_the_edges() {
        let out = apply(&white(5, 5), &with(0.5, 0.0));
        assert!(at(&out, 0, 0) > 1.0);
        assert_eq!(at(&out, 2, 2), 1.0);
    }

    #[test]
    fn midpoint_keeps_the_inner_frame_untouched() {
        // Starting at 0.9, nothing inside 90% of the way to the corners changes.
        let out = apply(&white(9, 9), &with(-1.0, 0.9));
        assert_eq!(at(&out, 4, 4), 1.0);
        assert_eq!(at(&out, 4, 0), 1.0);
    }

    #[test]
    fn the_centre_follows_the_setting() {
        let mut params = with(-1.0, 0.0);
        params.vignette.centre_x = 0.0;
        params.vignette.centre_y = 0.0;
        let out = apply(&white(5, 5), &params);
        // The top-left corner is now next to the centre: barely touched. The
        // far corner is the one that goes dark.
        assert!(at(&out, 0, 0) > 0.85, "got {}", at(&out, 0, 0));
        assert!(at(&out, 4, 4) < 0.1, "got {}", at(&out, 4, 4));
    }
}
