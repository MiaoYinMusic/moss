//! The icons of Moss, drawn for it on a grid of 24 by 24. They have one colour,
//! which whoever shows them gives.

use gpui::{Hsla, Svg, prelude::*, px, svg};

macro_rules! icons {
    ($($name:ident = $body:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($name),* }

        impl Icon {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name),*];

            pub fn path(self) -> &'static str {
                match self { $(Self::$name => stringify!($name)),* }
            }

            /// To be drawn with lines, without what is around it.
            #[cfg(target_os = "macos")]
            fn body(self) -> &'static str {
                match self { $(Self::$name => $body),* }
            }

            pub fn svg(self) -> &'static str {
                match self {
                    $(Self::$name => concat!(
                        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" "##,
                        r##"fill="none" stroke="#000" stroke-width="1.8" "##,
                        r##"stroke-linecap="round" stroke-linejoin="round">"##,
                        $body,
                        "</svg>"
                    )),*
                }
            }
        }
    };
}

#[cfg(target_os = "macos")]
impl Icon {
    /// As macOS draws the pointer: black, with a white edge that shows it on every colour.
    pub fn pointer(self) -> String {
        let body = self.body();
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke-linecap="round" stroke-linejoin="round"><g stroke="#fff" stroke-width="4.4">{body}</g><g stroke="#000" stroke-width="2">{body}</g></svg>"##
        )
    }
}

icons! {
    // Parts of the window.
    Inspector = r##"<rect x="3" y="4.5" width="18" height="15" rx="3"/><path d="M10 4.5v15M5.8 8.5h1.6M5.8 12h1.6"/>"##;
    Mixer = r##"<path d="M6 4v3.5M6 13.5V20M12 4v7.5M12 17.5V20M18 4v2M18 12v8"/><rect x="3.6" y="7.5" width="4.8" height="6" rx="1.6"/><rect x="9.6" y="11.5" width="4.8" height="6" rx="1.6"/><rect x="15.6" y="6" width="4.8" height="6" rx="1.6"/>"##;
    PianoRoll = r##"<path stroke-width="3.2" d="M4.5 6.5h6M10.5 12h4M13.5 17.5h6"/>"##;
    People = r##"<circle cx="9" cy="8.2" r="3.3"/><path d="M3 19c.3-3.3 2.8-5.2 6-5.2s5.7 1.9 6 5.2M15.8 5.2a3.2 3.2 0 0 1 0 6M17.6 14.2c2 .7 3.2 2.3 3.4 4.8"/>"##;
    History = r##"<path d="M4.6 8.2A8 8 0 1 1 4 12M4.3 4.2v4.2h4.2M12 7.8v4.6l3.1 1.9"/>"##;
    Messages = r##"<path d="M6 5h12a3 3 0 0 1 3 3v6a3 3 0 0 1-3 3h-5.5L8 20.5V17H6a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3z"/>"##;
    // Transport.
    Rewind = r##"<path fill="#000" stroke-width="1.4" d="M11.3 6.5v11L3.5 12zM20 6.5v11L12.2 12z"/>"##;
    Forward = r##"<path fill="#000" stroke-width="1.4" d="M12.7 6.5v11l7.8-5.5zM4 6.5v11l7.8-5.5z"/>"##;
    Stop = r##"<rect fill="#000" stroke="none" x="6" y="6" width="12" height="12" rx="2.2"/>"##;
    Play = r##"<path fill="#000" stroke-width="1.6" d="M7.8 5.6v12.8L18.6 12z"/>"##;
    Record = r##"<circle fill="#000" stroke="none" cx="12" cy="12" r="6.6"/>"##;
    // The dot makes room for a plus at its lower right.
    RecordNewRegion = r##"<path fill="#000" stroke="none" d="M18.4 13.5A6.6 6.6 0 1 0 13.5 18.4A5.4 5.4 0 0 1 18.4 13.5z"/><path stroke-width="2.2" d="M18.9 14.9v8M14.9 18.9h8"/>"##;
    Cycle = r##"<path d="M4 12v-.5a4 4 0 0 1 4-4h11M15.8 4.2l3.3 3.3-3.3 3.3M20 12v.5a4 4 0 0 1-4 4H5M8.2 13.2l-3.3 3.3 3.3 3.3"/>"##;
    Autopunch = r##"<path d="M7 5H3.5v14H7M17 5h3.5v14H17"/><circle fill="#000" stroke="none" cx="12" cy="12" r="4.2"/>"##;
    Metronome = r##"<path d="M9.6 4h4.8l3.3 16H6.3zM7.4 15.2h9.2M12 15.2l6.5-8.7"/>"##;
    // Instruments.
    Mapping = r##"<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M9 5v14m6-14v14M3 10h18"/>"##;
    // There and back again, such as a loop that turns around.
    BothWays = r##"<path d="M4 8h16l-3.4-3.4M20 16H4l3.4 3.4"/>"##;
    LowPass = r##"<path stroke-width="2" d="M2.5 7h9q4 0 6.5 7l1.5 4"/>"##;
    BandPass = r##"<path stroke-width="2" d="M4.5 18l3-7.5q2-4.5 4.5-4.5t4.5 4.5l3 7.5"/>"##;
    HighPass = r##"<path stroke-width="2" d="M21.5 7h-9q-4 0-6.5 7l-1.5 4"/>"##;
    Sine = r##"<path stroke-width="2" d="M2 12q5-16 10 0t10 0"/>"##;
    Pads = r##"<path stroke-width="2" d="M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z"/>"##;
    // Tools and tracks.
    Pointer = r##"<path fill="#000" stroke-width="1.4" d="M6.5 4v14.2l3.7-3.3 2.5 5.4 2.5-1.1-2.5-5.3h5z"/>"##;
    Pencil = r##"<path d="M5 19l1-4.2L16.2 4.6a1.7 1.7 0 0 1 2.4 0l.8.8a1.7 1.7 0 0 1 0 2.4L9.2 18z"/><path d="M14 6.8l3.2 3.2"/>"##;
    Globals = r##"<rect x="3" y="5" width="18" height="14" rx="2.5"/><path d="M3 10h18M3 14.5h18M9 5v14"/>"##;
    Automation = r##"<path d="M6.2 15.6l4-5.6M13.4 9.8l3.6 4.6"/><circle fill="#000" cx="5" cy="17.2" r="1.9"/><circle fill="#000" cx="11.8" cy="7.8" r="1.9"/><circle fill="#000" cx="18.6" cy="16.2" r="1.9"/>"##;
    Gain = r##"<path d="M3 12h18M8 10V3m-3 3 3-3 3 3M16 14v7m-3-3 3 3 3-3"/>"##;
    Scissors = r##"<circle cx="6.8" cy="7" r="2.7"/><circle cx="6.8" cy="17" r="2.7"/><path d="M9.1 8.5L20 17.2M9.1 15.5L20 6.8"/>"##;
    Plus = r##"<path d="M12 5.5v13M5.5 12h13"/>"##;
    Minus = r##"<path d="M5.5 12h13"/>"##;
    Duplicate = r##"<rect x="8.5" y="8.5" width="12" height="12" rx="3"/><path d="M15.5 5.5a2 2 0 0 0-2-2H6.5a3 3 0 0 0-3 3v7a2 2 0 0 0 2 2M14.5 11.8v5.4M11.8 14.5h5.4"/>"##;
    Catch = r##"<path d="M7 7.5V20M11.5 13.5h8.5M16.7 10.2l3.3 3.3-3.3 3.3"/><path fill="#000" stroke-width="1.4" d="M4 4h6v2.2L7 9 4 6.2z"/>"##;
    Snap = r##"<path d="M5 4.5h4.2v7.3a2.8 2.8 0 0 0 5.6 0V4.5H19v7.3a7 7 0 0 1-14 0zM5 8.3h4.2M14.8 8.3H19"/>"##;
    Keys = r##"<rect x="3.5" y="5" width="17" height="14" rx="2.6"/><path d="M9.2 13v6M14.8 13v6"/><path fill="#000" stroke-width="1.2" d="M7.9 5h2.6v7.4H7.9zM13.5 5h2.6v7.4h-2.6z"/>"##;
    Wave = r##"<path stroke-width="2" d="M3.5 11v2M7.75 8v8M12 4.5v15M16.25 8v8M20.5 11v2"/>"##;
    Flex = r##"<path d="M4 5v14M20 5v14M12 9.5V19M4 12h4.6M15.4 12H20"/><path fill="#000" stroke-width="1.4" d="M9.6 4.5h4.8v2.6L12 9.6 9.6 7.1z"/>"##;
    ZoomVertical = r##"<path d="M12 4v16M8.8 7.2L12 4l3.2 3.2M8.8 16.8L12 20l3.2-3.2"/>"##;
    Whole = r##"<path d="M10 12H2l5-5m-5 5 5 5m7-5h8l-5-5m5 5-5 5"/>"##;
    ZoomHorizontal = r##"<path d="M4 12h16M7.2 8.8L4 12l3.2 3.2M16.8 8.8L20 12l-3.2 3.2"/>"##;
    Die = r##"<rect x="3.5" y="3.5" width="17" height="17" rx="4"/><path stroke-width="2.4" d="M8 8v.01M16 8v.01M12 12v.01M8 16v.01M16 16v.01"/>"##;
    Velocity = r##"<path d="M5.5 20v-6M12 20V9.5M18.5 20V6.5"/><circle fill="#000" cx="5.5" cy="12.5" r="1.2"/><circle fill="#000" cx="12" cy="8" r="1.2"/><circle fill="#000" cx="18.5" cy="5" r="1.2"/>"##;
    // Holds a sound as it is.
    Freeze = r##"<path d="M12 2v20M3 7l18 10M3 17L21 7M9 4l3 3 3-3M9 20l3-3 3 3"/>"##;
    // Small signs.
    Lock = r##"<rect fill="#000" x="5.5" y="11" width="13" height="8.5" rx="2"/><path stroke-width="2.2" d="M8.3 10.5V8.2a3.7 3.7 0 0 1 7.4 0v2.3"/>"##;
    Invite = r##"<circle cx="10" cy="8" r="3.5"/><path d="M3.5 19.5c.3-3.5 3-5.6 6.5-5.6 1.2 0 2.3.2 3.2.7M18 13.5v6M15 16.5h6"/>"##;
    Chevron = r##"<path stroke-width="2.2" d="M7.5 10l4.5 4.5 4.5-4.5"/>"##;
    ChevronUp = r##"<path stroke-width="2.2" d="M7.5 14.5l4.5-4.5 4.5 4.5"/>"##;
    ChevronRight = r##"<path stroke-width="2.2" d="M10 7.5l4.5 4.5-4.5 4.5"/>"##;
    ChevronLeft = r##"<path stroke-width="2.2" d="M14 7.5l-4.5 4.5 4.5 4.5"/>"##;
    UpDown = r##"<path d="M7 9l5-5 5 5M7 15l5 5 5-5"/>"##;
    Return = r##"<path d="M20 5v10H4l5-5M4 15l5 5"/>"##;
    OneWay = r##"<path d="M4 12h16M16.8 8.8L20 12l-3.2 3.2"/>"##;
    // The EQ signs fit a 26 by 16 field at the centre of the square.
    EqBell = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M1 12H5C11 12 8 2 13 2S15 12 21 12H25"/>"##;
    EqLowShelf = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M1 3H8C14 3 12 11 18 11H25"/>"##;
    EqHighShelf = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M1 11H8C14 11 12 3 18 3H25"/>"##;
    EqLowCut = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M2 14L8 5Q10 2 14 2H25"/>"##;
    EqHighCut = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M1 2H12Q16 2 18 5L24 14"/>"##;
    EqNotch = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M1 2H7Q10 2 13 14Q16 2 19 2H25"/>"##;
    EqTilt = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M1 13L25 2"/>"##;
    EqStereo = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M12 7a5 5 0 1 0 0 .1M24 7a5 5 0 1 0 0 .1"/>"##;
    EqLeft = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M12 7a5 5 0 1 0 0 .1M16 7H24"/>"##;
    EqRight = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M24 7a5 5 0 1 0 0 .1M2 7H10"/>"##;
    EqMid = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M13 1V14M2 7H9M17 7H24"/>"##;
    EqSide = r##"<path transform="scale(.923077) translate(0 5)" stroke-width="1.65" d="M2 1V14M24 1V14M7 7H19"/>"##;
    Headphones = r##"<path d="M3 17v-6a9 9 0 0 1 18 0v6M3 14q0-2 4-2v8q-4 0-4-2zM21 14q0-2-4-2v8q4 0 4-2z"/>"##;
    Close = r##"<path stroke-width="2" d="M7 7l10 10M17 7L7 17"/>"##;
    Search = r##"<path stroke-width="2" d="M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0zM15 15l6 6"/>"##;
    Folder = r##"<path d="M3 7V5h7l2 3h9v11H3V7zm0 4h18"/>"##;
    Back = r##"<path d="M14 5l-7 7 7 7"/>"##;
    // Things that belong together.
    Link = r##"<g transform="rotate(-45 12 12)"><rect x="1.5" y="8" width="12.5" height="8" rx="4"/><rect x="10" y="8" width="12.5" height="8" rx="4"/></g>"##;
    Clock = r##"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"##;
    Download = r##"<path d="M12 3v12M7 10l5 5 5-5M4 16v4h16v-4"/>"##;
    Tracks = r##"<path fill="#000" stroke-width="1" d="M3 5h11v2H3zM7 11h14v2H7zM3 17h13v2H3z"/>"##;
    TriangleRight = r##"<path fill="#000" stroke-width="2" d="M8.5 5.5v13l9-6.5z"/>"##;
    TriangleDown = r##"<path fill="#000" stroke-width="2" d="M5.5 8.5h13l-6.5 9z"/>"##;
    // Calls.
    Microphone = r##"<rect x="9" y="3.5" width="6" height="10.5" rx="3"/><path d="M5.8 11.5a6.2 6.2 0 0 0 12.4 0M12 17.7v2.8M9 20.5h6"/>"##;
    MicrophoneOff = r##"<path d="M9 9.2V6.5a3 3 0 0 1 6 0v4.7M14 13.5a3 3 0 0 1-5-1.7M5.8 11.5a6.2 6.2 0 0 0 9.9 5M18.2 11.5c0 .9-.2 1.7-.5 2.5M12 17.7v2.8M9 20.5h6M4.5 4.5l15 15"/>"##;
    Speaker = r##"<path fill="#000" stroke-width="1.4" d="M4 9.5h3.2L11.5 6v12l-4.3-3.5H4z"/><path d="M14.8 9.2a4 4 0 0 1 0 5.6M17.4 6.8a7.4 7.4 0 0 1 0 10.4"/>"##;
    SpeakerOff = r##"<path fill="#000" stroke-width="1.4" d="M4 9.5h3.2L11.5 6v12l-4.3-3.5H4z"/><path d="M15 9.5l5 5M20 9.5l-5 5"/>"##;
    // Parts of two takes.
    Swipe = r##"<path stroke-width="1.6" d="M3 8h18M3 16h18"/><path stroke-width="5" d="M5.5 8h5.5M13 16h5.5"/>"##;
    Check = r##"<path stroke-width="2.4" d="M5.5 12.5l4.3 4.3L18.5 8"/>"##;
    Power = r##"<path stroke-width="2.2" d="M12 4v7.5M7.3 7a7 7 0 1 0 9.4 0"/>"##;
    Alias = r##"<path stroke-width="2.4" d="M7 17L17 7M9.5 7H17v7.5"/>"##;
    Mac = r##"<path d="M3 4h18v13H3zM8 21h8M12 17v4"/>"##;
    Broken = r##"<path d="M2 10v3m4-7v11m4-14v17m4-14v6m4-3v2m-3 4 6 6m0-6-6 6"/>"##;
    MissingFile = r##"<path d="M13 20H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l6 6v3M13 3v6h6M16 16l5 5M21 16l-5 5"/>"##;
    Warning = r##"<path d="M12 4.2l8.8 15.3H3.2zM12 10v4.2"/><path stroke-width="2.4" d="M12 17v.01"/>"##;
    Help = r##"<circle cx="12" cy="12" r="8.8"/><path d="M9.4 9.5a2.7 2.7 0 1 1 3.9 2.4c-.9.5-1.3 1-1.3 2"/><path stroke-width="2.4" d="M12 17v.01"/>"##;
    Star = r##"<path d="M12 3.6l2.6 5.4 5.9.8-4.3 4.1 1 5.9-5.2-2.8-5.2 2.8 1-5.9-4.3-4.1 5.9-.8z"/>"##;
    StarFilled = r##"<path fill="#000" d="M12 3.6l2.6 5.4 5.9.8-4.3 4.1 1 5.9-5.2-2.8-5.2 2.8 1-5.9-4.3-4.1 5.9-.8z"/>"##;
    Reset = r##"<path stroke-width="2" d="M5 8.5h9a5 5 0 0 1 0 10H9M8.5 5L5 8.5 8.5 12"/>"##;
    Bounce = r##"<path stroke-width="2" d="M2 10v4m4-7v10m4-14v18m4-13v7m4-10v6m0 3v7m-3-3 3 3 3-3"/>"##;
    Song = r##"<path stroke-width="2" d="M3 5h12M8 10h13M3 15h9m4 0h5M6 20h12"/>"##;
    Selection = r##"<path stroke-width="2" d="M8 3H4a1 1 0 0 0-1 1v4m13-5h4a1 1 0 0 1 1 1v4M3 16v4a1 1 0 0 0 1 1h4m8 0h4a1 1 0 0 0 1-1v-4M8 10h8v4H8z"/>"##;
    Info = r##"<circle cx="12" cy="12" r="10" stroke-width="2"/><path stroke-width="2" d="M12 11v5m0-9v.4"/>"##;
}

/// An icon as wide and high as `size`.
pub fn icon(icon: Icon, size: f32, color: Hsla) -> Svg {
    svg()
        .data(icon.svg().as_bytes())
        .flex_none()
        .size(px(size))
        .text_color(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GPUI only writes a line to the log if it cannot read one, and shows nothing.
    #[gpui::test]
    fn every_icon_can_be_drawn(cx: &mut gpui::TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        for icon in Icon::ALL {
            let picture = renderer.render_single_frame(icon.svg().as_bytes(), 1.0);
            let picture = picture.unwrap_or_else(|error| panic!("{}: {error}", icon.path()));
            let bytes = picture.as_bytes(0).unwrap();
            let drawn = bytes.chunks(4).filter(|pixel| pixel[3] > 127).count();
            assert!(drawn > 20, "{} has {drawn} pixels", icon.path());
        }
    }
}
