use gpui::{Hsla, hsla, rgb};

pub fn window() -> Hsla {
    rgb(0x17191d).into()
}
pub fn panel() -> Hsla {
    rgb(0x1f2227).into()
}
pub fn lane() -> Hsla {
    rgb(0x1a1c20).into()
}
pub fn lane_alternate() -> Hsla {
    rgb(0x1d2024).into()
}
pub fn border() -> Hsla {
    rgb(0x31353c).into()
}
pub fn grid_beat() -> Hsla {
    rgb(0x24272c).into()
}
pub fn grid_bar() -> Hsla {
    rgb(0x33373e).into()
}
pub fn text() -> Hsla {
    rgb(0xe4e6ea).into()
}
pub fn text_dim() -> Hsla {
    rgb(0x9097a1).into()
}
pub fn control() -> Hsla {
    rgb(0x2c3037).into()
}
pub fn control_hover() -> Hsla {
    rgb(0x3a3f48).into()
}
pub fn accent() -> Hsla {
    rgb(0x3d7eff).into()
}
pub fn cycle() -> Hsla {
    rgb(0xe3b341).into()
}
pub fn lcd() -> Hsla {
    rgb(0x101215).into()
}
pub fn playhead() -> Hsla {
    rgb(0xff5a4f).into()
}

/// The colours of one track's clips.
#[derive(Clone, Copy)]
pub struct TrackColors {
    pub body: Hsla,
    pub title: Hsla,
    pub wave: Hsla,
}

/// 0xRRGGBB of a colour for people.
pub fn person(index: usize) -> u32 {
    u32::from(track(index).wave.to_rgb()) >> 8
}

pub const TRACK_COLOURS: usize = 8;

pub fn track(index: usize) -> TrackColors {
    const HUES: [f32; TRACK_COLOURS] = [212.0, 152.0, 32.0, 268.0, 190.0, 340.0, 92.0, 10.0];
    let hue = HUES[index % HUES.len()] / 360.0;
    TrackColors {
        body: hsla(hue, 0.35, 0.22, 1.0),
        title: hsla(hue, 0.45, 0.36, 1.0),
        wave: hsla(hue, 0.70, 0.72, 1.0),
    }
}
