//! Parameter descriptions and conversions on the controller's thread.

pub(super) mod edits;
pub(super) mod gestures;
pub(super) mod playback_values;

use std::collections::{HashMap, HashSet};
use std::mem;

use vst3::ComPtr;
use vst3::Steinberg::Vst::ParameterInfo_::ParameterFlags_ as flags;
use vst3::Steinberg::Vst::{
    IEditController, IEditControllerTrait, IUnitInfo, IUnitInfoTrait, ParameterInfo as Info,
    UnitInfo, kNoParamId, kRootUnitId,
};
use vst3::Steinberg::kResultOk;

use crate::vst3::strings::from_utf16;

pub const MAX_PARAMETERS: usize = 20_000;
const MAX_GROUPS: i32 = 10_000;

/// A plug-in parameter. Use the id for automation, since the order can change.
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterInfo {
    pub id: u32,
    /// The part of the plug-in that it belongs to, such as a filter. Can be empty.
    /// Parameters of different parts often have the same title.
    pub group: String,
    pub title: String,
    pub short_title: String,
    pub units: String,
    /// Zero for a continuous parameter, one for a switch.
    pub step_count: u32,
    pub default_normalized: f64,
    pub can_automate: bool,
    pub is_read_only: bool,
    pub is_hidden: bool,
    pub is_list: bool,
    pub is_bypass: bool,
}

pub fn normalized(value: f64) -> Option<f64> {
    value.is_finite().then_some(value.clamp(0.0, 1.0))
}

fn label(field: &[u16]) -> String {
    let mut text = from_utf16(field);
    text.retain(|c| !c.is_control() && c != char::REPLACEMENT_CHARACTER);
    if text.trim().len() == text.len() {
        text
    } else {
        text.trim().to_owned()
    }
}

#[derive(Default)]
pub struct Catalog {
    pub parameters: Vec<ParameterInfo>,
    pub(crate) helpers: HashSet<u32>,
    indices: HashMap<u32, usize>,
}

/// The parts of a plug-in by their numbers.
fn groups(controller: &ComPtr<IEditController>) -> HashMap<i32, String> {
    let Some(units) = controller.cast::<IUnitInfo>() else {
        return HashMap::new();
    };
    // SAFETY: main thread, with a live controller.
    let count = unsafe { units.getUnitCount() };
    let groups = (0..count.min(MAX_GROUPS)).filter_map(|index| {
        // SAFETY: zero initialises every field of this plain C struct.
        let mut info: UnitInfo = unsafe { mem::zeroed() };
        // SAFETY: main thread, the pointer is to a local.
        let result = unsafe { units.getUnitInfo(index, &mut info) };
        // The root is the plug-in itself.
        (result == kResultOk && info.id != kRootUnitId).then(|| (info.id, label(&info.name)))
    });
    groups.collect()
}

pub(crate) fn vst_helper(flags: i32) -> bool {
    flags & flags::kCanAutomate == 0 || flags & flags::kIsProgramChange != 0
}

impl Catalog {
    pub fn from_parameters(parameters: Vec<ParameterInfo>) -> Self {
        let indices = parameters
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id, i))
            .collect();
        Self {
            parameters,
            indices,
            helpers: Default::default(),
        }
    }

    pub fn read(controller: &ComPtr<IEditController>) -> Self {
        let mut catalog = Self::default();
        let groups = groups(controller);
        // SAFETY: main thread, with a live controller.
        let count = unsafe { controller.getParameterCount() };
        for index in 0..count.min(MAX_PARAMETERS as i32) {
            // SAFETY: zero initialises every field of this plain C struct.
            let mut info: Info = unsafe { mem::zeroed() };
            // SAFETY: main thread, the pointer is to a local.
            if unsafe { controller.getParameterInfo(index, &mut info) } != kResultOk
                || info.id == kNoParamId
                || catalog.indices.contains_key(&info.id)
            {
                continue;
            }
            let mut title = label(&info.title);
            if title.is_empty() {
                title = format!("Parameter {}", info.id);
            }
            if vst_helper(info.flags) {
                catalog.helpers.insert(info.id);
            }
            catalog.indices.insert(info.id, catalog.parameters.len());
            catalog.parameters.push(ParameterInfo {
                id: info.id,
                group: groups.get(&info.unitId).cloned().unwrap_or_default(),
                title,
                short_title: label(&info.shortTitle),
                units: label(&info.units),
                step_count: info.stepCount.max(0) as u32,
                default_normalized: normalized(info.defaultNormalizedValue).unwrap_or_default(),
                can_automate: info.flags & flags::kCanAutomate != 0,
                is_read_only: info.flags & flags::kIsReadOnly != 0,
                is_hidden: info.flags & flags::kIsHidden != 0,
                is_list: info.flags & flags::kIsList != 0,
                is_bypass: info.flags & flags::kIsBypass != 0,
            });
        }
        catalog
    }

    pub fn get(&self, id: u32) -> Result<&ParameterInfo, String> {
        self.indices
            .get(&id)
            .map(|&i| &self.parameters[i])
            .ok_or_else(|| format!("Parameter {id} is unavailable. Refresh the parameter list."))
    }
}

pub fn text_of(
    controller: &ComPtr<IEditController>,
    id: u32,
    value: f64,
) -> Result<String, String> {
    let mut field = [0; 128];
    // SAFETY: main thread, the controller fills a String128.
    if unsafe { controller.getParamStringByValue(id, value, &mut field) } == kResultOk {
        let text = label(&field);
        if !text.is_empty() {
            return Ok(text);
        }
    }
    Err("The plug-in cannot display this value. Use the normalized value.".into())
}

pub fn value_of(controller: &ComPtr<IEditController>, id: u32, text: &str) -> Result<f64, String> {
    let mut field = [0; 128];
    for (i, unit) in text.encode_utf16().enumerate() {
        if i >= 127 || unit == 0 {
            return Err("Enter a shorter value without null characters.".into());
        }
        field[i] = unit;
    }
    let mut value = f64::NAN;
    // SAFETY: main thread, a terminated UTF-16 string and a local result.
    if unsafe { controller.getParamValueByString(id, field.as_mut_ptr(), &mut value) } == kResultOk
        && let Some(value) = normalized(value)
    {
        return Ok(value);
    }
    Err("The plug-in could not read this value. Check the format and units.".into())
}
