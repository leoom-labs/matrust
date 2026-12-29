use super::*;
use std::cell::Cell;

const SIZE: egui::Vec2 = egui::vec2(600., 400.);

/// One plot of the line y = x over 0..100, driven like a user would.
struct Bench {
    ctx: egui::Context,
    time: f64,
    x_label: &'static str,
}
struct Seen {
    pointer: Option<f64>,
    x: std::ops::RangeInclusive<f64>,
    plot: egui::Rect,
    reset: Option<egui::Rect>,
    /// Where vertical lines run from the top of the plot to its bottom.
    uprights: Vec<f32>,
}
impl Bench {
    fn new() -> Self {
        let mut bench = Self {
            ctx: egui::Context::default(),
            time: 0.,
            x_label: "Samples",
        };
        bench.frame(vec![]);
        bench
    }
    fn frame(&mut self, events: Vec<egui::Event>) -> Seen {
        self.time += 0.05;
        let x: Vec<f64> = (0..=100).map(f64::from).collect();
        let bounds = Cell::new(None);
        let mut pointer = None;
        let label = self.x_label;
        let output = crate::headless::run(
            &self.ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| {
                let chart = Chart {
                    id: "bench",
                    view: "",
                    height: 300.,
                    x_label: label,
                    y_label: "Amplitude",
                    x_range: [0., 100.],
                    y_axis: YAxis::Data,
                };
                pointer = show(
                    ui,
                    &chart,
                    |plot| plot,
                    |plot_ui| {
                        let color = egui::Color32::WHITE;
                        let name = "line";
                        curves(
                            plot_ui,
                            &[Series {
                                name,
                                color,
                                x: &x,
                                y: &x,
                            }],
                        );
                        bounds.set(Some((plot_ui.plot_bounds(), plot_ui.response().rect)));
                    },
                );
            },
        );
        let (bounds, plot) = bounds.get().unwrap();
        let reset = output.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Reset view" => {
                Some(t.galley.rect.translate(t.pos.to_vec2()))
            }
            _ => None,
        });
        let uprights = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::LineSegment { points: [a, b], .. }
                    if a.x == b.x && (a.y - b.y).abs() >= plot.height() - 1. =>
                {
                    Some(a.x)
                }
                _ => None,
            })
            .collect();
        Seen {
            pointer,
            x: bounds.range_x(),
            plot,
            reset,
            uprights,
        }
    }
    fn go(&mut self, to: egui::Pos2) -> Seen {
        self.frame(vec![egui::Event::PointerMoved(to)])
    }
    fn button(&mut self, pos: egui::Pos2, pressed: bool) -> Seen {
        self.frame(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }])
    }
    fn drag(&mut self, from: egui::Pos2, by: egui::Vec2) -> Seen {
        self.go(from);
        self.button(from, true);
        self.go(from + by / 2.);
        self.go(from + by);
        self.button(from + by, false);
        self.frame(vec![])
    }
}
fn whole(seen: &Seen) -> bool {
    *seen.x.start() > -10. && *seen.x.start() <= 0. && *seen.x.end() >= 100. && *seen.x.end() < 110.
}

#[test]
fn a_drag_and_ctrl_wheel_change_the_view_and_reset_brings_it_back() {
    let mut bench = Bench::new();
    let start = bench.frame(vec![]);
    assert!(whole(&start) && start.reset.is_none(), "{:?}", start.x);
    let centre = start.plot.center();

    // A drag to the left moves the plot and keeps the scale.
    let moved = bench.drag(centre, egui::vec2(-100., 0.));
    let width = |s: &Seen| s.x.end() - s.x.start();
    assert!(moved.x.start() > &10., "{:?}", moved.x);
    assert!((width(&moved) - width(&start)).abs() < 1e-6);
    assert_eq!(moved.plot, start.plot, "the plot keeps its place");
    let button = bench.frame(vec![]).reset.expect("Reset view").center();
    bench.go(button);
    bench.button(button, true);
    bench.button(button, false);
    bench.frame(vec![]);
    let back = bench.frame(vec![]);
    assert_eq!(back.x, start.x);
    assert!(back.reset.is_none());

    // Ctrl and the wheel zoom at the pointer; a double click resets.
    bench.go(centre);
    bench.frame(vec![egui::Event::Zoom(2.)]);
    let zoomed = bench.frame(vec![]);
    assert!(width(&zoomed) < 0.6 * width(&start), "{:?}", zoomed.x);
    assert!(zoomed.reset.is_some());
    bench.time += 1.; // or the click above makes it a triple click
    for pressed in [true, false, true, false] {
        bench.button(centre, pressed);
    }
    bench.frame(vec![]);
    assert_eq!(bench.frame(vec![]).x, start.x);

    // The wheel alone scrolls the page, not the plot.
    bench.frame(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0., 3.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert_eq!(bench.frame(vec![]).x, start.x);
}

#[test]
fn other_axes_start_with_the_whole_view() {
    let mut bench = Bench::new();
    let start = bench.frame(vec![]);
    let moved = bench.drag(start.plot.center(), egui::vec2(-100., 0.));
    assert!(!whole(&moved));
    bench.x_label = "Time (s)";
    bench.frame(vec![]);
    let other = bench.frame(vec![]);
    assert!(whole(&other) && other.reset.is_none(), "{:?}", other.x);
}

#[test]
fn the_pointer_is_read_inside_the_plot_only() {
    let mut bench = Bench::new();
    let plot = bench.frame(vec![]).plot;
    let inside = bench.go(plot.center()).pointer.expect("inside");
    assert!((inside - 50.).abs() < 1., "{inside}");
    for outside in [
        egui::pos2(plot.right() + 40., plot.center().y),
        egui::pos2(plot.center().x, plot.bottom() + 60.),
        egui::pos2(plot.left() - 20., plot.center().y),
    ] {
        assert_eq!(bench.go(outside).pointer, None, "{outside:?}");
    }
    bench.go(plot.center());
    let gone = bench.frame(vec![egui::Event::PointerGone]);
    assert_eq!(gone.pointer, None);
}

/// The line jumped to a point of the curve, the readout stayed at the pointer.
#[test]
fn the_crosshair_stands_where_the_readout_is_taken() {
    let mut bench = Bench::new();
    let seen = bench.frame(vec![]);
    // On the curve, half way between its points at 40 and 41.
    let along = |from: f32, to: f32| egui::lerp(from..=to, 0.405);
    let span = seen.x.end() - seen.x.start();
    let left = seen.plot.left() + (-seen.x.start() / span) as f32 * seen.plot.width();
    let right = left + (100. / span) as f32 * seen.plot.width();
    let at = |x: f32| {
        let up = (x - seen.plot.left()) / seen.plot.width();
        egui::pos2(x, seen.plot.bottom() - up * seen.plot.height())
    };
    let pointer = at(along(left, right));
    bench.go(pointer);
    let seen = bench.go(pointer);
    let read = seen.pointer.expect("inside");
    assert!((read - 40.5).abs() < 0.1, "{read}");
    let nearest = seen
        .uprights
        .iter()
        .map(|x| (x - pointer.x).abs())
        .fold(f32::INFINITY, f32::min);
    assert!(
        nearest < 0.1,
        "{nearest} beside {pointer:?}: {:?}",
        seen.uprights
    );
}

/// Fault 61: dark and pale numbers stood side by side on one axis.
#[test]
fn an_axis_number_is_dark_or_not_there() {
    for width in (300..1300).step_by(50) {
        let ctx = egui::Context::default();
        let size = egui::vec2(width as f32, width as f32 / 2.);
        let mut output = None;
        for _ in 0..3 {
            output = Some(crate::headless::run(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    new_plot("numbers")
                        .include_x(0.)
                        .include_x(190.)
                        .include_y(-0.07)
                        .include_y(0.16)
                        .show(ui, |_| {});
                },
            ));
        }
        let mut numbers = 0;
        for shape in &output.unwrap().shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                let color = text.override_text_color.unwrap_or(text.fallback_color);
                let color = match text.galley.job.sections.first() {
                    Some(s) if s.format.color != egui::Color32::PLACEHOLDER => s.format.color,
                    _ => color,
                };
                assert_eq!(color.a(), 255, "{} at {width}", text.galley.text());
                numbers += 1;
            }
        }
        assert!(numbers >= 4, "{numbers} numbers at {width}");
    }
}

#[test]
fn a_constant_curve_gets_an_axis_of_readable_height() {
    // 28 samples of delay with the rounding noise of an FIR filter.
    let noisy = [28. - 7e-9, 28., f64::NAN, 28. + 1.6e-8];
    let YAxis::Over(low, high) = YAxis::curves("Group delay (samples)", noisy.into_iter()) else {
        panic!("a flat delay sets no axis of its own");
    };
    assert!((low - 27.5).abs() < 1e-6 && (high - 28.5).abs() < 1e-6);
    // A real difference keeps the axis of the data.
    for values in [vec![1., 18.], vec![], vec![f64::NAN]] {
        let axis = YAxis::curves("Group delay (samples)", values.into_iter());
        assert_eq!(axis, YAxis::Data);
    }
    // A linear magnitude is small by nature: 1 % is a readable difference.
    let ripple = [0.99, 1.01].into_iter();
    assert_eq!(YAxis::curves("Magnitude", ripple), YAxis::Data);
}

/// Fault 187: the box started where egui_plot took the movement for a drag,
/// 9 points after the place where the button went down.
#[test]
fn a_zoom_box_starts_where_the_button_went_down() {
    let mut bench = Bench::new();
    let start = bench.frame(vec![]);
    let (x, plot) = (start.x, start.plot);
    let value =
        |at: f32| x.start() + f64::from((at - plot.left()) / plot.width()) * (x.end() - x.start());
    let from = plot.lerp_inside(egui::vec2(0.3, 0.25));
    let to = plot.lerp_inside(egui::vec2(0.7, 0.75));
    let button = |pos, pressed| {
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }]
    };
    bench.go(from);
    bench.frame(button(from, true));
    for part in 1..=20 {
        bench.go(from.lerp(to, part as f32 / 20.));
    }
    bench.frame(button(to, false));
    let seen = bench.frame(vec![]);
    for (seen, wanted) in [(seen.x.start(), value(from.x)), (seen.x.end(), value(to.x))] {
        assert!((seen - wanted).abs() < 1e-3, "{seen} instead of {wanted}");
    }
    assert!(seen.reset.is_some());
    // A press and release on one spot zooms nowhere.
    let zoomed = seen.x;
    bench.frame(button(from, true));
    bench.frame(button(from, false));
    assert_eq!(bench.frame(vec![]).x, zoomed);
}

/// The numbers below a plot over `range`, from left to right.
fn numbers_below(
    range: [f64; 2],
    width: f32,
    refine: impl Fn(egui_plot::Plot<'static>) -> egui_plot::Plot<'static>,
) -> Vec<String> {
    let ctx = egui::Context::default();
    let size = egui::vec2(width, 300.);
    let mut found = Vec::new();
    for _ in 0..3 {
        let mut plot = egui::Rect::NOTHING;
        let output = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| {
                let shown = refine(new_plot("numbers")).show(ui, |plot_ui| {
                    plot_ui.set_plot_bounds_x(range[0]..=range[1]);
                    plot_ui.set_plot_bounds_y(0.0..=1.0);
                });
                plot = shown.response.rect;
            },
        );
        found = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.pos.y > plot.bottom() - 1. => {
                    Some((t.pos.x, t.galley.text().to_owned()))
                }
                _ => None,
            })
            .collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    found.into_iter().map(|(_, text)| text).collect()
}

/// Faults 186 and 189: an axis from 6 to 8 s had the one number 7, an axis
/// from 0 to 1 only its two ends.
#[test]
fn every_axis_has_numbers_enough_to_read_it() {
    for range in [
        [6., 8.],
        [0., 1.],
        [-0.05, 1.05],
        [140., 216.],
        [0.0203, 0.0371],
        [1995., 2005.],
        [-3., 40.],
    ] {
        for width in [380., 560., 780., 1200.] {
            let texts = numbers_below(range, width, |plot| plot);
            // The narrowest has room for a number every 60 points, but not
            // always for four at steps of 1, 2 or 5.
            let least = if width < 400. { 3 } else { 4 };
            assert!(texts.len() >= least, "{range:?} at {width}: {texts:?}");
            let values: Vec<f64> = texts.iter().map(|t| t.parse().unwrap()).collect();
            let step = values[1] - values[0];
            for pair in values.windows(2) {
                let off = (pair[1] - pair[0] - step).abs();
                assert!(off < 1e-6 * step, "{range:?} at {width}: {texts:?}");
            }
        }
    }
    assert_eq!(
        numbers_below([6., 8.], 560., |plot| plot),
        ["6", "6.5", "7", "7.5", "8"]
    );
    // Decades and counted things keep whole numbers.
    let whole = |plot: egui_plot::Plot<'static>| plot.x_grid_spacer(egui_plot::log_grid_spacer(10));
    assert_eq!(numbers_below([-1.2, 1.2], 560., whole), ["-1", "0", "1"]);
}

#[test]
fn a_constant_amplitude_is_read_from_zero() {
    let axis = |values: &[f64]| YAxis::amplitudes(values.iter().copied());
    assert_eq!(axis(&[1., 1., 1.]), YAxis::Over(0., 1.));
    assert_eq!(axis(&[-2., f64::NAN, -2.]), YAxis::Over(-2., 0.));
    assert_eq!(axis(&[0., 0.]), YAxis::Over(0., 1.));
    assert_eq!(axis(&[0., 1.]), YAxis::Data);
    assert_eq!(axis(&[]), YAxis::Data);
}

#[test]
fn decibels_stop_120_db_below_the_passband() {
    // A Butterworth response that falls to the rounding noise near fs/2.
    let deep = [0., -3., -80., -500., f64::NEG_INFINITY];
    assert_eq!(YAxis::decibels(deep.into_iter()), YAxis::Fixed(-126., 6.));
    // A passband at 60 dB, with some ripple, takes the floor along.
    let YAxis::Fixed(low, high) = YAxis::decibels([61., -400.].into_iter()) else {
        panic!("no floor");
    };
    assert!((-70. ..-60.).contains(&low) && high > 61., "{low} {high}");
    assert_eq!(YAxis::decibels([0.5, -90.].into_iter()), YAxis::Data);
    assert_eq!(
        YAxis::decibels([0., 0.].into_iter()),
        YAxis::Over(-0.5, 0.5)
    );
}

/// Fault 179: a plot of 160 or 180 points had one number or two, as egui_plot
/// writes only powers of ten beside a low plot.
#[test]
fn close_numbers_give_a_low_plot_three_numbers_at_least() {
    for height in [160., 180., 220., 400.] {
        for (low, high) in [
            (-0.07, 0.16),
            (0., 1.),
            (2.1, 4.7),
            (-3., 3.),
            (0., 23.),
            (980., 1050.),
            (-1.2e-7, 3.4e-7),
            (0., 6.2e6),
        ] {
            let ctx = egui::Context::default();
            let mut output = None;
            for _ in 0..3 {
                output = Some(crate::headless::run(
                    &ctx,
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                        ..Default::default()
                    },
                    |ui| {
                        close_numbers(new_plot("numbers"), "Lag", "Value")
                            .height(height)
                            .include_x(0.)
                            .include_x(20.)
                            .include_y(low)
                            .include_y(high)
                            .show(ui, |_| {});
                    },
                ));
            }
            let mut numbers: Vec<_> = output
                .unwrap()
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if !["Lag", "Value"].contains(&t.galley.text()) => {
                        Some(t.galley.rect.translate(t.pos.to_vec2()))
                    }
                    _ => None,
                })
                .collect();
            let bottom = numbers.iter().map(|r| r.top()).fold(0., f32::max);
            assert!(numbers.iter().filter(|r| bottom - r.top() < 2.).count() >= 3);
            // Beside the plot; only the numbers under it share the last line.
            numbers.retain(|r| bottom - r.top() >= 2.);
            numbers.sort_by(|a, b| a.top().total_cmp(&b.top()));
            let count = numbers.len();
            assert!(count >= 3, "{count} for {low} to {high} at {height}");
            for pair in numbers.windows(2) {
                assert!(pair[0].bottom() <= pair[1].top() + 1., "{pair:?}");
            }
        }
    }
}

/// The numbers at the axes and the frames of plots drawn one above the other.
fn axes_of(plots: &[(&str, [f64; 2], [f64; 2])], aligned: bool) -> (Vec<String>, Vec<egui::Rect>) {
    let ctx = egui::Context::default();
    let mut frames = Vec::new();
    let mut output = None;
    for time in 0..4 {
        frames.clear();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE * 1.5)),
            time: Some(f64::from(time)),
            ..Default::default()
        };
        output = Some(crate::headless::run(&ctx, input, |ui| {
            let mut column = Column::new(ui, "column");
            for (name, x, y) in plots {
                let left = ui.available_rect_before_wrap().left();
                let mut plot = log_x(new_plot(egui::Id::new(*name)))
                    .height(200.)
                    .y_axis_label("Name");
                if aligned {
                    plot = column.align(plot);
                }
                let shown = plot.show(ui, |plot_ui| {
                    plot_ui.set_plot_bounds_x(x[0].log10()..=x[1].log10());
                    plot_ui.set_plot_bounds_y(y[0]..=y[1]);
                });
                column.settle(left, &shown.transform);
                frames.push(*shown.transform.frame());
            }
            column.finish(ui);
        }));
    }
    fn visit(shape: &egui::Shape, found: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => found.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| visit(s, found)),
            _ => {}
        }
    }
    let mut texts = Vec::new();
    for s in &output.unwrap().shapes {
        visit(&s.shape, &mut texts);
    }
    (texts, frames)
}

#[test]
fn a_log_axis_of_less_than_two_decades_has_numbers_between_the_powers_of_ten() {
    let numbers = |x: [f64; 2]| {
        let mut values: Vec<f64> = (axes_of(&[("a", x, [200., 210.])], true).0.iter())
            .filter_map(|t| t.parse().ok())
            .filter(|v| (x[0]..=x[1]).contains(v))
            .collect();
        values.sort_by(f64::total_cmp);
        values
    };
    let near = numbers([3., 50.]);
    for v in [3., 5., 10., 20., 50.] {
        assert!(near.contains(&v), "{v} in {near:?}");
    }
    // Over many decades the powers of ten are enough.
    let far = numbers([1e-4, 100.]);
    assert!(far.len() >= 3, "{far:?}");
    for v in far {
        assert!((v.log10() - v.log10().round()).abs() < 1e-9, "{v}");
    }
}

#[test]
fn plots_above_each_other_have_equally_wide_vertical_axes() {
    // Short numbers above, long ones below.
    let plots = [
        ("short", [1., 1000.], [0., 1.]),
        ("long", [1., 1000.], [-123_400., -123_300.]),
    ];
    let apart = axes_of(&plots, false).1;
    assert!((apart[0].left() - apart[1].left()).abs() > 5., "{apart:?}");
    let frames = axes_of(&plots, true).1;
    assert!(
        (frames[0].left() - frames[1].left()).abs() < 0.5,
        "{frames:?}"
    );
    assert!((frames[0].right() - frames[1].right()).abs() < 0.5);
}
