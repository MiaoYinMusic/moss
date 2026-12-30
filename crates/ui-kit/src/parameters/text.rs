//! Display and entry of parameter times.

/// Display a time given in milliseconds, using seconds once it rounds to 1000 ms.
pub fn ms(ms: f64) -> String {
    let seconds = ms.abs() >= 999.5;
    let rounded = if seconds {
        (ms / 10.).round() / 100.
    } else if ms.abs() >= 100. {
        ms.round()
    } else {
        (ms * 10.).round() / 10.
    };
    let length = if rounded == 0. { 0. } else { rounded };
    let length = length.to_string().replace('-', "−");
    if seconds {
        crate::t!("{length} s", length)
    } else {
        crate::t!("{length} ms", length)
    }
}

/// Read a finite time in milliseconds, with an optional unit.
pub fn read_ms(text: &str) -> Option<f64> {
    let text = text.trim().to_ascii_lowercase().replace('−', "-");
    let (number, scale) = if let Some(number) = text.strip_suffix("ms") {
        (number, 1.)
    } else if let Some(number) = text.strip_suffix('s') {
        (number, 1000.)
    } else {
        (text.as_str(), 1.)
    };
    let value = number.trim_end().parse::<f64>().ok()? * scale;
    value.is_finite().then_some(value)
}
