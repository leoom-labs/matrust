//! The titles, axis names and units of the control plots, in one place. A
//! model has no time unit of its own: its time is in seconds and its
//! frequencies are in rad/s.

pub(in crate::engine) struct Names {
    pub title: &'static str,
    pub x: &'static str,
    pub y: &'static str,
}

const TIME: &str = "Time (seconds)";
const FREQUENCY: &str = "Frequency (rad/s)";
const REAL: &str = "Real Axis";
const IMAGINARY: &str = "Imaginary Axis";
/// The lower axes of a Bode diagram.
pub(super) const PHASE: &str = "Phase (deg)";

/// The names of the plot that `command` draws.
pub(in crate::engine) fn names(command: &str) -> Names {
    let (title, x, y) = match command {
        "step" => ("Step Response", TIME, "Amplitude"),
        "impulse" => ("Impulse Response", TIME, "Amplitude"),
        "initial" => ("Response to Initial Conditions", TIME, "Amplitude"),
        "lsim" => ("Linear Simulation Results", TIME, "Amplitude"),
        "bode" | "margin" => ("Bode Diagram", FREQUENCY, "Magnitude (dB)"),
        "nyquist" => ("Nyquist Diagram", REAL, IMAGINARY),
        "nichols" => (
            "Nichols Chart",
            "Open-Loop Phase (deg)",
            "Open-Loop Gain (dB)",
        ),
        "sigma" => ("Singular Values", FREQUENCY, "Singular Values (dB)"),
        "pzmap" => ("Pole-Zero Map", REAL, IMAGINARY),
        "rlocus" => ("Root Locus", REAL, IMAGINARY),
        _ => ("", "", ""),
    };
    Names { title, x, y }
}

/// A margin and where it is, for the title of `margin`: three significant
/// digits, "Inf" alone where the curve has no such crossing.
pub(super) fn margin(name: &str, value: f64, unit: &str, frequency: f64) -> String {
    if value.is_finite() {
        format!(
            "{name} = {} {unit} (at {} rad/s)",
            three(value),
            three(frequency)
        )
    } else {
        format!("{name} = Inf")
    }
}

/// Three significant digits, as `%.3g` writes them.
fn three(v: f64) -> String {
    if v == 0. || !v.is_finite() {
        return format!("{v}");
    }
    // Rounded first: 9.996 is "10", not "10.0".
    let text = format!("{v:.2e}");
    let (digits, power) = text.split_once('e').unwrap();
    let power: i32 = power.parse().unwrap();
    let trim = |s: &str| {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            s.to_owned()
        }
    };
    if (-4..3).contains(&power) {
        trim(&format!("{v:.*}", (2 - power) as usize))
    } else {
        format!("{}e{power:+03}", trim(digits))
    }
}
