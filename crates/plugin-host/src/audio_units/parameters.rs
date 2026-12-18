//! Convert Audio Unit parameter ranges and strings.

use std::collections::HashMap;
use std::ptr::{self, NonNull};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2_audio_toolbox::{AudioUnitParameterOptions as Flags, AudioUnitParameterUnit as Unit, *};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_foundation::{NSArray, NSString};

use super::property::{GLOBAL, get, list};
use crate::{MAX_PARAMETERS, ParameterInfo, parameters::Catalog, vst3::strings::from_chars};

#[derive(Clone, Copy, Debug)]
pub(super) struct Range {
    min: f32,
    max: f32,
    discrete: bool,
    pub ramp: bool,
}

impl Range {
    pub fn plain(self, value: f64) -> f32 {
        let min = f64::from(self.min);
        let value = (min + value.clamp(0., 1.) * (f64::from(self.max) - min)) as f32;
        if self.discrete { value.round() } else { value }
    }

    pub fn normalized(self, value: f32) -> f64 {
        let min = f64::from(self.min);
        ((f64::from(value) - min) / (f64::from(self.max) - min)).clamp(0., 1.)
    }
}

pub(super) type Ranges = HashMap<u32, Range>;

pub(super) struct Parameters {
    pub catalog: Rc<Catalog>,
    pub ranges: Ranges,
}

fn label(text: &str) -> String {
    // Protocol strings are bounded to 384 UTF-8 bytes.
    text[..text.floor_char_boundary(384)]
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

fn string(raw: *const CFString, release: bool) -> String {
    let Some(ptr) = NonNull::new(raw.cast_mut()) else {
        return String::new();
    };
    // SAFETY: AU strings are valid for this query. Only take ownership under the copy rule.
    let text = unsafe {
        if release {
            CFRetained::from_raw(ptr).to_string()
        } else {
            ptr.as_ref().to_string()
        }
    };
    label(&text)
}

fn units(info: &AudioUnitParameterInfo, release: bool) -> String {
    match info.unit {
        Unit::CustomUnit => return string(info.unitName, release),
        Unit::Percent => "%",
        Unit::Seconds => "s",
        Unit::Milliseconds => "ms",
        Unit::SampleFrames => "samples",
        Unit::Hertz => "Hz",
        Unit::Cents | Unit::AbsoluteCents => "cents",
        Unit::RelativeSemiTones => "semitones",
        Unit::Decibels => "dB",
        Unit::Degrees | Unit::Phase => "°",
        Unit::Meters => "m",
        Unit::Octaves => "octaves",
        Unit::BPM => "BPM",
        Unit::Beats => "beats",
        Unit::Ratio => ":1",
        Unit::Rate => "×",
        Unit::MIDINoteNumber => "note",
        Unit::MIDIController => "CC",
        _ => "",
    }
    .into()
}

fn describe(unit: AudioUnit, id: u32) -> Option<(ParameterInfo, Range)> {
    // SAFETY: ParameterInfo contains only numbers, flags and nullable pointers.
    let info: AudioUnitParameterInfo = get(unit, kAudioUnitProperty_ParameterInfo, id, unsafe {
        std::mem::zeroed()
    })?;
    let flags = info.flags;
    let release = flags.contains(Flags::Flag_CFNameRelease);
    let units = units(&info, release);
    let mut title = if flags.contains(Flags::Flag_HasCFNameString) {
        string(info.cfNameString, release)
    } else {
        String::new()
    };
    let (min, max) = (info.minValue, info.maxValue);
    if !flags.contains(Flags::Flag_IsWritable)
        || flags.intersects(Flags::Flag_NonRealTime | Flags::Flag_MeterReadOnly)
        || !min.is_finite()
        || !max.is_finite()
        || min >= max
    {
        return None;
    }
    if title.is_empty() {
        title = label(&from_chars(&info.name));
    }
    if title.is_empty() {
        title = format!("Parameter {id}");
    }
    let mut group = String::new();
    if flags.contains(Flags::Flag_HasClump) {
        let request = AudioUnitParameterNameInfo {
            inID: info.clumpID,
            inDesiredLength: -1,
            outName: ptr::null(),
        };
        if let Some(result) = get(unit, kAudioUnitProperty_ParameterClumpName, 0, request) {
            group = string(result.outName, true);
        }
    }
    let is_list = info.unit == Unit::Indexed;
    let discrete = is_list
        || matches!(
            info.unit,
            Unit::Boolean | Unit::MIDINoteNumber | Unit::MIDIController
        );
    let range = Range {
        min,
        max,
        discrete,
        ramp: !discrete && flags.contains(Flags::Flag_CanRamp),
    };
    let default = if info.defaultValue.is_finite() {
        info.defaultValue
    } else {
        min
    };
    Some((
        ParameterInfo {
            id,
            title,
            short_title: String::new(),
            group,
            units,
            is_list,
            step_count: if discrete {
                (max - min).round() as u32
            } else {
                0
            },
            default_normalized: range.normalized(default),
            can_automate: true,
            is_hidden: false,
            is_bypass: false,
            is_read_only: false,
        },
        range,
    ))
}

impl Parameters {
    pub fn read(unit: AudioUnit) -> Self {
        let mut parameters = Vec::new();
        let mut ranges = HashMap::new();
        for id in list(unit, kAudioUnitProperty_ParameterList, MAX_PARAMETERS) {
            if !ranges.contains_key(&id)
                && let Some((info, range)) = describe(unit, id)
            {
                parameters.push(info);
                ranges.insert(id, range);
            }
        }
        Self {
            catalog: Rc::new(Catalog::from_parameters(parameters)),
            ranges,
        }
    }

    pub fn range(&self, id: u32) -> Result<Range, String> {
        self.ranges
            .get(&id)
            .copied()
            .ok_or_else(|| format!("Parameter {id} is unavailable. Refresh the parameter list."))
    }

    pub fn values(&self, unit: AudioUnit, ids: &[u32]) -> Result<Vec<f64>, String> {
        ids.iter()
            .map(|&id| {
                let range = self.range(id)?;
                let mut value = 0.;
                // SAFETY: id is a global parameter and value is a writable float.
                if unsafe { AudioUnitGetParameter(unit, id, GLOBAL, 0, NonNull::from(&mut value)) }
                    != 0
                    || !value.is_finite()
                {
                    return Err(
                        "The Audio Unit cannot read this value. Refresh the parameters.".into(),
                    );
                }
                Ok(range.normalized(value))
            })
            .collect()
    }

    pub fn text(&self, unit: AudioUnit, id: u32, value: f64) -> Result<String, String> {
        let range = self.range(id)?;
        let mut plain = range.plain(value);
        let request = AudioUnitParameterStringFromValue {
            inParamID: id,
            inValue: NonNull::from(&mut plain),
            outString: ptr::null(),
        };
        if let Some(result) = get(
            unit,
            kAudioUnitProperty_ParameterStringFromValue,
            0,
            request,
        ) {
            let text = string(result.outString, true);
            if !text.is_empty() {
                return Ok(text);
            }
        }
        let info = self.catalog.get(id)?;
        if info.is_list
            && let Some(strings) = strings(unit, id)
            && let Some(text) = strings.iter().nth((plain - range.min) as usize)
        {
            return Ok(label(&text.to_string()));
        }
        Ok(label(&format!("{plain} {}", info.units)))
    }

    pub fn parse(&self, unit: AudioUnit, id: u32, text: &str) -> Result<f64, String> {
        let range = self.range(id)?;
        let input = CFString::from_str(text);
        let request = AudioUnitParameterValueFromString {
            inParamID: id,
            inString: NonNull::from(&*input),
            outValue: 0.,
        };
        if let Some(result) = get(
            unit,
            kAudioUnitProperty_ParameterValueFromString,
            0,
            request,
        ) && result.outValue.is_finite()
        {
            return Ok(range.normalized(result.outValue));
        }
        let info = self.catalog.get(id)?;
        if info.is_list
            && let Some(strings) = strings(unit, id)
            && let Some(index) = strings.iter().position(|s| s.to_string() == text)
        {
            return Ok(range.normalized(range.min + index as f32));
        }
        text.trim_end_matches(&info.units)
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| range.normalized(v))
            .ok_or_else(|| "Check the format and units of the parameter.".into())
    }
}

fn strings(unit: AudioUnit, id: u32) -> Option<Retained<NSArray<NSString>>> {
    let raw = get(
        unit,
        kAudioUnitProperty_ParameterValueStrings,
        id,
        ptr::null_mut(),
    )?;
    // SAFETY: the AU returns a retained CFArray of CFStrings, bridged to Foundation.
    unsafe { Retained::from_raw(raw) }
}
