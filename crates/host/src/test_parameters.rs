//! Parameters shared by the two test plug-ins.

use vst3::Steinberg::Vst::{ParameterInfo, ParameterInfo_::ParameterFlags_ as flags};

pub fn text(field: &mut [u16], text: &str) {
    for (to, unit) in field.iter_mut().zip(text.encode_utf16().chain([0])) {
        *to = unit;
    }
}

pub fn describe(info: &mut ParameterInfo, index: i32, alternate: bool) {
    info.id = 1001 + index as u32;
    info.flags = flags::kCanAutomate;
    match index {
        0 => {
            text(&mut info.title, if alternate { "Trim" } else { "Level" });
            text(&mut info.shortTitle, "Lvl");
            text(&mut info.units, "dB");
            info.defaultNormalizedValue = 0.75;
        }
        1 => {
            text(&mut info.title, "Mode");
            info.unitId = 1;
            info.stepCount = 3;
            info.flags |= flags::kIsList;
        }
        2 => {
            text(&mut info.title, "Meter");
            info.flags = flags::kIsReadOnly | flags::kIsHidden;
        }
        3 => {
            text(&mut info.title, "Bypass");
            info.flags |= flags::kIsBypass;
            info.stepCount = 1;
        }
        4 => {
            info.title.fill(0xd800);
            info.shortTitle.fill(0x97f3);
            info.units[0] = 10;
            info.stepCount = -5;
            info.defaultNormalizedValue = f64::NAN;
        }
        5 => {}
        _ => text(&mut info.title, "Extra"),
    }
}
