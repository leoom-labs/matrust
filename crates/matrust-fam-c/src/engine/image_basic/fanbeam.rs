//! Clean-room fan geometry: Kak & Slaney (1988), ch. 3, especially 3.4.
//! Public MathWorks fanbeam/fan2para documentation supplies the API only.
//! With a source at (-D sin beta, D cos beta), theta=beta+gamma,
//! t=D sin gamma. Line detector coordinates are D tan gamma, on x'.
//! The private parallel projector splits each pixel into four quarter pixels
//! and linearly deposits them on integer t bins, then rebins at 1-degree views.
//! It is deliberately not an additional public radon builtin.
use super::{Kind, admit, image, numbers, poll, text};
use crate::array::{InterpolationMethod, interpolate_vectors};
use crate::engine::{Engine, Value, limits};
use crate::{Matrix, NumericClass, Result};

const MAX_WORK: usize = 256_000_000;
const MAX_AXIS: usize = 1_000_000;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Method {
    Nearest,
    Linear,
    Spline,
    Pchip,
    V5cubic,
}
struct Options {
    line: bool,
    fan_step: f64,
    sensor_step: f64,
    minimal: bool,
    cycle: bool,
    para_step: Option<f64>,
    para_sensor: Option<f64>,
    method: Method,
    sensor_set: bool,
    fan_set: bool,
    filter: Value,
    scale: Value,
    output_size: Value,
    interp: Value,
}
fn positive(name: &str, label: &str, value: &Value) -> Result<f64> {
    if value.dims().iter().any(|&n| n != 1) {
        return Err(format!("{name}: {label} must be a positive finite scalar"));
    }
    let a = numbers(value)
        .ok_or_else(|| format!("{name}: {label} must be a positive finite scalar"))?;
    if a.len() != 1 || !a[0].is_finite() || a[0] <= 0. {
        return Err(format!("{name}: {label} must be a positive finite scalar"));
    }
    Ok(a[0])
}
fn options(engine: &Engine, name: &str, args: &[Value]) -> Result<Options> {
    if args.len() < 2 {
        return Err(format!(
            "{name}: not enough input arguments; expected data and D"
        ));
    }
    if !(args.len() - 2).is_multiple_of(2) {
        return Err(format!("{name}: options must be name-value pairs"));
    }
    let mut o = Options {
        line: false,
        fan_step: 1.,
        sensor_step: 1.,
        minimal: false,
        cycle: false,
        para_step: None,
        para_sensor: None,
        method: Method::Linear,
        sensor_set: false,
        fan_set: false,
        filter: Value::Text("Ram-Lak".into()),
        scale: Value::Matrix(Matrix::scalar(1.)),
        output_size: Value::Matrix(Matrix::from_column_vec(0, 0, vec![])?),
        interp: Value::Text("linear".into()),
    };
    for pair in args[2..].as_chunks::<2>().0 {
        let key =
            text(engine, &pair[0]).ok_or_else(|| format!("{name}: option name must be text"))?;
        let choice = |allowed: &[&str]| -> Result<String> {
            let value = text(engine, &pair[1])
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !allowed.contains(&value.as_str()) {
                return Err(format!("{name}: {key} must be {}", allowed.join(" or ")));
            }
            Ok(value)
        };
        match key.to_ascii_lowercase().as_str() {
            "fanrotationincrement" => {
                o.fan_step = positive(name, &key, &pair[1])?;
                o.fan_set = true;
            }
            "fansensorspacing" => {
                o.sensor_step = positive(name, &key, &pair[1])?;
                o.sensor_set = true;
            }
            "fansensorgeometry" => o.line = choice(&["arc", "line"])? == "line",
            "fancoverage" if name != "fanbeam" => {
                o.minimal = choice(&["cycle", "minimal"])? == "minimal"
            }
            "parallelcoverage" if name == "fan2para" || name == "para2fan" => {
                o.cycle = choice(&["halfcycle", "cycle"])? == "cycle"
            }
            "parallelrotationincrement" if name == "fan2para" || name == "para2fan" => {
                o.para_step = Some(positive(name, &key, &pair[1])?)
            }
            "parallelsensorspacing" if name == "fan2para" || name == "para2fan" => {
                o.para_sensor = Some(positive(name, &key, &pair[1])?)
            }
            "interpolation" if name != "fanbeam" => {
                o.interp = pair[1].clone();
                o.method =
                    match choice(&["nearest", "linear", "spline", "pchip", "v5cubic"])?.as_str() {
                        "nearest" => Method::Nearest,
                        "linear" => Method::Linear,
                        "spline" => Method::Spline,
                        "pchip" => Method::Pchip,
                        _ => Method::V5cubic,
                    };
            }
            "filter" if name == "ifanbeam" => o.filter = pair[1].clone(),
            "frequencyscaling" if name == "ifanbeam" => o.scale = pair[1].clone(),
            "outputsize" if name == "ifanbeam" => o.output_size = pair[1].clone(),
            _ => return Err(format!("{name}: unknown option '{key}'")),
        }
    }
    if o.fan_step > 360. {
        return Err(format!(
            "{name}: FanRotationIncrement must be at most 360 degrees"
        ));
    }
    Ok(o)
}
fn axis_count(name: &str, n: f64) -> Result<usize> {
    if !n.is_finite() || n < 1. || n > MAX_AXIS as f64 {
        return Err(format!(
            "{name}: sampling exceeds the {MAX_AXIS}-element axis limit"
        ));
    }
    Ok(n as usize)
}
fn angles(name: &str, span: f64, step: f64) -> Result<Vec<f64>> {
    let n = axis_count(name, (span / step + 1e-12).floor().max(1.))?;
    Ok((0..n).map(|i| i as f64 * step).collect())
}
fn budget(engine: &Engine, name: &str, elements: usize, work: usize) -> Result<()> {
    if elements.saturating_mul(8) > limits::memory_bytes(&engine.limits) {
        return Err(limits::memory_error(
            &format!("{name}: projection workspace"),
            &engine.limits,
        ));
    }
    if work > MAX_WORK {
        return Err(format!(
            "{name}: projection exceeds the {MAX_WORK}-sample work limit"
        ));
    }
    Ok(())
}
/// Shared entry for all one-, two- and three-output forms.
pub(in crate::engine) fn call(
    engine: &Engine,
    name: &str,
    args: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    engine.check_cancel()?;
    if name == "ifanbeam" && count > 2 {
        return Err("ifanbeam: at most two output arguments are supported".into());
    }
    if count > 3 {
        return Err(format!(
            "{name}: at most three output arguments are supported"
        ));
    }
    let mut o = options(engine, name, args)?;
    let d = positive(name, "D", &args[1])?;
    if args[0].ndims() != 2 || args[0].dims().contains(&0) {
        return Err(format!("{name}: input must be a nonempty 2-D matrix"));
    }
    let dims = args[0].dims();
    // Admit the source copy before image() converts typed/logical storage.
    budget(
        engine,
        name,
        dims[0]
            .saturating_mul(dims[1])
            .saturating_add(8 * (dims[0] + dims[1])),
        0,
    )?;
    if name == "ifanbeam" {
        let filter = text(engine, &o.filter)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ![
            "ram-lak",
            "shepp-logan",
            "cosine",
            "hamming",
            "hann",
            "none",
        ]
        .contains(&filter.as_str())
        {
            return Err("ifanbeam: invalid filter".into());
        }
        let scale = positive(name, "frequency scaling", &o.scale)?;
        if scale > 1. {
            return Err("ifanbeam: frequency scaling must be in (0,1]".into());
        }
        if !o.output_size.dims().contains(&0) {
            let size = positive(name, "output size", &o.output_size)?;
            if size.fract() != 0. || size > 1_000_000. {
                return Err("ifanbeam: output size must be a positive integer".into());
            }
        }
        // iradon assumes a unit-spaced detector centered on index floor((n-1)/2).
        // fan2para's sampling begins at the first fan sensor, which need not be
        // an integer offset from zero; resample it onto a centered pixel grid.
        o.para_sensor = Some(1.);
        o.para_step = Some(180. / (180. / o.fan_step).ceil().max(1.));
        let (p, pos, theta) = rebin(engine, &args[0], d, &o)?;
        let half = (-pos[0]).min(pos[pos.len() - 1]).floor().max(0.) as usize;
        let n = half.saturating_mul(2).saturating_add(1);
        if n < 2 {
            return Err("ifanbeam: at least two parallel projection samples are required".into());
        }
        let ncol = theta.len();
        budget(
            engine,
            name,
            p.data().len().saturating_add(n.saturating_mul(ncol)),
            n.saturating_mul(ncol),
        )?;
        let q: Vec<f64> = (0..n).map(|i| i as f64 - half as f64).collect();
        let mut centered = Vec::with_capacity(n * ncol);
        for col in p.data().chunks_exact(pos.len()) {
            engine.check_cancel()?;
            centered.extend(interpolate(engine, &pos, col, &q, o.method)?);
        }
        let a = vec![
            Value::Matrix(Matrix::from_column_vec(n, ncol, centered)?),
            Value::Matrix(Matrix::from_column_vec(1, theta.len(), theta)?),
            o.interp,
            o.filter,
            o.scale,
            o.output_size,
        ];
        return super::radon::call(engine, "iradon", &a, count);
    }
    if name == "para2fan" {
        if !o.fan_set {
            o.fan_step = o
                .para_step
                .unwrap_or((if o.cycle { 360. } else { 180. }) / dims[1] as f64);
        }
        if !o.sensor_set {
            let ratio = o.para_sensor.unwrap_or(1.) / d;
            if ratio > 1. {
                return Err("para2fan: D must be at least ParallelSensorSpacing".into());
            }
            o.sensor_step = if o.line {
                d * ratio.asin()
            } else {
                ratio.asin().to_degrees()
            };
        }
    }
    let (data, pos, rot) = if name == "fanbeam" {
        project(engine, &args[0], d, &o)?
    } else if name == "para2fan" {
        reverse_rebin(engine, &args[0], d, &o)?
    } else {
        rebin(engine, &args[0], d, &o)?
    };
    engine.check_cancel()?;
    let mut outputs = vec![Value::Matrix(data)];
    if count > 1 {
        outputs.push(Value::Matrix(Matrix::from_column_vec(pos.len(), 1, pos)?));
    }
    if count > 2 {
        outputs.push(Value::Matrix(Matrix::from_column_vec(1, rot.len(), rot)?));
    }
    Ok(outputs)
}
fn project(
    engine: &Engine,
    input: &Value,
    d: f64,
    o: &Options,
) -> Result<(Matrix, Vec<f64>, Vec<f64>)> {
    let name = "fanbeam";
    let dims = input.dims();
    let (h, w) = (dims[0], dims[1]);
    let (cy, cx) = ((h - 1) / 2, (w - 1) / 2);
    // Pixel footprints, including the half pixel border, around the documented
    // floor((size(I)+1)/2) centre. Even images are intentionally asymmetric.
    let hy = (cy.max(h - 1 - cy)) as f64 + 0.5;
    let hx = (cx.max(w - 1 - cx)) as f64 + 0.5;
    let radius = hx.hypot(hy);
    if d <= radius {
        return Err(
            "fanbeam: D is too small; the source must be outside the image at every rotation angle"
                .into(),
        );
    }
    let spread = (radius / d).asin();
    let extent = if o.line {
        d * spread.tan()
    } else {
        spread.to_degrees()
    };
    let half = axis_count(name, (extent / o.sensor_step).ceil().max(1.))?;
    let ns = half
        .checked_mul(2)
        .and_then(|n| n.checked_add(1))
        .ok_or("fanbeam: sensor count overflows")?;
    axis_count(name, ns as f64)?;
    let na = axis_count(name, (360. / o.fan_step + 1e-12).floor().max(1.))?;
    admit(name, ns, na, 1)?;
    let radial_half = radius.ceil() as usize + 1;
    let nr = 2 * radial_half + 1;
    let output = ns.saturating_mul(na);
    budget(
        engine,
        name,
        h.saturating_mul(w)
            .saturating_add(nr.saturating_mul(180))
            .saturating_add(output)
            .saturating_add(8 * (ns + na)),
        h.saturating_mul(w)
            .saturating_mul(720)
            .saturating_add(output),
    )?;
    let rot = angles(name, 360., o.fan_step)?;
    let pos: Vec<f64> = (0..ns)
        .map(|i| (i as f64 - half as f64) * o.sensor_step)
        .collect();
    let gamma: Vec<f64> = pos
        .iter()
        .map(|&s| {
            if o.line {
                (s / d).atan().to_degrees()
            } else {
                s
            }
        })
        .collect();
    if gamma.iter().any(|g| g.abs() >= 90.) {
        return Err(
            "fanbeam: FanSensorSpacing places an arc sensor at or beyond 90 degrees".into(),
        );
    }
    let img = image(engine, name, input)?;
    if img.data.iter().any(|x| !x.is_finite()) {
        return Err("fanbeam: input samples must be finite".into());
    }
    let mut parallel = vec![0.; nr * 180];
    for a in 0..180 {
        engine.check_cancel()?;
        let (sin, cos) = (a as f64).to_radians().sin_cos();
        let lane = &mut parallel[a * nr..(a + 1) * nr];
        for c in 0..w {
            for r in 0..h {
                let k = c * h + r;
                poll(engine, k)?;
                let value = img.data[k] * 0.25;
                if value == 0. {
                    continue;
                }
                for dx in [-0.25, 0.25] {
                    for dy in [-0.25, 0.25] {
                        let t = (c as f64 - cx as f64 + dx) * cos
                            + (cy as f64 - r as f64 + dy) * sin
                            + radial_half as f64;
                        let j = t.floor() as usize;
                        let f = t - j as f64;
                        lane[j] += value * (1. - f);
                        lane[j + 1] += value * f;
                    }
                }
            }
        }
    }
    let mut out = vec![0.; output];
    for (a, &beta) in rot.iter().enumerate() {
        for (s, &g) in gamma.iter().enumerate() {
            poll(engine, a * ns + s)?;
            let theta = (beta + g).rem_euclid(360.);
            let t = d * g.to_radians().sin();
            let lo = theta.floor() as usize;
            let f = theta - lo as f64;
            let sample = |view: usize| {
                let view = view % 360;
                let signed = if view >= 180 { -t } else { t };
                let q = signed + radial_half as f64;
                if q < 0. || q >= (nr - 1) as f64 {
                    return 0.;
                }
                let j = q.floor() as usize;
                let wgt = q - j as f64;
                let lane = &parallel[(view % 180) * nr..];
                lane[j] * (1. - wgt) + lane[j + 1] * wgt
            };
            out[a * ns + s] = sample(lo) * (1. - f) + sample(lo + 1) * f;
        }
    }
    Ok((Matrix::from_column_vec(ns, rot.len(), out)?, pos, rot))
}
fn rebin(
    engine: &Engine,
    input: &Value,
    d: f64,
    o: &Options,
) -> Result<(Matrix, Vec<f64>, Vec<f64>)> {
    let name = "fan2para";
    let dims = input.dims();
    let (ns, na) = (dims[0], dims[1]);
    if ns < 2 || na < 2 {
        return Err("fan2para: at least two sensors and two rotation angles are required".into());
    }
    axis_count(name, ns as f64)?;
    axis_count(name, na as f64)?;
    let centre = (ns - 1) / 2; // ceil(size(F,1)/2), converted to zero-based.
    let gamma: Vec<f64> = (0..ns)
        .map(|i| {
            let s = (i as f64 - centre as f64) * o.sensor_step;
            if o.line {
                (s / d).atan().to_degrees()
            } else {
                s
            }
        })
        .collect();
    if gamma.iter().any(|g| !g.is_finite() || g.abs() >= 90.) {
        return Err(
            "fan2para: fan sensor angles must be strictly between -90 and 90 degrees".into(),
        );
    }
    let spread = gamma[0].abs().max(gamma[ns - 1].abs());
    if o.minimal {
        let required = 180. + 2. * spread;
        if (na - 1) as f64 * o.fan_step + 1e-9 < required || (na - 1) as f64 * o.fan_step >= 360. {
            return Err("fan2para: minimal coverage must span at least 180 degrees plus twice the largest fan angle, and less than 360 degrees".into());
        }
    } else if axis_count(name, (360. / o.fan_step + 1e-12).floor().max(1.))? != na {
        return Err(
            "fan2para: cycle coverage columns must match FanRotationIncrement over [0,360)".into(),
        );
    }
    let step = o.para_step.unwrap_or(o.fan_step);
    let turns = 180. / step;
    if turns < 1. || !turns.is_finite() || (turns - turns.round()).abs() > 1e-10 * turns.max(1.) {
        return Err("fan2para: ParallelRotationIncrement must divide 180 degrees exactly".into());
    }
    let span = if o.cycle { 360. } else { 180. };
    let nrot = axis_count(name, (span / step + 1e-12).floor().max(1.))?;
    let ts: Vec<f64> = gamma.iter().map(|g| d * g.to_radians().sin()).collect();
    let spacing = o.para_sensor.unwrap_or_else(|| {
        ts.windows(2)
            .map(|p| p[1] - p[0])
            .fold(f64::INFINITY, f64::min)
    });
    if !spacing.is_finite() || spacing <= 0. {
        return Err("fan2para: sensor spacing is too small or large to represent".into());
    }
    let nt = axis_count(name, ((ts[ns - 1] - ts[0]) / spacing + 1e-10).floor() + 1.)?;
    admit(name, nt, nrot, 1)?;
    let input_n = ns.saturating_mul(na);
    let lanes = nt.saturating_mul(na);
    let output_n = nt.saturating_mul(nrot);
    budget(
        engine,
        name,
        input_n
            .saturating_add(lanes.saturating_mul(2))
            .saturating_add(output_n)
            .saturating_add(32 * (ns + na + nt + nrot)),
        input_n
            .saturating_add(lanes.saturating_mul(2))
            .saturating_add(output_n.saturating_mul(2)),
    )?;
    let rot = angles(name, span, step)?;
    let img = image(engine, name, input)?;
    if !matches!(img.kind, Kind::Double | Kind::Typed(NumericClass::Single)) {
        return Err("fan2para: projection data must be double or single".into());
    }
    if img.data.iter().any(|x| !x.is_finite()) {
        return Err("fan2para: projection samples must be finite".into());
    }
    let pos: Vec<f64> = (0..nt).map(|i| ts[0] + i as f64 * spacing).collect();
    let queries: Vec<f64> = pos
        .iter()
        .map(|t| (t / d).clamp(-1., 1.).asin().to_degrees())
        .collect();
    let negative: Vec<f64> = queries.iter().map(|g| -g).collect();
    let mut plus = vec![0.; lanes];
    let mut minus = vec![0.; lanes];
    for a in 0..na {
        engine.check_cancel()?;
        let col = &img.data[a * ns..(a + 1) * ns];
        let p = interpolate(engine, &gamma, col, &queries, o.method)?;
        let m = interpolate(engine, &gamma, col, &negative, o.method)?;
        for i in 0..nt {
            plus[i * na + a] = p[i];
            minus[i * na + a] = m[i];
        }
    }
    let mut out = vec![0.; output_n];
    for i in 0..nt {
        engine.check_cancel()?;
        let qa: Vec<f64> = rot
            .iter()
            .map(|t| (t - queries[i]).rem_euclid(360.))
            .collect();
        let qb: Vec<f64> = rot
            .iter()
            .map(|t| (t + 180. + queries[i]).rem_euclid(360.))
            .collect();
        let a = angular(engine, &plus[i * na..(i + 1) * na], &qa, o)?;
        let b = angular(engine, &minus[i * na..(i + 1) * na], &qb, o)?;
        for j in 0..rot.len() {
            out[j * nt + i] = match (a[j].is_finite(), b[j].is_finite()) {
                (true, true) => 0.5 * a[j] + 0.5 * b[j],
                (true, false) => a[j],
                (false, true) => b[j],
                _ => return Err("fan2para: fan coverage leaves a parallel ray unsampled".into()),
            };
        }
    }
    Ok((Matrix::from_column_vec(nt, rot.len(), out)?, pos, rot))
}
// Inverse ray mapping t = D sin(gamma), theta = beta + gamma.
fn reverse_rebin(
    e: &Engine,
    input: &Value,
    d: f64,
    o: &Options,
) -> Result<(Matrix, Vec<f64>, Vec<f64>)> {
    let name = "para2fan";
    let dims = input.dims();
    let (ns, na) = (dims[0], dims[1]);
    if ns < 2 || na < 2 {
        return Err("para2fan: at least two sensors and angles are required".into());
    }
    let spacing = o.para_sensor.unwrap_or(1.);
    let centre = (ns - 1) / 2;
    let radius = (centre.min(ns - 1 - centre) as f64) * spacing;
    if d < spacing * (ns - 1) as f64 / 2. {
        return Err("para2fan: D is too small for parallel sensors".into());
    }
    let gamma_max = (radius / d).clamp(0., 1.).asin();
    let extent = if o.line {
        d * gamma_max.tan()
    } else {
        gamma_max.to_degrees()
    };
    let half = axis_count(name, (extent / o.sensor_step + 1e-10).floor().max(1.))?;
    let nf = half
        .checked_mul(2)
        .and_then(|x| x.checked_add(1))
        .ok_or("para2fan: size overflow")?;
    axis_count(name, nf as f64)?;
    let span = if o.cycle { 360. } else { 180. };
    let step = o.para_step.unwrap_or(span / na as f64);
    if (step * na as f64 - span).abs() > 1e-8 * span {
        return Err(
            "para2fan: parallel coverage columns must match ParallelRotationIncrement".into(),
        );
    }
    if !o.minimal && (360. / o.fan_step - (360. / o.fan_step).round()).abs() > 1e-9 {
        return Err("para2fan: FanRotationIncrement must divide 360 degrees".into());
    }
    let fan_span = if o.minimal {
        180. + 2. * gamma_max.to_degrees() + o.fan_step
    } else {
        360.
    };
    let rot = angles(name, fan_span, o.fan_step)?;
    admit(name, nf, rot.len(), 1)?;
    budget(
        e,
        name,
        ns.saturating_mul(na)
            .saturating_add(nf.saturating_mul(rot.len()))
            .saturating_add(32 * (ns + na + nf + rot.len())),
        nf.saturating_mul(rot.len())
            .saturating_mul(ns.saturating_add(na)),
    )?;
    let img = image(e, name, input)?;
    if !matches!(img.kind, Kind::Double | Kind::Typed(NumericClass::Single)) {
        return Err("para2fan: projection data must be double or single".into());
    }
    if img.data.iter().any(|x| !x.is_finite()) {
        return Err("para2fan: projection samples must be finite".into());
    }
    let pos: Vec<f64> = (0..nf)
        .map(|i| (i as f64 - half as f64) * o.sensor_step)
        .collect();
    let sensors: Vec<f64> = (0..ns)
        .map(|i| (i as f64 - centre as f64) * spacing)
        .collect();
    let mut out = vec![0.; nf * rot.len()];
    // Interpolate angularly with periodic extension and the half-cycle sign reversal.
    let pad = na.min(3);
    let ax: Vec<f64> = (0..na + 2 * pad)
        .map(|i| (i as f64 - pad as f64) * step)
        .collect();
    // A sensor's interpolated projections depend only on the half-turn
    // parity. Group the angular queries by parity and prepare each lane once.
    // Scratch stays linear in the axes, within the budget above.
    let mut indices = Vec::with_capacity(rot.len());
    let mut queries = Vec::with_capacity(rot.len());
    let mut lane = Vec::with_capacity(ax.len());
    for (i, &s) in pos.iter().enumerate() {
        e.check_cancel()?;
        let g = if o.line {
            (s / d).atan()
        } else {
            s.to_radians()
        };
        let t = d * g.sin();
        for flip in [false, true] {
            if flip && o.cycle {
                break;
            }
            indices.clear();
            queries.clear();
            for (j, &beta) in rot.iter().enumerate() {
                poll(e, j)?;
                let raw = beta + g.to_degrees();
                let reversed = !o.cycle && (raw / 180.).floor().rem_euclid(2.) >= 1.;
                if reversed == flip {
                    let a = raw.rem_euclid(span);
                    indices.push(j);
                    queries.push(if a >= span - 1e-11 { 0. } else { a });
                }
            }
            if queries.is_empty() {
                continue;
            }
            lane.clear();
            for k in 0..ax.len() {
                let index = k as isize - pad as isize;
                let turn = index.div_euclid(na as isize);
                let col = index.rem_euclid(na as isize) as usize;
                let rev = flip ^ (!o.cycle && turn.rem_euclid(2) != 0);
                let query = if rev { -t } else { t };
                let val = interpolate(
                    e,
                    &sensors,
                    &img.data[col * ns..(col + 1) * ns],
                    &[query],
                    o.method,
                )?[0];
                lane.push(if val.is_finite() { val } else { 0. });
            }
            let values = interpolate(e, &ax, &lane, &queries, o.method)?;
            for (k, (&j, value)) in indices.iter().zip(values).enumerate() {
                poll(e, k)?;
                out[j * nf + i] = value;
            }
        }
    }
    Ok((Matrix::from_column_vec(nf, rot.len(), out)?, pos, rot))
}
fn angular(engine: &Engine, y: &[f64], q: &[f64], o: &Options) -> Result<Vec<f64>> {
    if y.iter().any(|v| v.is_nan()) {
        return Ok(vec![f64::NAN; q.len()]);
    }
    let n = y.len();
    let pad = if o.minimal { 0 } else { n.min(3) };
    let mut x = Vec::with_capacity(n + 2 * pad);
    let mut values = Vec::with_capacity(n + 2 * pad);
    for (i, &v) in y.iter().enumerate().skip(n - pad) {
        x.push(i as f64 * o.fan_step - 360.);
        values.push(v);
    }
    for (i, &v) in y.iter().enumerate() {
        x.push(i as f64 * o.fan_step);
        values.push(v);
    }
    for (i, &v) in y.iter().take(pad).enumerate() {
        x.push(i as f64 * o.fan_step + 360.);
        values.push(v);
    }
    interpolate(engine, &x, &values, q, o.method)
}
/// Use the existing bounded interp1 kernels where available. Cubic variants
/// are local so no interp1 API or behaviour changes are needed.
pub(super) fn interpolate(
    engine: &Engine,
    x: &[f64],
    y: &[f64],
    q: &[f64],
    method: Method,
) -> Result<Vec<f64>> {
    engine.check_cancel()?;
    // Trigonometric round trips can miss an exact end sensor by a few ulps.
    // Snap only those end queries; genuinely outside rays remain unavailable.
    let snapped: Vec<f64> = q
        .iter()
        .map(|&v| {
            if (v - x[0]).abs() < 1e-11 {
                x[0]
            } else if (v - x[x.len() - 1]).abs() < 1e-11 {
                x[x.len() - 1]
            } else {
                v
            }
        })
        .collect();
    let q = snapped.as_slice();
    if matches!(method, Method::Nearest | Method::Linear) {
        let xm = Matrix::from_column_slice(x.len(), 1, x)?;
        let ym = Matrix::from_column_slice(y.len(), 1, y)?;
        let qm = Matrix::from_column_slice(q.len(), 1, q)?;
        let method = if method == Method::Nearest {
            InterpolationMethod::Nearest
        } else {
            InterpolationMethod::Linear
        };
        return Ok(
            interpolate_vectors(&xm, &ym, &qm, method, f64::NAN, &engine.cancel)?
                .data()
                .to_vec(),
        );
    }
    let n = x.len();
    let uniform = x
        .windows(2)
        .all(|p| ((p[1] - p[0]) / (x[1] - x[0]) - 1.).abs() < 1e-10);
    let slopes = if method == Method::Pchip {
        Some(pchip(engine, x, y)?)
    } else {
        None
    };
    let second = if method == Method::Spline || (method == Method::V5cubic && !uniform) {
        Some(spline(engine, x, y)?)
    } else {
        None
    };
    let mut result = Vec::with_capacity(q.len());
    for (qi, &v) in q.iter().enumerate() {
        poll(engine, qi)?;
        if v < x[0] || v > x[n - 1] {
            result.push(f64::NAN);
            continue;
        }
        let k = x.partition_point(|&a| a <= v).saturating_sub(1).min(n - 2);
        let h = x[k + 1] - x[k];
        let t = (v - x[k]) / h;
        let value = if let Some(s) = &slopes {
            let delta = (y[k + 1] - y[k]) / h;
            y[k] + h
                * t
                * (s[k]
                    + t * ((3. * delta - 2. * s[k] - s[k + 1])
                        + t * (s[k] + s[k + 1] - 2. * delta)))
        } else if let Some(m) = &second {
            (1. - t) * y[k]
                + t * y[k + 1]
                + h * h / 6. * (((1. - t).powi(3) - (1. - t)) * m[k] + (t.powi(3) - t) * m[k + 1])
        } else if n == 2 {
            (1. - t) * y[k] + t * y[k + 1]
        } else {
            // Keys cubic convolution a=-1/2, quadratic continuation at ends.
            let a = if k == 0 {
                3. * y[0] - 3. * y[1] + y[2]
            } else {
                y[k - 1]
            };
            let b = y[k];
            let c = y[k + 1];
            let d = if k + 2 == n {
                3. * y[n - 1] - 3. * y[n - 2] + y[n - 3]
            } else {
                y[k + 2]
            };
            b + 0.5 * t * (c - a + t * (2. * a - 5. * b + 4. * c - d + t * (3. * (b - c) + d - a)))
        };
        result.push(value);
    }
    Ok(result)
}
fn pchip(engine: &Engine, x: &[f64], y: &[f64]) -> Result<Vec<f64>> {
    let n = x.len();
    let h: Vec<f64> = x.windows(2).map(|p| p[1] - p[0]).collect();
    let d: Vec<f64> = y
        .windows(2)
        .zip(&h)
        .map(|(p, h)| (p[1] - p[0]) / h)
        .collect();
    if n == 2 {
        return Ok(vec![d[0]; 2]);
    }
    let mut s = vec![0.; n];
    for i in 1..n - 1 {
        poll(engine, i)?;
        if d[i - 1] * d[i] > 0. {
            let w1 = 2. * h[i] + h[i - 1];
            let w2 = h[i] + 2. * h[i - 1];
            s[i] = (w1 + w2) / (w1 / d[i - 1] + w2 / d[i]);
        }
    }
    let end = |h0: f64, h1: f64, d0: f64, d1: f64| {
        let v = ((2. * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
        if v * d0 <= 0. {
            0.
        } else if d0 * d1 <= 0. && v.abs() > 3. * d0.abs() {
            3. * d0
        } else {
            v
        }
    };
    s[0] = end(h[0], h[1], d[0], d[1]);
    s[n - 1] = end(h[n - 2], h[n - 3], d[n - 2], d[n - 3]);
    Ok(s)
}
/// Not-a-knot second derivatives; eliminate the two boundary values to get
/// an (n-2) tridiagonal system. de Boor, A Practical Guide to Splines, ch. IV.
fn spline(engine: &Engine, x: &[f64], y: &[f64]) -> Result<Vec<f64>> {
    let n = x.len();
    if n == 2 {
        return Ok(vec![0.; 2]);
    }
    let h: Vec<f64> = x.windows(2).map(|p| p[1] - p[0]).collect();
    let d: Vec<f64> = y
        .windows(2)
        .zip(&h)
        .map(|(p, h)| (p[1] - p[0]) / h)
        .collect();
    if n == 3 {
        return Ok(vec![2. * (d[1] - d[0]) / (h[0] + h[1]); 3]);
    }
    let m = n - 2;
    let mut low = vec![0.; m];
    let mut diag = vec![0.; m];
    let mut up = vec![0.; m];
    let mut rhs = vec![0.; m];
    for j in 0..m {
        poll(engine, j)?;
        let i = j + 1;
        low[j] = h[i - 1];
        diag[j] = 2. * (h[i - 1] + h[i]);
        up[j] = h[i];
        rhs[j] = 6. * (d[i] - d[i - 1]);
    }
    diag[0] += h[0] * (h[0] + h[1]) / h[1];
    up[0] -= h[0] * h[0] / h[1];
    diag[m - 1] += h[n - 2] * (h[n - 2] + h[n - 3]) / h[n - 3];
    low[m - 1] -= h[n - 2] * h[n - 2] / h[n - 3];
    for i in 1..m {
        poll(engine, i)?;
        let f = low[i] / diag[i - 1];
        diag[i] -= f * up[i - 1];
        rhs[i] -= f * rhs[i - 1];
    }
    let mut out = vec![0.; n];
    out[n - 2] = rhs[m - 1] / diag[m - 1];
    for j in (0..m - 1).rev() {
        poll(engine, j)?;
        out[j + 1] = (rhs[j] - up[j] * out[j + 2]) / diag[j];
    }
    out[0] = ((h[0] + h[1]) * out[1] - h[0] * out[2]) / h[1];
    out[n - 1] = ((h[n - 2] + h[n - 3]) * out[n - 2] - h[n - 2] * out[n - 3]) / h[n - 3];
    Ok(out)
}
