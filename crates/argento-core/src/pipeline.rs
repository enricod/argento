//! Runs a recipe on an image, stage by stage, keeping each stage's output so
//! that a change recomputes only from the stage it touches onwards.

use crate::image::{GrayImage, RgbImage};
use crate::ops::crop::{self, CropParams};
use crate::ops::film::{self, FilmParams, Stock};
use crate::ops::filter::{self, FilterParams};
use crate::ops::finishing::{self, FinishingParams};
use crate::ops::{structure, tone};
use crate::recipe::{GlobalParams, Recipe};

/// A stage's output with the parameters that produced it: those of the
/// stage and of every stage before it.
struct Cached<P, T> {
    params: P,
    output: T,
}

/// The output kept in `slot` if it was produced with `params`, otherwise a
/// new one from `compute`.
fn cached<P: PartialEq, T>(
    slot: &mut Option<Cached<P, T>>,
    params: P,
    compute: impl FnOnce() -> T,
) -> &T {
    if slot.as_ref().is_none_or(|c| c.params != params) {
        *slot = Some(Cached {
            output: compute(),
            params,
        });
    }
    &slot.as_ref().expect("filled above").output
}

/// How stage 1 turns colour into luminance: with the colour filter, or with
/// the spectral response of a film stock, which replaces the filter. Only
/// the parameters that stage 1 uses are compared, so that a film's grain
/// does not rerun it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spectrum {
    Filter(FilterParams),
    Film(Stock),
}

impl Spectrum {
    fn of(recipe: &Recipe) -> Self {
        match recipe.film {
            Some(film) => Spectrum::Film(film.stock),
            None => Spectrum::Filter(recipe.filter),
        }
    }
}

/// Everything stage 4 depends on.
type RenderKey = ((CropParams, Spectrum, GlobalParams), Option<FilmParams>);

pub struct Pipeline {
    source: RgbImage,
    /// Stage 0.
    cropped: Option<Cached<CropParams, RgbImage>>,
    /// Stage 1.
    filtered: Option<Cached<(CropParams, Spectrum), GrayImage>>,
    /// Stage 2.
    adjusted: Option<Cached<(CropParams, Spectrum, GlobalParams), GrayImage>>,
    /// Stage 4: film curve and grain.
    rendered: Option<Cached<RenderKey, GrayImage>>,
    /// Stages 5 and 6: toning (not built yet, so the grey becomes RGB as it
    /// is) and vignetting.
    finished: Option<Cached<(RenderKey, FinishingParams), RgbImage>>,
    /// How many times each stage has run, to test the cache.
    #[cfg(test)]
    runs: [usize; 5],
}

impl Pipeline {
    pub fn new(source: RgbImage) -> Self {
        Self {
            source,
            cropped: None,
            filtered: None,
            adjusted: None,
            rendered: None,
            finished: None,
            #[cfg(test)]
            runs: [0; 5],
        }
    }

    pub fn run(&mut self, recipe: &Recipe) -> RgbImage {
        let Self {
            source,
            cropped,
            filtered,
            adjusted,
            rendered,
            finished,
            ..
        } = self;
        #[cfg(test)]
        let runs = &mut self.runs;

        let cropped = cached(cropped, recipe.crop, || {
            #[cfg(test)]
            {
                runs[0] += 1;
            }
            crop::apply(source, &recipe.crop)
        });
        let spectrum = Spectrum::of(recipe);
        let filtered = cached(filtered, (recipe.crop, spectrum), || {
            #[cfg(test)]
            {
                runs[1] += 1;
            }
            match spectrum {
                Spectrum::Filter(params) => filter::apply(cropped, &params),
                Spectrum::Film(stock) => filter::mix(cropped, stock.spectrum()),
            }
        });
        let adjusted = cached(adjusted, (recipe.crop, spectrum, recipe.global), || {
            #[cfg(test)]
            {
                runs[2] += 1;
            }
            let toned = tone::apply(filtered, &recipe.global.tone);
            structure::apply(&toned, &recipe.global.structure)
        });
        let render_key = ((recipe.crop, spectrum, recipe.global), recipe.film);
        let rendered = cached(rendered, render_key, || {
            #[cfg(test)]
            {
                runs[3] += 1;
            }
            match recipe.film {
                None => adjusted.clone(),
                Some(film) => {
                    let curved = tone::apply(adjusted, &film.stock.curve());
                    film::grain(&curved, &film)
                }
            }
        });
        let finished = cached(finished, (render_key, recipe.finishing), || {
            #[cfg(test)]
            {
                runs[4] += 1;
            }
            // Toning (stage 5) is not built yet: the grey goes out unchanged.
            finishing::apply(&rendered.to_rgb(), &recipe.finishing)
        });
        finished.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::crop::CropParams;
    use crate::ops::filter::Filter;
    use crate::ops::structure::StructureParams;
    use crate::ops::tone::ToneParams;

    fn colours() -> RgbImage {
        RgbImage::from_linear(2, 1, vec![0.8, 0.1, 0.1, 0.1, 0.2, 0.8])
    }

    fn red() -> Recipe {
        Recipe {
            filter: FilterParams {
                filter: Filter::Red,
                strength: 1.0,
            },
            ..Recipe::default()
        }
    }

    fn brighter(mut recipe: Recipe) -> Recipe {
        recipe.global.tone.brightness = 0.5;
        recipe
    }

    fn with_film(mut recipe: Recipe, film: FilmParams) -> Recipe {
        recipe.film = Some(film);
        recipe
    }

    #[test]
    fn produces_the_adjusted_grey_in_all_three_channels() {
        let recipe = Recipe {
            global: GlobalParams {
                tone: ToneParams {
                    brightness: 0.3,
                    contrast: 0.2,
                },
                structure: StructureParams { amount: 0.5 },
            },
            ..red()
        };
        let out = Pipeline::new(colours()).run(&recipe);

        let grey = filter::apply(&colours(), &recipe.filter);
        let grey = tone::apply(&grey, &recipe.global.tone);
        let grey = structure::apply(&grey, &recipe.global.structure);
        assert_eq!((out.width(), out.height()), (2, 1));
        for (pixel, v) in out.data().chunks(3).zip(grey.data()) {
            assert_eq!(pixel, [*v, *v, *v]);
        }
    }

    #[test]
    fn reruns_nothing_when_the_recipe_has_not_changed() {
        let mut pipeline = Pipeline::new(colours());
        pipeline.run(&red());
        pipeline.run(&red());
        assert_eq!(pipeline.runs, [1, 1, 1, 1, 1]);
    }

    #[test]
    fn a_global_change_does_not_rerun_the_filter() {
        let mut pipeline = Pipeline::new(colours());
        let before = pipeline.run(&red());
        let after = pipeline.run(&brighter(red()));
        assert_eq!(pipeline.runs, [1, 1, 2, 2, 2]);
        assert_ne!(before, after);
    }

    #[test]
    fn a_filter_change_reruns_every_stage_after_it() {
        let mut pipeline = Pipeline::new(colours());
        let before = pipeline.run(&red());
        let after = pipeline.run(&Recipe::default());
        assert_eq!(pipeline.runs, [1, 2, 2, 2, 2]);
        assert_ne!(before, after);
    }

    #[test]
    fn a_film_replaces_the_filter_in_stage_one() {
        let mut pipeline = Pipeline::new(colours());
        let film = FilmParams {
            grain: 0.0,
            ..FilmParams::default()
        };
        let with = pipeline.run(&with_film(red(), film));
        let without = Pipeline::new(colours()).run(&Recipe {
            filter: FilterParams::default(),
            ..red()
        });
        // The film's spectrum is what counts: the filter in the recipe is
        // ignored while a film is chosen.
        let filter_free = Pipeline::new(colours()).run(&with_film(Recipe::default(), film));
        assert_eq!(with, filter_free);
        assert_ne!(with, without);
    }

    #[test]
    fn a_grain_change_reruns_only_the_last_stage() {
        let mut pipeline = Pipeline::new(colours());
        let film = FilmParams {
            grain: 0.2,
            ..FilmParams::default()
        };
        pipeline.run(&with_film(red(), film));
        let grainier = FilmParams { grain: 0.8, ..film };
        pipeline.run(&with_film(red(), grainier));
        assert_eq!(pipeline.runs, [1, 1, 1, 2, 2]);
    }

    #[test]
    fn a_film_stock_change_reruns_every_stage() {
        let mut pipeline = Pipeline::new(colours());
        let film = FilmParams {
            grain: 0.0,
            ..FilmParams::default()
        };
        pipeline.run(&with_film(red(), film));
        pipeline.run(&with_film(
            red(),
            FilmParams {
                stock: Stock::Orthochromatic,
                ..film
            },
        ));
        assert_eq!(pipeline.runs, [1, 2, 2, 2, 2]);
    }

    #[test]
    fn a_crop_change_reruns_every_stage_but_the_crop_is_taken_first() {
        let mut pipeline = Pipeline::new(colours());
        pipeline.run(&red());
        let cropped = Recipe {
            crop: CropParams {
                x: 0.0,
                y: 0.0,
                width: 0.5,
                height: 1.0,
            },
            ..red()
        };
        let out = pipeline.run(&cropped);
        assert_eq!(pipeline.runs, [2, 2, 2, 2, 2]);
        assert_eq!((out.width(), out.height()), (1, 1));
    }

    #[test]
    fn a_vignette_change_reruns_only_the_finishing_stage() {
        let mut pipeline = Pipeline::new(colours());
        pipeline.run(&red());
        let mut vignetted = red();
        vignetted.finishing.vignette.amount = -1.0;
        vignetted.finishing.vignette.midpoint = 0.0;
        let before = pipeline.run(&red());
        let after = pipeline.run(&vignetted);
        assert_eq!(pipeline.runs, [1, 1, 1, 1, 2]);
        assert_ne!(before, after);
    }
}
