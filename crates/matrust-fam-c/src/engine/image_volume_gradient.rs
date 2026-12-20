//! 3-D directional gradients and volume edges.
//!
//! Behaviour follows the public imgradientxyz, imgradient3 and edge3 pages.
//! Sobel and Prewitt use the documented 3×3×3 correlation kernels (positive
//! toward increasing column, row and plane) with replicate borders. They are
//! not divided by the page's optional factors 1/44 and 1/18. Central and
//! intermediate differences are the same one-axis stencils as imgradientxy.
//! Numerical checks live in tool/refs/image/image_volume_gradient.py (SciPy
//! ndimage correlate, mode nearest). scipy.ndimage.sobel is a different kernel.
use super::{Engine, Execution, Value, image_basic as basic, image_color as color};
use crate::{Array, NumericClass, Result};
use basic::Kind;

const WORK_LIMIT: usize = 200_000_000;
/// Half-directions of the 26-neighborhood. The first nonzero step is positive,
/// so each unordered pair appears once. The first maximum wins. Scores and
/// magnitudes within this absolute band are ties, so a 1-ulp gap between this
/// sum and SciPy's separable filter does not flip a plateau.
const PLATEAU: f64 = 1e-12;
const DIRS: [(isize, isize, isize); 13] = [
    (1, -1, -1),
    (1, 0, -1),
    (0, 1, -1),
    (1, 1, -1),
    (1, -1, 0),
    (1, 0, 0),
    (0, 1, 0),
    (1, 1, 0),
    (1, -1, 1),
    (0, 0, 1),
    (1, 0, 1),
    (0, 1, 1),
    (1, 1, 1),
];

pub fn handles(name: &str) -> bool {
    matches!(name, "imgradientxyz" | "imgradient3" | "edge3")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let values = match name {
        "imgradientxyz" => imgradientxyz(e, args, count)?,
        "imgradient3" => imgradient3(e, args, count)?,
        "edge3" => edge3(e, args, count)?,
        _ => unreachable!(),
    };
    e.check_cancel()?;
    Ok(values)
}

#[derive(Clone, Copy)]
enum Method {
    Sobel,
    Prewitt,
    Central,
    Intermediate,
}

fn parse_method(name: &str, text: &str) -> Result<Method> {
    match text {
        "sobel" => Ok(Method::Sobel),
        "prewitt" => Ok(Method::Prewitt),
        "central" => Ok(Method::Central),
        "intermediate" => Ok(Method::Intermediate),
        _ => Err(format!("{name}: unknown gradient method '{text}'")),
    }
}

fn method_of(e: &Engine, name: &str, v: &Value) -> Result<Method> {
    let text = basic::text(e, v).ok_or_else(|| format!("{name}: method must be text"))?;
    parse_method(name, &text.to_ascii_lowercase())
}

fn out_kind(kind: Kind) -> Kind {
    if kind == Kind::Typed(NumericClass::Single) {
        kind
    } else {
        Kind::Double
    }
}

fn supported(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Double
            | Kind::Logical
            | Kind::Typed(
                NumericClass::Single
                    | NumericClass::Int8
                    | NumericClass::Int16
                    | NumericClass::Int32
                    | NumericClass::Int64
                    | NumericClass::Uint8
                    | NumericClass::Uint16
                    | NumericClass::Uint32
                    | NumericClass::Uint64
            )
    )
}

struct Vol {
    shape: [usize; 3],
    data: Vec<f64>,
    kind: Kind,
}

fn is_complex(v: &Value) -> bool {
    matches!(v, Value::Complex(_) | Value::Container(Array::Complex(_)))
}

fn shape_of(name: &str, v: &Value) -> Result<[usize; 3]> {
    let dims = v.dims();
    if dims.len() != 3 {
        return Err(format!("{name}: expected a 3-D volume"));
    }
    Ok([dims[0], dims[1], dims[2]])
}

fn admit(e: &Engine, name: &str, n: usize, cost: usize) -> Result<()> {
    if n.checked_mul(cost).is_none_or(|work| work > WORK_LIMIT) {
        return Err(format!("{name}: work limit exceeded"));
    }
    color::bounded(e, name, n, 8)
}

fn load(e: &Engine, name: &str, v: &Value, cost: usize) -> Result<Vol> {
    if is_complex(v) {
        return Err(format!("{name}: complex volumes are not supported"));
    }
    let shape = shape_of(name, v)?;
    let kind = color::kind(v);
    if !supported(kind) {
        return Err(format!("{name}: unsupported volume class"));
    }
    let n = shape[0].saturating_mul(shape[1]).saturating_mul(shape[2]);
    admit(e, name, n, cost)?;
    let data = basic::numbers(v).ok_or_else(|| format!("{name}: unsupported volume class"))?;
    if data.len() != n {
        return Err(format!("{name}: unsupported volume class"));
    }
    Ok(Vol { shape, data, kind })
}

fn cost_of(method: Method) -> usize {
    match method {
        // 18 nonzero taps in each of the three 3×3×3 kernels.
        Method::Sobel | Method::Prewitt => 54,
        Method::Central | Method::Intermediate => 12,
    }
}

fn imgradientxyz(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if count > 3 {
        return Err("imgradientxyz: at most three outputs".into());
    }
    if args.is_empty() {
        return Err("imgradientxyz: not enough input arguments".into());
    }
    if args.len() > 2 {
        return Err("imgradientxyz: too many input arguments".into());
    }
    let method = match args.get(1) {
        Some(v) => method_of(e, "imgradientxyz", v)?,
        None => Method::Sobel,
    };
    let vol = load(e, "imgradientxyz", &args[0], cost_of(method))?;
    let (gx, gy, gz) = gradient_components(e, &vol.data, vol.shape, method)?;
    pack(e, vol.shape, [gx, gy, gz], out_kind(vol.kind), count)
}

fn imgradient3(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if count > 3 {
        return Err("imgradient3: at most three outputs".into());
    }
    match args.len() {
        0 => Err("imgradient3: not enough input arguments".into()),
        1 => gradient_angles(e, &args[0], Method::Sobel, count),
        2 => {
            let method = method_of(e, "imgradient3", &args[1])?;
            gradient_angles(e, &args[0], method, count)
        }
        3 => component_angles(e, &args[0], &args[1], &args[2], count),
        _ => Err("imgradient3: too many input arguments".into()),
    }
}

fn gradient_angles(e: &Engine, v: &Value, method: Method, count: usize) -> Result<Vec<Value>> {
    let vol = load(e, "imgradient3", v, cost_of(method))?;
    let (gx, gy, gz) = gradient_components(e, &vol.data, vol.shape, method)?;
    pack(
        e,
        vol.shape,
        to_angles(e, &gx, &gy, &gz)?,
        out_kind(vol.kind),
        count,
    )
}

fn component_angles(
    e: &Engine,
    x: &Value,
    y: &Value,
    z: &Value,
    count: usize,
) -> Result<Vec<Value>> {
    let parts = [x, y, z];
    if parts
        .iter()
        .any(|v| is_complex(v) || basic::numbers(v).is_none())
    {
        return Err("imgradient3: Gx, Gy, and Gz must be numeric".into());
    }
    if parts.iter().any(|v| color::kind(v) == Kind::Logical) {
        return Err("imgradient3: Gx, Gy, and Gz must be numeric".into());
    }
    let shapes = [
        shape_of("imgradient3", x)?,
        shape_of("imgradient3", y)?,
        shape_of("imgradient3", z)?,
    ];
    if shapes[0] != shapes[1]
        || shapes[1] != shapes[2]
        || x.dims().as_ref() != y.dims().as_ref()
        || y.dims().as_ref() != z.dims().as_ref()
    {
        return Err("imgradient3: Gx, Gy, and Gz must have the same size".into());
    }
    let kinds = [color::kind(x), color::kind(y), color::kind(z)];
    if kinds.iter().any(|k| !supported(*k)) {
        return Err("imgradient3: Gx, Gy, and Gz must be numeric".into());
    }
    let n = shapes[0][0]
        .saturating_mul(shapes[0][1])
        .saturating_mul(shapes[0][2]);
    admit(e, "imgradient3", n, 8)?;
    let gx = basic::numbers(x).ok_or("imgradient3: Gx, Gy, and Gz must be numeric")?;
    let gy = basic::numbers(y).ok_or("imgradient3: Gx, Gy, and Gz must be numeric")?;
    let gz = basic::numbers(z).ok_or("imgradient3: Gx, Gy, and Gz must be numeric")?;
    let kind = if kinds.contains(&Kind::Typed(NumericClass::Single)) {
        Kind::Typed(NumericClass::Single)
    } else {
        Kind::Double
    };
    pack(e, shapes[0], to_angles(e, &gx, &gy, &gz)?, kind, count)
}

fn to_angles(e: &Engine, gx: &[f64], gy: &[f64], gz: &[f64]) -> Result<[Vec<f64>; 3]> {
    let mut mag = Vec::with_capacity(gx.len());
    let mut az = Vec::with_capacity(gx.len());
    let mut el = Vec::with_capacity(gx.len());
    for i in 0..gx.len() {
        basic::poll(e, i)?;
        let (m, a, elev) = directional(gx[i], gy[i], gz[i]);
        mag.push(m);
        az.push(a);
        el.push(elev);
    }
    Ok([mag, az, el])
}

fn directional(gx: f64, gy: f64, gz: f64) -> (f64, f64, f64) {
    let mag = gx.hypot(gy.hypot(gz));
    // Rows grow downward; azimuth is measured in the y-up image plane.
    // A pure +z or zero in-plane gradient has azimuth 0, including signed zero,
    // except a negative Gx with Gy == +0, which stays at -180 via atan2.
    let az = if gx == 0.0 && gy == 0.0 {
        0.0
    } else {
        (-gy).atan2(gx).to_degrees()
    };
    let el = if gx == 0.0 && gy == 0.0 && gz == 0.0 {
        0.0
    } else {
        gz.atan2(gx.hypot(gy)).to_degrees()
    };
    (mag, az, el)
}

fn pack(
    e: &Engine,
    shape: [usize; 3],
    columns: [Vec<f64>; 3],
    kind: Kind,
    count: usize,
) -> Result<Vec<Value>> {
    let mut values = Vec::new();
    for data in columns.into_iter().take(count.max(1)) {
        values.push(color::store(e, &shape, data, kind)?);
    }
    Ok(values)
}

fn gradient_components(
    e: &Engine,
    vol: &[f64],
    shape: [usize; 3],
    method: Method,
) -> Result<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    if vol.is_empty() {
        return Ok((Vec::new(), Vec::new(), Vec::new()));
    }
    match method {
        Method::Sobel | Method::Prewitt => {
            let prewitt = matches!(method, Method::Prewitt);
            Ok((
                correlate(e, vol, shape, &taps(1, prewitt))?,
                correlate(e, vol, shape, &taps(0, prewitt))?,
                correlate(e, vol, shape, &taps(2, prewitt))?,
            ))
        }
        Method::Central => Ok((
            deriv_axis(e, vol, shape, 1, true)?,
            deriv_axis(e, vol, shape, 0, true)?,
            deriv_axis(e, vol, shape, 2, true)?,
        )),
        Method::Intermediate => Ok((
            deriv_axis(e, vol, shape, 1, false)?,
            deriv_axis(e, vol, shape, 0, false)?,
            deriv_axis(e, vol, shape, 2, false)?,
        )),
    }
}

struct Tap {
    dy: isize,
    dx: isize,
    dz: isize,
    w: f64,
}

fn taps(axis: usize, prewitt: bool) -> Vec<Tap> {
    let mut out = Vec::with_capacity(18);
    for dz in -1..=1 {
        for dx in -1..=1 {
            for dy in -1..=1 {
                let delta = [dy, dx, dz];
                let s = delta[axis];
                if s == 0 {
                    continue;
                }
                let mut others = [0isize; 2];
                let mut n = 0;
                for (i, &d) in delta.iter().enumerate() {
                    if i != axis {
                        others[n] = d;
                        n += 1;
                    }
                }
                let w = if prewitt {
                    1.0
                } else if others[0] == 0 && others[1] == 0 {
                    6.0
                } else if others[0] == 0 || others[1] == 0 {
                    3.0
                } else {
                    1.0
                };
                out.push(Tap {
                    dy,
                    dx,
                    dz,
                    w: s as f64 * w,
                });
            }
        }
    }
    out
}

fn idx(y: usize, x: usize, z: usize, h: usize, w: usize) -> usize {
    y + x * h + z * h * w
}

fn at(data: &[f64], shape: [usize; 3], y: isize, x: isize, z: isize) -> f64 {
    let [h, w, d] = shape;
    let y = y.clamp(0, h as isize - 1) as usize;
    let x = x.clamp(0, w as isize - 1) as usize;
    let z = z.clamp(0, d as isize - 1) as usize;
    data[idx(y, x, z, h, w)]
}

fn correlate(e: &Engine, vol: &[f64], shape: [usize; 3], taps: &[Tap]) -> Result<Vec<f64>> {
    let [h, w, d] = shape;
    let mut out = vec![0.0; vol.len()];
    let mut step = 0usize;
    for z in 0..d {
        for x in 0..w {
            for y in 0..h {
                basic::poll(e, step)?;
                step += 1;
                let mut acc = 0.0;
                for tap in taps {
                    acc += tap.w
                        * at(
                            vol,
                            shape,
                            y as isize + tap.dy,
                            x as isize + tap.dx,
                            z as isize + tap.dz,
                        );
                }
                out[idx(y, x, z, h, w)] = acc;
            }
        }
    }
    Ok(out)
}

fn deriv_axis(
    e: &Engine,
    vol: &[f64],
    shape: [usize; 3],
    axis: usize,
    central: bool,
) -> Result<Vec<f64>> {
    let [h, w, d] = shape;
    let mut out = vec![0.0; vol.len()];
    let mut step = 0usize;
    for z in 0..d {
        for x in 0..w {
            for y in 0..h {
                basic::poll(e, step)?;
                step += 1;
                let mut here = [y as isize, x as isize, z as isize];
                let mut plus = here;
                plus[axis] += 1;
                let hi = at(vol, shape, plus[0], plus[1], plus[2]);
                let lo = if central {
                    here[axis] -= 1;
                    at(vol, shape, here[0], here[1], here[2])
                } else {
                    at(vol, shape, here[0], here[1], here[2])
                };
                out[idx(y, x, z, h, w)] = if central { (hi - lo) / 2.0 } else { hi - lo };
            }
        }
    }
    Ok(out)
}

fn edge3(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if count > 1 {
        return Err("edge3: at most one output".into());
    }
    if args.len() < 3 {
        return Err("edge3: not enough input arguments".into());
    }
    if args.len() > 4 {
        return Err("edge3: too many input arguments".into());
    }
    let method_text = basic::text(e, &args[1]).ok_or("edge3: method must be text")?;
    let method = method_text.to_ascii_lowercase();
    let (thinning, sigma) = match method.as_str() {
        "sobel" => (sobel_thinning(e, args.get(3))?, None),
        "approxcanny" => {
            let sigma = match args.get(3) {
                None => [2.0_f64.sqrt(); 3],
                Some(v) => parse_sigma(v)?,
            };
            (true, Some(sigma))
        }
        _ => return Err(format!("edge3: unknown method '{method_text}'")),
    };
    let vol = load(e, "edge3", &args[0], edge_cost(method == "sobel", sigma))?;
    let scaled = scale_unit(&vol.data, vol.kind)?;
    let mask = if method == "sobel" {
        let thresh = sobel_thresh(&args[2])?;
        sobel_edges(e, &scaled, vol.shape, thresh, thinning)?
    } else {
        let (lo, hi) = canny_thresh(&args[2])?;
        canny_edges(e, &scaled, vol.shape, lo, hi, sigma.unwrap())?
    };
    let data = mask.into_iter().map(|b| f64::from(u8::from(b))).collect();
    Ok(vec![color::store(e, &vol.shape, data, Kind::Logical)?])
}

fn sobel_thinning(e: &Engine, option: Option<&Value>) -> Result<bool> {
    let Some(v) = option else {
        return Ok(true);
    };
    match basic::text(e, v) {
        Some(word) => match word.to_ascii_lowercase().as_str() {
            "thinning" => Ok(true),
            "nothinning" => Ok(false),
            _ => Err(format!("edge3: unsupported option '{word}'")),
        },
        None => Err("edge3: unsupported option".into()),
    }
}

fn edge_cost(sobel: bool, sigma: Option<[f64; 3]>) -> usize {
    if sobel {
        70
    } else {
        let mut cost: usize = 24;
        for s in sigma.unwrap_or([2.0_f64.sqrt(); 3]) {
            let radius = (3.0 * s).ceil() as usize;
            cost = cost.saturating_add(radius.saturating_mul(2).saturating_add(1));
        }
        cost
    }
}

fn parse_sigma(v: &Value) -> Result<[f64; 3]> {
    let dims = v.dims();
    let n = basic::numbers(v).ok_or("edge3: sigma must be a scalar or 1-by-3 vector")?;
    let shape_ok =
        n.len() == 1 || (n.len() == 3 && dims.len() == 2 && (dims[0] == 1 || dims[1] == 1));
    if !shape_ok {
        return Err("edge3: sigma must be a scalar or 1-by-3 vector".into());
    }
    let s = if n.len() == 1 {
        [n[0]; 3]
    } else {
        [n[0], n[1], n[2]]
    };
    if s.iter().any(|x| !(x.is_finite() && *x > 0.0 && *x <= 64.0)) {
        return Err("edge3: sigma must be positive and at most 64".into());
    }
    Ok(s)
}

fn sobel_thresh(v: &Value) -> Result<f64> {
    let n = basic::numbers(v).unwrap_or_default();
    if n.len() != 1 || !n[0].is_finite() || n[0] < 0.0 {
        return Err("edge3: threshold must be a nonnegative scalar".into());
    }
    Ok(n[0])
}

fn canny_thresh(v: &Value) -> Result<(f64, f64)> {
    let dims = v.dims();
    let n = basic::numbers(v).unwrap_or_default();
    let pair = n.len() == 2 && dims.len() == 2 && (dims[0] == 1 || dims[1] == 1);
    let err = "edge3: threshold must be a scalar or [low high] with 0 <= low < high < 1";
    let (lo, hi) = if n.len() == 1 {
        (0.4 * n[0], n[0])
    } else if pair {
        (n[0], n[1])
    } else {
        return Err(err.into());
    };
    if !(lo.is_finite() && hi.is_finite() && 0.0 <= lo && lo < hi && hi < 1.0) {
        return Err(err.into());
    }
    Ok((lo, hi))
}

fn scale_unit(data: &[f64], kind: Kind) -> Result<Vec<f64>> {
    let (lo, width) = color::range(kind);
    let mut out = Vec::with_capacity(data.len());
    for &v in data {
        let s = (v - lo) / width;
        if !s.is_finite() {
            return Err("edge3: the volume must not contain NaN or Inf".into());
        }
        out.push(s);
    }
    Ok(out)
}

fn sobel_edges(
    e: &Engine,
    vol: &[f64],
    shape: [usize; 3],
    thresh: f64,
    thinning: bool,
) -> Result<Vec<bool>> {
    let (gx, gy, gz) = gradient_components(e, vol, shape, Method::Sobel)?;
    let mag: Vec<f64> = (0..vol.len())
        .map(|i| gx[i].hypot(gy[i].hypot(gz[i])) / 44.0)
        .collect();
    let mut mask = vec![false; vol.len()];
    if vol.is_empty() {
        return Ok(mask);
    }
    for (i, &v) in mag.iter().enumerate() {
        basic::poll(e, i)?;
        if v <= thresh {
            continue;
        }
        mask[i] = !thinning || local_max(&gx, &gy, &gz, &mag, shape, i, true);
    }
    Ok(mask)
}

fn canny_edges(
    e: &Engine,
    vol: &[f64],
    shape: [usize; 3],
    lo: f64,
    hi: f64,
    sigma: [f64; 3],
) -> Result<Vec<bool>> {
    let smooth = smooth_volume(e, vol, shape, sigma)?;
    let (gx, gy, gz) = gradient_components(e, &smooth, shape, Method::Central)?;
    let mut mag: Vec<f64> = (0..vol.len())
        .map(|i| gx[i].abs() + gy[i].abs() + gz[i].abs())
        .collect();
    let peak = mag.iter().copied().fold(0.0, f64::max);
    if peak > 0.0 {
        for v in &mut mag {
            *v /= peak;
        }
    }
    let mut keep = vec![false; vol.len()];
    for i in 0..vol.len() {
        basic::poll(e, i)?;
        if mag[i] > lo && local_max(&gx, &gy, &gz, &mag, shape, i, false) {
            keep[i] = true;
        }
    }
    hysteresis(e, &keep, &mag, shape, hi)
}

fn local_max(
    gx: &[f64],
    gy: &[f64],
    gz: &[f64],
    mag: &[f64],
    shape: [usize; 3],
    i: usize,
    replicate: bool,
) -> bool {
    let [h, w, _] = shape;
    let y = (i % h) as isize;
    let x = ((i / h) % w) as isize;
    let z = (i / (h * w)) as isize;
    let mut best = -1.0;
    let mut step = DIRS[0];
    for (dy, dx, dz) in DIRS {
        let dot = gy[i] * dy as f64 + gx[i] * dx as f64 + gz[i] * dz as f64;
        let score = dot.abs() / ((dy * dy + dx * dx + dz * dz) as f64).sqrt();
        if score > best + PLATEAU {
            best = score;
            step = (dy, dx, dz);
        }
    }
    let (dy, dx, dz) = step;
    let v = mag[i];
    let back = mag_at(mag, shape, y - dy, x - dx, z - dz, replicate);
    let fwd = mag_at(mag, shape, y + dy, x + dx, z + dz, replicate);
    back + PLATEAU < v && v + PLATEAU >= fwd
}

fn mag_at(mag: &[f64], shape: [usize; 3], y: isize, x: isize, z: isize, replicate: bool) -> f64 {
    let [h, w, d] = shape;
    if y < 0 || x < 0 || z < 0 || y >= h as isize || x >= w as isize || z >= d as isize {
        if !replicate {
            return 0.0;
        }
        return at(mag, shape, y, x, z);
    }
    mag[idx(y as usize, x as usize, z as usize, h, w)]
}

fn hysteresis(
    e: &Engine,
    keep: &[bool],
    mag: &[f64],
    shape: [usize; 3],
    hi: f64,
) -> Result<Vec<bool>> {
    let [h, w, d] = shape;
    let mut mask = vec![false; keep.len()];
    let mut stack = Vec::new();
    for i in 0..keep.len() {
        if keep[i] && mag[i] > hi {
            mask[i] = true;
            stack.push(i);
        }
    }
    let mut steps = 0usize;
    while let Some(i) = stack.pop() {
        basic::poll(e, steps)?;
        steps += 1;
        let y = (i % h) as isize;
        let x = ((i / h) % w) as isize;
        let z = (i / (h * w)) as isize;
        for dz in -1..=1 {
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if dy == 0 && dx == 0 && dz == 0 {
                        continue;
                    }
                    let (yy, xx, zz) = (y + dy, x + dx, z + dz);
                    if yy < 0
                        || xx < 0
                        || zz < 0
                        || yy >= h as isize
                        || xx >= w as isize
                        || zz >= d as isize
                    {
                        continue;
                    }
                    let j = idx(yy as usize, xx as usize, zz as usize, h, w);
                    if keep[j] && !mask[j] {
                        mask[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
    }
    Ok(mask)
}

fn smooth_volume(e: &Engine, vol: &[f64], shape: [usize; 3], sigma: [f64; 3]) -> Result<Vec<f64>> {
    // [SigmaX, SigmaY, SigmaZ], applied along rows, then columns, then planes.
    let mut cur = vol.to_vec();
    for (axis, s) in [(0usize, sigma[1]), (1, sigma[0]), (2, sigma[2])] {
        cur = convolve_axis(e, &cur, shape, axis, &gaussian(s))?;
    }
    Ok(cur)
}

fn gaussian(sigma: f64) -> Vec<f64> {
    let radius = (3.0 * sigma).ceil() as isize;
    let mut kernel: Vec<f64> = (-radius..=radius)
        .map(|t| {
            let t = t as f64;
            (-(t * t) / (2.0 * sigma * sigma)).exp()
        })
        .collect();
    let total: f64 = kernel.iter().sum();
    for w in &mut kernel {
        *w /= total;
    }
    kernel
}

fn convolve_axis(
    e: &Engine,
    src: &[f64],
    shape: [usize; 3],
    axis: usize,
    kernel: &[f64],
) -> Result<Vec<f64>> {
    let [h, w, d] = shape;
    let center = (kernel.len() / 2) as isize;
    let mut out = vec![0.0; src.len()];
    let mut step = 0usize;
    for z in 0..d {
        for x in 0..w {
            for y in 0..h {
                basic::poll(e, step)?;
                step += 1;
                let mut acc = 0.0;
                for (k, &weight) in kernel.iter().enumerate() {
                    let delta = k as isize - center;
                    let mut c = [y as isize, x as isize, z as isize];
                    c[axis] += delta;
                    acc += weight * at(src, shape, c[0], c[1], c[2]);
                }
                out[idx(y, x, z, h, w)] = acc;
            }
        }
    }
    Ok(out)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_volume_gradient` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_volume_gradient, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_volume_gradient::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_volume_gradient::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
