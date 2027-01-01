//! The colours of Moss. The window is graphite without a tint of its own, so that
//! the only colours in it are those of the tracks and of what is switched on.

use gpui::{Hsla, Rgba, hsla, rgb, rgba};

// ---- surfaces, from the back to the front --------------------------------

pub fn window() -> Hsla {
    rgb(0x141516).into()
}
pub fn lane() -> Hsla {
    rgb(0x1a1c1d).into()
}
pub fn lane_alternate() -> Hsla {
    rgb(0x1d1f20).into()
}
/// Behind the control bar, and behind the title of the window.
pub fn bar() -> Hsla {
    rgb(0x1b1d1e).into()
}
pub fn panel() -> Hsla {
    rgb(0x242627).into()
}
/// Holds what belongs together in a panel.
pub fn card() -> Hsla {
    rgb(0x2d3031).into()
}
/// What floats: menus, dialogs and tips.
pub fn raised() -> Hsla {
    rgb(0x2b2e2f).into()
}
/// Over the window, while a dialog waits for an answer.
pub fn shade() -> Hsla {
    lcd().opacity(0.45)
}
/// Holds the controls in the control bar that belong together.
pub fn capsule() -> Hsla {
    rgb(0x303335).into()
}
/// What is cut into a surface: the LCD, fields and the grooves of faders.
pub fn lcd() -> Hsla {
    rgb(0x111213).into()
}

// ---- lines ---------------------------------------------------------------

/// Between the parts of the window. Darker than both sides, like a gap.
pub fn border() -> Hsla {
    rgb(0x0d0e0e).into()
}
/// Around what floats.
pub fn outline() -> Hsla {
    rgba(0xffffff1c).into()
}
/// Within one part.
pub fn divider() -> Hsla {
    rgba(0xffffff12).into()
}
pub fn grid_beat() -> Hsla {
    rgb(0x232627).into()
}
pub fn grid_bar() -> Hsla {
    rgb(0x303334).into()
}

// ---- text and controls ---------------------------------------------------

pub fn text() -> Hsla {
    rgb(0xe8eaea).into()
}
pub fn text_dim() -> Hsla {
    rgb(0x9a9ea0).into()
}
/// The name of a track that nobody hears. It can also be read on the ground of a selected one.
pub fn text_silent() -> Hsla {
    rgb(0xa9adaf).into()
}
pub fn control() -> Hsla {
    rgb(0x363a3c).into()
}
pub fn control_hover() -> Hsla {
    rgb(0x44484b).into()
}
/// While the mouse button is down on it.
pub fn control_press() -> Hsla {
    rgb(0x505559).into()
}
/// Behind a track that is selected together with the one in focus, which has the
/// colour of [`control`].
pub fn also_selected() -> Hsla {
    rgb(0x2d3133).into()
}
/// Of a fader or a slider.
pub fn handle() -> Hsla {
    rgb(0xc9cdcf).into()
}
/// The same on a track that nobody hears.
pub fn handle_silent() -> Hsla {
    rgb(0x787c7e).into()
}
/// Of a switch that is on, where its colour means nothing more than that.
pub fn lit() -> Hsla {
    rgb(0x575c60).into()
}

// ---- what has a meaning --------------------------------------------------

/// The green of the icon: what is selected, plays or goes on.
pub fn accent() -> Hsla {
    rgb(0x8cc860).into()
}
/// Around the part of the window that gets the keys.
pub fn focus() -> Hsla {
    accent().opacity(0.6)
}
/// What somebody else has in the hand.
pub const fn other_hand() -> Hsla {
    hsla(268. / 360., 0.70, 0.74, 1.)
}
/// Behind text that is selected or a tool that is on.
pub fn accent_soft() -> Hsla {
    rgb(0x3c5130).into()
}
pub fn cycle() -> Hsla {
    rgb(0xe6b840).into()
}
/// Recording, and whatever went wrong.
pub fn alarm() -> Hsla {
    rgb(0xf4574c).into()
}
pub fn mute() -> Hsla {
    rgb(0x68c5e8).into()
}
/// The metronome and the count-in.
pub fn click() -> Hsla {
    rgb(0x8a63e6).into()
}
pub fn playhead() -> Hsla {
    rgb(0xf1f3f3).into()
}

/// Text and icons on a button of this colour.
pub fn on(color: Hsla) -> Hsla {
    let Rgba { r, g, b, .. } = color.into();
    let brightness = 0.3 * r + 0.59 * g + 0.11 * b;
    match brightness > 0.55 {
        true => rgb(0x111311).into(),
        false => rgb(0xffffff).into(),
    }
}

/// The same on a colour that is on its way to another one. [`on`] would change to black so late
/// that the text could not be read before.
pub fn on_moving(color: Rgba) -> Hsla {
    match luminance(color) > 0.19 {
        true => rgb(0x111311).into(),
        false => rgb(0xffffff).into(),
    }
}

/// How bright a colour is for the eye, as the WCAG defines it.
fn luminance(Rgba { r, g, b, .. }: Rgba) -> f32 {
    let [r, g, b] = [r, g, b].map(|part| match part <= 0.04045 {
        true => part / 12.92,
        false => ((part + 0.055) / 1.055).powf(2.4),
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The same colour, but so dark that small [`text`] on it can be read. Some colours
/// are brighter than others with the same lightness.
pub fn under_text(color: Hsla) -> Hsla {
    const MOST: f32 = 0.15;
    let Rgba { r, g, b, .. } = color.into();
    let luminance = 0.2126 * r * r + 0.7152 * g * g + 0.0722 * b * b;
    let l = color.l * (MOST / luminance.max(MOST)).sqrt();
    Hsla { l, ..color }
}

/// The title of a selected region, whose waveform has the colour `wave`.
pub fn selected(wave: Hsla) -> Hsla {
    Hsla { l: 0.86, ..wave }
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
        body: hsla(hue, 0.42, 0.26, 1.0),
        title: hsla(hue, 0.48, 0.39, 1.0),
        // Projects have these as the colours of their regions, so they must stay.
        wave: hsla(hue, 0.70, 0.72, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the WCAG defines it.
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let [a, b] = [a, b].map(|color| 0.05 + luminance(color.into()));
        a.max(b) / a.min(b)
    }

    #[test]
    fn names_of_regions_can_be_read_in_every_colour() {
        for index in 0..TRACK_COLOURS {
            let own = track(index);
            // As repeats are drawn.
            let title = Hsla {
                l: own.title.l + 0.07,
                ..own.title
            };
            for title in [own.title, title].map(under_text) {
                assert!(contrast(title, text()) >= 4.5, "{index} {title:?}");
            }
            let selected = selected(own.wave);
            assert!(contrast(selected, on(text())) >= 4.5);
        }
    }

    #[test]
    fn the_name_of_a_silent_track_can_be_read_on_all_its_grounds() {
        for ground in [panel(), also_selected(), control()] {
            assert!(contrast(ground, text_silent()) >= 4.5, "{ground:?}");
        }
    }

    #[test]
    fn text_can_be_read_while_its_light_changes() {
        for (from, to) in [
            (lit(), accent()),
            (lit(), accent_soft()),
            (accent_soft(), accent()),
        ] {
            for step in 0..=100 {
                let phase = gpui::AnimationPhase(step as f32 / 100.0);
                let color = phase.interpolate(Rgba::from(from), Rgba::from(to));
                let contrast = contrast(color.into(), on_moving(color));
                assert!(contrast >= 4.25, "{color:?} {contrast}");
            }
        }
        for color in [lit(), accent(), accent_soft()] {
            assert_eq!(
                on_moving(color.into()),
                on(color),
                "at rest it is the usual one"
            );
        }
    }

    #[test]
    fn text_on_a_lit_button_can_be_read() {
        let dark = [accent(), cycle(), mute()].map(on);
        assert!(dark.iter().all(|text| text.l < 0.2));
        let white = [alarm(), click(), lit(), accent_soft(), control()].map(on);
        assert!(white.iter().all(|text| text.l > 0.9));
    }
}
