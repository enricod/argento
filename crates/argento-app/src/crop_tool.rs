//! The crop tool: a rectangle drawn over the whole frame. It moves when
//! dragged inside, and each corner resizes it. A proportion can be fixed, in
//! which case resizing keeps it.
//!
//! The rectangle is kept as fractions of the frame, so it is the same on the
//! preview and in the export whatever the size of the window.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use argento_core::ops::crop::CropParams;
use gtk::cairo;

/// A press this close, in pixels, to a corner grabs that corner.
const GRAB: f64 = 16.0;
/// Side of the corner handles drawn on the rectangle.
const HANDLE: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Proportion {
    Free,
    Original,
    Square,
    Portrait,
    Landscape,
    Widescreen,
}

impl Proportion {
    const ALL: [Proportion; 6] = [
        Proportion::Free,
        Proportion::Original,
        Proportion::Square,
        Proportion::Portrait,
        Proportion::Landscape,
        Proportion::Widescreen,
    ];

    fn label(self) -> &'static str {
        match self {
            Proportion::Free => "Free",
            Proportion::Original => "Original",
            Proportion::Square => "1:1",
            Proportion::Portrait => "4:5",
            Proportion::Landscape => "3:2",
            Proportion::Widescreen => "16:9",
        }
    }

    /// Width over height, or `None` when free. `frame` is the frame's own.
    fn ratio(self, frame: f32) -> Option<f32> {
        match self {
            Proportion::Free => None,
            Proportion::Original => Some(frame),
            Proportion::Square => Some(1.0),
            Proportion::Portrait => Some(0.8),
            Proportion::Landscape => Some(1.5),
            Proportion::Widescreen => Some(16.0 / 9.0),
        }
    }
}

/// Where the frame is drawn in the widget, in pixels.
#[derive(Clone, Copy)]
struct Shown {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Shown {
    /// The frame's share of the widget, or `None` without a frame yet.
    fn of(width: f64, height: f64, picture: &gtk::Picture) -> Option<(Shown, f32)> {
        let paintable = picture.paintable()?;
        let (iw, ih) = (
            f64::from(paintable.intrinsic_width()),
            f64::from(paintable.intrinsic_height()),
        );
        if iw <= 0.0 || ih <= 0.0 || width <= 0.0 || height <= 0.0 {
            return None;
        }
        // The picture fits the widget, centred, as `ContentFit::Contain` lays it out.
        let scale = (width / iw).min(height / ih);
        let (w, h) = (iw * scale, ih * scale);
        let shown = Shown {
            x: (width - w) / 2.0,
            y: (height - h) / 2.0,
            w,
            h,
        };
        Some((shown, (iw / ih) as f32))
    }

    fn to_fraction(self, px: f64, py: f64) -> (f32, f32) {
        (
            ((px - self.x) / self.w) as f32,
            ((py - self.y) / self.h) as f32,
        )
    }

    fn to_pixels(self, fx: f32, fy: f32) -> (f64, f64) {
        (
            self.x + f64::from(fx) * self.w,
            self.y + f64::from(fy) * self.h,
        )
    }
}

/// What a press started: moving the rectangle, or dragging a corner.
#[derive(Clone, Copy)]
enum Drag {
    Move {
        start: CropParams,
        from: (f64, f64),
    },
    Corner {
        /// The corner opposite the one dragged: it stays put.
        anchor: (f32, f32),
        /// Which way the dragged corner lies from the anchor, each -1 or 1.
        dir: (f32, f32),
        from: (f64, f64),
    },
}

struct State {
    active: bool,
    crop: CropParams,
    proportion: Proportion,
    drag: Option<Drag>,
}

#[derive(Clone)]
pub struct CropTool {
    area: gtk::DrawingArea,
    bar: gtk::Box,
    picture: gtk::Picture,
    state: Rc<RefCell<State>>,
}

impl CropTool {
    /// `picture` shows the whole frame while cropping. `done` gets the
    /// chosen rectangle; `cancel` is called when the user gives up.
    pub fn new(
        picture: &gtk::Picture,
        done: impl Fn(CropParams) + 'static,
        cancel: impl Fn() + 'static,
    ) -> Self {
        let state = Rc::new(RefCell::new(State {
            active: false,
            crop: CropParams::default(),
            proportion: Proportion::Free,
            drag: None,
        }));

        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .visible(false)
            .build();
        {
            let (state, picture) = (state.clone(), picture.clone());
            area.set_draw_func(move |_, cr, width, height| {
                let state = state.borrow();
                if !state.active {
                    return;
                }
                let Some((shown, _)) = Shown::of(f64::from(width), f64::from(height), &picture)
                else {
                    return;
                };
                paint(cr, shown, state.crop, f64::from(width), f64::from(height));
            });
        }

        let drag = gtk::GestureDrag::new();
        {
            let (state, picture) = (state.clone(), picture.clone());
            drag.connect_drag_begin(move |gesture, x, y| {
                let Some(widget) = gesture.widget() else {
                    return;
                };
                let Some((shown, _)) = Shown::of(
                    f64::from(widget.width()),
                    f64::from(widget.height()),
                    &picture,
                ) else {
                    return;
                };
                let mut state = state.borrow_mut();
                state.drag = grab(shown, state.crop, x, y);
            });
        }
        {
            let (state, picture) = (state.clone(), picture.clone());
            drag.connect_drag_update(move |gesture, dx, dy| {
                let Some(widget) = gesture.widget() else {
                    return;
                };
                let Some((shown, frame)) = Shown::of(
                    f64::from(widget.width()),
                    f64::from(widget.height()),
                    &picture,
                ) else {
                    return;
                };
                let mut state = state.borrow_mut();
                let Some(drag) = state.drag else {
                    return;
                };
                let proportion = state.proportion.ratio(frame).map(|r| frame / r);
                state.crop = match drag {
                    Drag::Move { start, from } => {
                        let (fx, fy) = shown.to_fraction(from.0 + dx, from.1 + dy);
                        let (sx, sy) = shown.to_fraction(from.0, from.1);
                        CropParams {
                            x: (start.x + fx - sx).clamp(0.0, 1.0 - start.width),
                            y: (start.y + fy - sy).clamp(0.0, 1.0 - start.height),
                            ..start
                        }
                    }
                    Drag::Corner { anchor, dir, from } => {
                        let (px, py) = shown.to_fraction(from.0 + dx, from.1 + dy);
                        resize(anchor, dir, (px, py), proportion)
                    }
                };
                widget.queue_draw();
            });
        }
        {
            let state = state.clone();
            drag.connect_drag_end(move |_, _, _| state.borrow_mut().drag = None);
        }
        area.add_controller(drag);

        // The bar below the photo: proportions, then the actions.
        let labels: Vec<&str> = Proportion::ALL.iter().map(|p| p.label()).collect();
        let proportion = gtk::DropDown::from_strings(&labels);
        let reset = gtk::Button::with_label("Reset");
        let cancel_button = gtk::Button::with_label("Cancel");
        let done_button = gtk::Button::with_label("Done");
        done_button.add_css_class("suggested-action");
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bar.add_css_class("osd");
        bar.set_margin_bottom(16);
        bar.set_halign(gtk::Align::Center);
        bar.set_valign(gtk::Align::End);
        bar.set_visible(false);
        for widget in [
            proportion.upcast_ref::<gtk::Widget>(),
            reset.upcast_ref(),
            cancel_button.upcast_ref(),
            done_button.upcast_ref(),
        ] {
            bar.append(widget);
        }

        let tool = CropTool {
            area,
            bar,
            picture: picture.clone(),
            state: state.clone(),
        };

        {
            let tool = tool.clone();
            proportion.connect_selected_notify(move |dropdown| {
                let chosen = Proportion::ALL[dropdown.selected() as usize];
                tool.set_proportion(chosen);
            });
        }
        {
            let tool = tool.clone();
            reset.connect_clicked(move |_| {
                let mut state = tool.state.borrow_mut();
                state.crop = CropParams::default();
                drop(state);
                tool.area.queue_draw();
            });
        }
        {
            let tool = tool.clone();
            cancel_button.connect_clicked(move |_| {
                tool.end();
                cancel();
            });
        }
        {
            let tool = tool.clone();
            done_button.connect_clicked(move |_| {
                let crop = tool.state.borrow().crop;
                tool.end();
                done(crop);
            });
        }
        tool
    }

    /// The drawing area, to be laid over the photo.
    pub fn area(&self) -> &gtk::DrawingArea {
        &self.area
    }

    /// The bar with the proportions and the actions, to be laid over the photo.
    pub fn bar(&self) -> &gtk::Box {
        &self.bar
    }

    /// Starts cropping from `crop`.
    pub fn begin(&self, crop: CropParams) {
        {
            let mut state = self.state.borrow_mut();
            state.active = true;
            state.crop = crop;
            state.drag = None;
        }
        self.area.set_visible(true);
        self.area.set_can_target(true);
        self.bar.set_visible(true);
        self.area.queue_draw();
    }

    fn end(&self) {
        self.state.borrow_mut().active = false;
        self.area.set_visible(false);
        self.area.set_can_target(false);
        self.bar.set_visible(false);
    }

    /// Fixes the proportion, keeping the rectangle's centre and shrinking it to fit.
    fn set_proportion(&self, proportion: Proportion) {
        let frame = self.frame_ratio();
        let mut state = self.state.borrow_mut();
        state.proportion = proportion;
        let Some(k) = proportion.ratio(frame).map(|r| frame / r) else {
            return;
        };
        let crop = state.crop;
        let w = crop.width.min(crop.height / k);
        let h = w * k;
        let (cx, cy) = (crop.x + crop.width / 2.0, crop.y + crop.height / 2.0);
        state.crop = CropParams {
            x: (cx - w / 2.0).clamp(0.0, 1.0 - w),
            y: (cy - h / 2.0).clamp(0.0, 1.0 - h),
            width: w,
            height: h,
        };
        drop(state);
        self.area.queue_draw();
    }

    /// The frame's width over its height, from the picture shown.
    fn frame_ratio(&self) -> f32 {
        self.picture
            .paintable()
            .map(|p| p.intrinsic_width() as f32 / p.intrinsic_height().max(1) as f32)
            .unwrap_or(1.0)
    }
}

/// The corner or the body of `crop` that a press at (x, y) grabs, if any.
fn grab(shown: Shown, crop: CropParams, x: f64, y: f64) -> Option<Drag> {
    let (x0, y0) = shown.to_pixels(crop.x, crop.y);
    let (x1, y1) = shown.to_pixels(crop.x + crop.width, crop.y + crop.height);
    let corners = [
        (
            (x0, y0),
            (crop.x, crop.y),
            (crop.x + crop.width, crop.y + crop.height),
        ),
        (
            (x1, y0),
            (crop.x + crop.width, crop.y),
            (crop.x, crop.y + crop.height),
        ),
        (
            (x0, y1),
            (crop.x, crop.y + crop.height),
            (crop.x + crop.width, crop.y),
        ),
        (
            (x1, y1),
            (crop.x + crop.width, crop.y + crop.height),
            (crop.x, crop.y),
        ),
    ];
    for ((cx, cy), (fx, fy), (ax, ay)) in corners {
        if (x - cx).abs() <= GRAB && (y - cy).abs() <= GRAB {
            let dir = (
                if fx > ax { 1.0 } else { -1.0 },
                if fy > ay { 1.0 } else { -1.0 },
            );
            return Some(Drag::Corner {
                anchor: (ax, ay),
                dir,
                from: (x, y),
            });
        }
    }
    let inside = (x0..=x1).contains(&x) && (y0..=y1).contains(&y);
    inside.then_some(Drag::Move {
        start: crop,
        from: (x, y),
    })
}

/// The rectangle from the fixed `anchor` to the pointer, on the side `dir`
/// names, kept inside the frame and, when a proportion is set, in it. `k` is
/// the height per unit of width that keeps the proportion.
fn resize(anchor: (f32, f32), dir: (f32, f32), pointer: (f32, f32), k: Option<f32>) -> CropParams {
    const MIN: f32 = 0.001;
    let avail_w = if dir.0 > 0.0 {
        1.0 - anchor.0
    } else {
        anchor.0
    };
    let avail_h = if dir.1 > 0.0 {
        1.0 - anchor.1
    } else {
        anchor.1
    };
    let mut w = ((pointer.0 - anchor.0) * dir.0).max(MIN).min(avail_w);
    let mut h = ((pointer.1 - anchor.1) * dir.1).max(MIN).min(avail_h);
    if let Some(k) = k {
        w = w.min(avail_h / k);
        h = w * k;
    }
    CropParams {
        x: if dir.0 > 0.0 { anchor.0 } else { anchor.0 - w },
        y: if dir.1 > 0.0 { anchor.1 } else { anchor.1 - h },
        width: w,
        height: h,
    }
}

/// The shade around the rectangle, its thirds and its handles.
fn paint(cr: &cairo::Context, shown: Shown, crop: CropParams, width: f64, height: f64) {
    let (x0, y0) = shown.to_pixels(crop.x, crop.y);
    let (x1, y1) = shown.to_pixels(crop.x + crop.width, crop.y + crop.height);

    cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
    cr.rectangle(0.0, 0.0, width, y0);
    cr.rectangle(0.0, y1, width, height - y1);
    cr.rectangle(0.0, y0, x0, y1 - y0);
    cr.rectangle(x1, y0, width - x1, y1 - y0);
    let _ = cr.fill();

    cr.set_line_width(1.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
    for i in 1..3 {
        let x = (x0 + (x1 - x0) * f64::from(i) / 3.0).round() + 0.5;
        let y = (y0 + (y1 - y0) * f64::from(i) / 3.0).round() + 0.5;
        cr.move_to(x, y0);
        cr.line_to(x, y1);
        cr.move_to(x0, y);
        cr.line_to(x1, y);
    }
    let _ = cr.stroke();

    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
    cr.set_line_width(1.5);
    cr.rectangle(x0, y0, x1 - x0, y1 - y0);
    let _ = cr.stroke();

    for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        cr.rectangle(x - HANDLE / 2.0, y - HANDLE / 2.0, HANDLE, HANDLE);
    }
    let _ = cr.fill();
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.5; // 3:2 photo

    #[test]
    fn a_free_corner_resizes_within_the_frame() {
        // Anchor at the top-left, pointer dragged to the right and down.
        let r = resize((0.2, 0.2), (1.0, 1.0), (0.6, 0.5), None);
        assert_eq!((r.x, r.y), (0.2, 0.2));
        assert!((r.width - 0.4).abs() < 1e-6);
        assert!((r.height - 0.3).abs() < 1e-6);
    }

    #[test]
    fn a_corner_cannot_leave_the_frame() {
        let r = resize((0.2, 0.2), (1.0, 1.0), (1.5, 1.5), None);
        assert!((r.x + r.width - 1.0).abs() < 1e-6);
        assert!((r.y + r.height - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_fixed_proportion_holds_while_resizing() {
        // Square in a 3:2 frame: height per unit width is FRAME / 1.0.
        let k = FRAME / 1.0;
        let r = resize((0.1, 0.1), (1.0, 1.0), (0.3, 0.2), Some(k));
        // Pixels: width * frame width over height * frame height must be 1:1.
        let (pw, ph) = (r.width * FRAME, r.height);
        assert!((pw - ph).abs() < 1e-5, "{pw} vs {ph}");
    }

    #[test]
    fn a_press_near_a_corner_grabs_the_corner_and_inside_grabs_the_body() {
        let shown = Shown {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
        };
        let crop = CropParams {
            x: 0.25,
            y: 0.25,
            width: 0.5,
            height: 0.5,
        };
        assert!(matches!(
            grab(shown, crop, 25.0, 26.0),
            Some(Drag::Corner { .. })
        ));
        assert!(matches!(
            grab(shown, crop, 50.0, 50.0),
            Some(Drag::Move { .. })
        ));
        assert!(grab(shown, crop, 5.0, 5.0).is_none());
    }
}
