//! Today's Reverb in a family frame for hidden tests and screenshots.

use super::*;
use drawing::{sketch, straight};
use parts::look::{GREEN, Ring::*, choice, detail_card, grip, knob_row, signal};
use pull::Pull;

const DECAY: u16 = 2;
const SIZE: u16 = 1;

pub(in crate::effect_panel) const REVERB: Family = Family {
    sizes: &[Layout::EFFECT],
    stage,
    cards,
    pictures,
    sketch: |v| {
        (0..32)
            .map(|i| {
                let t = i as f32 / 32.;
                (t * 74.).sin() * (1. - t).powf(2. / v[&DECAY] as f32)
            })
            .collect()
    },
};

fn plot(layout: Layout) -> Frame {
    let (x, y, w, h) = layout.stage();
    (x + 54., y + 46., w - 78., h - 62.)
}

fn end(values: &BTreeMap<u16, f64>, w: f32, h: f32) -> (f32, f32) {
    let unit = |id| Effect::Reverb.parameters()[id as usize].to_unit(values[&id]) as f32;
    (
        w * (0.12 + 0.86 * unit(DECAY)),
        h * (0.94 - 0.4 * unit(SIZE)),
    )
}

fn stage(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (right, top, wide, _) = layout.stage_end();
    div()
        .child(area(right + wide - 80., top + 3., 80., 24.).child(choice(params, 0)))
        .child(area(right + wide - 244., top + 7., 90., 16.).child(t!("Level")))
        .child(tail_handle(panel, layout, cx))
}

pub(super) fn tail_handle(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let (x, y, w, h) = plot(layout);
    let (end_x, end_y) = end(params.values(), w, h);
    let pull = Pull::new(
        "reverb-tail".into(),
        Some((DECAY, 0.86 * w)),
        Some((SIZE, 0.4 * h)),
    );
    area(x + end_x - 12., y + end_y - 12., 24., 24.).child(params.handle(grip(), pull))
}

fn cards(panel: &Panel, layout: Layout, cx: &Context<Panel>) -> Div {
    let params = panel.parameters.read(cx);
    let on = !panel.data.bypassed;
    let dials = [
        (DECAY, Large),
        (3, Middle),
        (SIZE, Middle),
        (9, Small),
        (10, Middle),
        (11, Large),
    ];
    let [tone, texture] = Layout::split(layout.cards(), None);
    let color = signal(on, GREEN);
    let tail = sketch(&(REVERB.sketch)(params.values()), color);
    let taps = sketch(&[0., 1., -0.8, 0.7, -0.5, 0.4, -0.3, 0.2, 0.], color);

    div()
        .child(knob_row(layout.knobs(), n!("Reverb"), params, on, &dials))
        .child(detail_card(tone, n!("Tone"), tail, params, &[4, 5, 6]))
        .child(detail_card(texture, n!("Texture"), taps, params, &[8, 7]))
}

fn pictures(shown: &Shown, layout: Layout) -> Vec<Picture> {
    let (right, top, wide, _) = layout.stage_end();
    vec![
        tail_picture(shown, layout),
        level_picture(shown, (right + wide - 150., top + 8., 64., 14.)),
    ]
}

pub(super) fn tail_picture(shown: &Shown, layout: Layout) -> Picture {
    let (_, _, w, h) = plot(layout);
    let (x, y) = end(shown.values, w, h);
    let color = signal(shown.is_on, GREEN);
    Picture {
        at: plot(layout),
        of: vec![shown.values[&DECAY], shown.values[&SIZE]],
        draw: Box::new(move |b| {
            (0..18)
                .filter_map(|n| {
                    let band = n as f32 / 17.;
                    let peak = h * (0.1 + 0.55 * band);
                    let points = (0..49)
                        .map(|i| {
                            let t = i as f32 / 48.;
                            let rise = (t / 0.08).min(1.);
                            let fall = ((t - 0.08) / 0.92).max(0.).powf(0.7);
                            b.origin
                                + point(px(t * x), px(h + (peak - h) * rise + (y - peak) * fall))
                        })
                        .collect::<Vec<_>>();
                    straight(&points, 1.2, color.opacity(0.35 + 0.6 * band))
                })
                .collect()
        }),
    }
}

pub(super) fn level_picture(shown: &Shown, at: Frame) -> Picture {
    let color = signal(shown.is_on, GREEN);
    let [l, r] = shown.meters.output;
    let bars = (l.max(r).clamp(0., 1.).sqrt() * 16.).round() as usize;
    Picture {
        at,
        of: vec![bars as f64],
        draw: Box::new(move |b| {
            (0..bars)
                .filter_map(|i| {
                    let a = b.origin + point(px(2. + 4. * i as f32), px(1.));
                    straight(&[a, a + point(px(0.), px(12.))], 2., color)
                })
                .collect()
        }),
    }
}
