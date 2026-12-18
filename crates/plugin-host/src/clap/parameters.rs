//! Convert CLAP parameters and labels.

use super::abi::*;
use crate::{MAX_PARAMETERS, ParameterInfo, parameters::Catalog};
use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::rc::Rc;

pub fn label(field: &[c_char]) -> Option<String> {
    let end = field.iter().position(|c| *c == 0)?;
    // SAFETY: c_char and u8 have the same size and alignment.
    let bytes = unsafe { std::slice::from_raw_parts(field.as_ptr().cast(), end) };
    let text = std::str::from_utf8(bytes).ok()?;
    Some(
        // Protocol strings are bounded to 384 UTF-8 bytes.
        text[..text.floor_char_boundary(384)]
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .collect(),
    )
}

#[derive(Clone, Copy)]
pub struct Range {
    min: f64,
    max: f64,
    stepped: bool,
    pub cookie: *mut c_void,
    pub readonly: bool,
}

impl Range {
    pub fn plain(self, n: f64) -> Option<f64> {
        if !(0.0..=1.).contains(&n) {
            return None;
        }
        let v = if n == 1. {
            self.max
        } else {
            self.min + n * (self.max - self.min)
        };
        Some(if self.stepped { v.round() } else { v }.clamp(self.min, self.max))
    }
    pub fn normalized(self, v: f64) -> Option<f64> {
        if v.is_nan() {
            return None;
        }
        // Meters in particular leave their own range.
        let v = v.clamp(self.min, self.max);
        if self.min == self.max {
            return Some(0.);
        }
        let v = if self.stepped {
            v.round().clamp(self.min, self.max)
        } else {
            v
        };
        Some((v - self.min) / (self.max - self.min))
    }
}

pub type Ranges = HashMap<u32, Range>;

#[derive(Default)]
pub struct Parameters {
    pub catalog: Rc<Catalog>,
    pub ranges: Ranges,
}

impl Parameters {
    pub fn read(p: &Plugin) -> Self {
        let Some(params) = p.params() else {
            return Self::default();
        };
        let (Some(count), Some(get)) = (params.count, params.get_info) else {
            return Self::default();
        };
        // SAFETY: initialized plugin, main thread.
        let count = unsafe { count(p) } as usize;
        if count > MAX_PARAMETERS {
            return Self::default();
        }
        let mut parameters = Vec::new();
        let mut ranges = HashMap::new();
        for i in 0..count {
            // SAFETY: plain C output struct. The index is within count.
            let info: ParamInfo = unsafe {
                let mut info = std::mem::zeroed();
                if !get(p, i as u32, &mut info) {
                    continue;
                }
                info
            };
            let id = info.id;
            let has = |flag| info.flags & flag != 0;
            let range = Range {
                min: info.min_value,
                max: info.max_value,
                stepped: has(PARAM_IS_STEPPED),
                readonly: has(PARAM_IS_READONLY),
                cookie: info.cookie,
            };
            let span = range.max - range.min;
            if id == INVALID_ID || ranges.contains_key(&id) || !span.is_finite() || span < 0. {
                continue;
            }
            let Some(default_normalized) = range.normalized(info.default_value) else {
                continue;
            };
            let (Some(mut title), Some(group)) = (label(&info.name), label(&info.module)) else {
                continue;
            };
            if title.is_empty() {
                title = format!("Parameter {id}")
            }
            ranges.insert(id, range);
            parameters.push(ParameterInfo {
                id,
                group,
                short_title: title.clone(),
                title,
                units: String::new(),
                step_count: if range.stepped {
                    span.round() as u32
                } else {
                    0
                },
                default_normalized,
                can_automate: has(PARAM_IS_AUTOMATABLE),
                is_read_only: range.readonly,
                is_hidden: has(PARAM_IS_HIDDEN),
                is_list: has(PARAM_IS_ENUM),
                is_bypass: has(PARAM_IS_BYPASS),
            });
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
            .ok_or_else(|| format!("Parameter {id} is unavailable."))
    }

    pub fn values(&self, p: &Plugin, ids: &[u32]) -> Result<Vec<f64>, String> {
        ids.iter()
            .map(|&id| {
                let range = self.range(id)?;
                let get = p
                    .params()
                    .and_then(|a| a.get_value)
                    .ok_or("No parameter values")?;
                let mut v = f64::NAN;
                // SAFETY: main thread, known id and local result.
                if unsafe { get(p, id, &mut v) }
                    && let Some(n) = range.normalized(v)
                {
                    return Ok(n);
                }
                Err("Invalid parameter value".into())
            })
            .collect()
    }

    pub fn text(&self, p: &Plugin, id: u32, n: f64) -> Result<String, String> {
        let v = self.range(id)?.plain(n).ok_or("Invalid parameter value")?;
        let mut buf = [0; 1024];
        if let Some(convert) = p.params().and_then(|a| a.value_to_text)
            // SAFETY: local buffer has the stated size.
            && unsafe { convert(p, id, v, buf.as_mut_ptr(), buf.len() as u32) }
            && let Some(text) = label(&buf).filter(|s| !s.is_empty())
        {
            return Ok(text);
        }
        Err("The plug-in cannot display this value.".into())
    }

    pub fn parse(&self, p: &Plugin, id: u32, text: &str) -> Result<f64, String> {
        let range = self.range(id)?;
        let mut v = f64::NAN;
        if let Some(convert) = p.params().and_then(|a| a.text_to_value)
            && let Ok(text) = CString::new(text)
            // SAFETY: terminated text and local result.
            && unsafe { convert(p, id, text.as_ptr(), &mut v) }
            && let Some(n) = range.normalized(v)
        {
            return Ok(n);
        }
        Err("The plug-in could not read this value.".into())
    }
}
