//! Bayer demosaicing using the 5x5 filters in Malvar, He and Cutler,
//! "High-quality linear interpolation for demosaicing of Bayer-patterned
//! color images", ICASSP 2004, Fig. 2 (all coefficients divided by 8).
//! API: public MathWorks documentation only. The undocumented border policy
//! here is whole-sample reflection (no repeated edge), preserving CFA parity.
use super::image_basic::{self as basic, Kind};
use super::image_color::{arity, bounded, kind, pairs, scalar, store, text};
use super::{Engine, Execution, Value};
use crate::{Array, NumericClass, Result};

pub fn handles(name: &str) -> bool {
    name == "demosaic"
}

pub fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    arity(name, args, 2, 4)?;
    let dims = args[0].dims();
    if dims.len() != 2 {
        return Err(format!("{name}: expected a 2-D Bayer image"));
    }
    let (h, w) = (dims[0], dims[1]);
    if h < 5 || w < 5 {
        return Err(format!(
            "{name}: Bayer image must have at least 5 rows and 5 columns"
        ));
    }
    let k = kind(&args[0]);
    let bits = match k {
        Kind::Typed(NumericClass::Uint8) => 8,
        Kind::Typed(NumericClass::Uint16) => 16,
        Kind::Typed(NumericClass::Uint32) => 32,
        _ => {
            return Err(format!(
                "{name}: input class must be uint8, uint16 or uint32"
            ));
        }
    };
    // Tile indices are row-major; data and output planes remain column-major.
    let tile = match text(e, name, &args[1])?.as_str() {
        "gbrg" => [1, 2, 0, 1],
        "grbg" => [1, 0, 2, 1],
        "bggr" => [2, 1, 1, 0],
        "rggb" => [0, 1, 1, 2],
        _ => {
            return Err(format!(
                "{name}: sensorAlignment must be gbrg, grbg, bggr or rggb"
            ));
        }
    };
    let mut bps = bits;
    for (option, value) in pairs(e, name, &args[2..])? {
        if option != "bitspersample" {
            return Err(format!("{name}: unknown option '{option}'"));
        }
        // Logical and text inputs are not numeric bit depths.
        if !matches!(
            value,
            Value::Matrix(_) | Value::Container(Array::Numeric(_) | Array::Typed(_))
        ) {
            return Err(format!("{name}: BitsPerSample must be a numeric scalar"));
        }
        let value = scalar(name, value)?;
        if value.fract() != 0. || !(1. ..=f64::from(bits)).contains(&value) {
            return Err(format!(
                "{name}: BitsPerSample must be an integer from 1 to {bits}"
            ));
        }
        bps = value as u32;
    }
    basic::admit(name, h, w, 3)?;
    let n = h
        .checked_mul(w)
        .ok_or_else(|| format!("{name}: input size overflows"))?;
    // Conservative peak: f64 input + three f64 output planes + stored integer
    // output and retained input. Check before making any image-sized allocation.
    bounded(e, name, n, 7)?;
    let input = basic::image(e, name, &args[0])?;
    let max_value = ((1u64 << bps) - 1) as f64;
    let mut data = vec![0.; 3 * n];
    for c in 0..w {
        let cs = reflected_neighbours(c, w).map(|j| j * h);
        for r in 0..h {
            let i = c * h + r;
            if i & 4095 == 0 {
                e.check_cancel()?;
            }
            let rs = reflected_neighbours(r, h);
            let x = input.data[i];
            let near_h = input.data[cs[1] + r] + input.data[cs[3] + r];
            let near_v = input.data[cs[2] + rs[1]] + input.data[cs[2] + rs[3]];
            let far_h = input.data[cs[0] + r] + input.data[cs[4] + r];
            let far_v = input.data[cs[2] + rs[0]] + input.data[cs[2] + rs[4]];
            let diagonal = input.data[cs[1] + rs[1]]
                + input.data[cs[1] + rs[3]]
                + input.data[cs[3] + rs[1]]
                + input.data[cs[3] + rs[3]];
            let site = (r & 1) * 2 + (c & 1);
            let known = tile[site];
            let mut rgb = [0.; 3];
            rgb[known] = x;
            // Fig. 2, collected by equal coefficients and multiplied by 2
            // before division by 16. All intermediate sums are exact in f64
            // even for uint32: no class normalization or integer overflow.
            if known == 1 {
                let horizontal = tile[site ^ 1];
                rgb[horizontal] = (10. * x + 8. * near_h - 2. * (far_h + diagonal) + far_v) / 16.;
                rgb[2 - horizontal] =
                    (10. * x + 8. * near_v - 2. * (far_v + diagonal) + far_h) / 16.;
            } else {
                rgb[1] = (8. * x + 4. * (near_h + near_v) - 2. * (far_h + far_v)) / 16.;
                rgb[2 - known] = (12. * x + 4. * diagonal - 3. * (far_h + far_v)) / 16.;
            }
            for channel in 0..3 {
                data[channel * n + i] = rgb[channel].clamp(0., max_value);
            }
        }
    }
    e.check_cancel()?;
    // Shared class storage rounds half away from zero and saturates once.
    let value = store(e, &[h, w, 3], data, k)?;
    e.check_cancel()?;
    Ok(vec![value])
}

/// Radius two, with each edge sample appearing once: ... 2 1 | 0 1 2 ...
/// n >= 5 is validated above, so one reflection suffices at either end.
fn reflected_neighbours(i: usize, n: usize) -> [usize; 5] {
    [-2isize, -1, 0, 1, 2].map(|offset| {
        let j = i as isize + offset;
        if j < 0 {
            (-j) as usize
        } else if j >= n as isize {
            (2 * (n as isize - 1) - j) as usize
        } else {
            j as usize
        }
    })
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_demosaic` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_demosaic, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_demosaic::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_demosaic::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
