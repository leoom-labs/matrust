//! XYZ/Lab and transfer functions. Behaviour: public MathWorks reference text;
//! mathematics: IEC sRGB, Adobe RGB (1998), CIE 1976, Bradford adaptation.
//! Reuses the existing colour kernels without changing the older entry points.
use super::*;

fn illuminant(s: &str) -> Option<[f64; 3]> {
    Some(match s.to_ascii_lowercase().as_str() {
        "a" => [1.0985, 1., 0.3558],
        "c" => [0.9807, 1., 1.1822],
        "e" => [1.; 3],
        "d50" => [0.9642, 1., 0.8251],
        "d55" => [0.9568, 1., 0.9214],
        "d65" => D65,
        "icc" => [31595. / 32768., 1., 27030. / 32768.],
        _ => return None,
    })
}

fn named_white(e: &Engine, name: &str, v: &Value) -> Result<[f64; 3]> {
    let s = text(e, name, v)?;
    illuminant(&s).ok_or_else(|| {
        format!("{name}: unknown illuminant '{s}'; expected a, c, e, d50, d55, d65 or icc")
    })
}

pub(in crate::engine) fn reference_white(e: &Engine, v: &Value) -> Result<[f64; 3]> {
    if basic::text(e, v).is_some() {
        return named_white(e, "WhitePoint", v);
    }
    // Check shape/class before making a numeric working copy.
    if v.dims().as_ref() != [1, 3] || !real_class(v, true) {
        return Err("WhitePoint: expected a positive finite single or double 1-by-3 vector".into());
    }
    let n = nums("WhitePoint", v)?;
    if n.iter().any(|x| !x.is_finite() || *x <= 0.) {
        return Err("WhitePoint: expected a positive finite single or double 1-by-3 vector".into());
    }
    Ok([n[0], n[1], n[2]])
}

pub(super) fn real_class(v: &Value, float_only: bool) -> bool {
    match v {
        Value::Matrix(_) | Value::Container(Array::Numeric(_)) => true,
        Value::Container(Array::Typed(t)) => {
            t.class() == NumericClass::Single
                || (!float_only && matches!(t.class(), NumericClass::Uint8 | NumericClass::Uint16))
        }
        _ => false,
    }
}

pub(in crate::engine) fn output_kind(e: &Engine, name: &str, v: &Value) -> Result<Kind> {
    Ok(match text(e, name, v)?.as_str() {
        "double" => Kind::Double,
        "single" => Kind::Typed(NumericClass::Single),
        "uint8" => Kind::Typed(NumericClass::Uint8),
        "uint16" => Kind::Typed(NumericClass::Uint16),
        _ => {
            return Err(format!(
                "{name}: unsupported OutputType; expected double, single, uint8 or uint16"
            ));
        }
    })
}

pub(super) fn call(e: &Engine, name: &str, a: &[Value]) -> Result<Value> {
    if name == "whitepoint" {
        arity(name, a, 0, 1)?;
        let white = a
            .first()
            .map(|v| named_white(e, name, v))
            .transpose()?
            .unwrap_or_else(|| illuminant("icc").expect("known illuminant"));
        return store(e, &[1, 3], white.to_vec(), Kind::Double);
    }
    let gamma = matches!(name, "rgb2lin" | "lin2rgb");
    let lab = matches!(name, "xyz2lab" | "lab2xyz");
    arity(
        name,
        a,
        1,
        if lab {
            3
        } else if gamma {
            5
        } else {
            7
        },
    )?;
    let dims = a[0].dims();
    if !gamma
        && !(dims.len() == 2 && dims[1] == 3
            || (dims.len() == 3 || dims.len() == 4) && dims[2] == 3)
    {
        return Err(format!(
            "{name}: expected M-by-3 colour list, M-by-N-by-3 image or M-by-N-by-3-by-P stack"
        ));
    }
    if !real_class(&a[0], lab || name == "xyz2rgb") {
        return Err(format!(
            "{name}: unsupported input class; expected real {}",
            if lab || name == "xyz2rgb" {
                "single or double"
            } else {
                "single, double, uint8 or uint16"
            }
        ));
    }
    let input = kind(&a[0]);
    let mut output = if name == "rgb2xyz" && input != Kind::Typed(NumericClass::Single) {
        Kind::Double
    } else {
        input
    };
    let mut space = "srgb".to_owned();
    let mut white = D65;
    for (key, v) in pairs(e, name, &a[1..])? {
        match key.as_str() {
            "whitepoint" if !gamma => white = reference_white(e, v)?,
            "colorspace" if !lab => {
                space = text(e, name, v)?;
                if !matches!(space.as_str(), "srgb" | "adobe-rgb-1998")
                    && (gamma || space != "linear-rgb")
                {
                    return Err(format!("{name}: unknown ColorSpace '{space}'"));
                }
            }
            "outputtype" if gamma || name == "xyz2rgb" => output = output_kind(e, name, v)?,
            _ => return Err(format!("{name}: unknown option '{key}'")),
        }
    }
    let len = dims
        .iter()
        .try_fold(1usize, |p, &d| p.checked_mul(d))
        .ok_or_else(|| format!("{name}: dimensions overflow"))?;
    bounded(e, name, len, 4)?;
    e.preflight_elements(len)?;
    let mut data = nums(name, &a[0])?;
    let scale = range(output).1;
    if gamma {
        for (i, x) in data.iter_mut().enumerate() {
            basic::poll(e, i)?;
            let x_unit = unit(input, *x);
            *x = scale
                * if name == "rgb2lin" {
                    linearize(x_unit, &space)
                } else {
                    encode(x_unit, &space)
                };
        }
    } else if !data.is_empty() {
        let matrix = Matrix3::from_row_slice(if space == "adobe-rgb-1998" {
            &ADOBE
        } else {
            &SRGB
        });
        let solve_rgb = matrix.lu();
        let bradford = Matrix3::from_row_slice(&BRADFORD);
        let solve_bradford = bradford.lu();
        let source = bradford * Vector3::from_row_slice(&NATIVE_WHITE);
        let target = bradford * Vector3::from_row_slice(&white);
        let ratio = target.component_div(&source);
        if !lab && ratio.iter().any(|x| !x.is_finite() || *x == 0.) {
            return Err(format!("{name}: WhitePoint cannot be adapted"));
        }
        // Stacks contain three planar channels per frame; colour lists use
        // one column per channel. Work in place after reading each triplet.
        let plane = if dims.len() == 2 {
            dims[0]
        } else {
            dims[0] * dims[1]
        };
        for i in 0..data.len() / 3 {
            basic::poll(e, i)?;
            let base = (i / plane) * 3 * plane + i % plane;
            let v = Vector3::from_fn(|k, _| data[base + k * plane]);
            let result = match name {
                "xyz2lab" => {
                    let f = Vector3::from_fn(|k, _| lab_f(v[k] / white[k]));
                    Vector3::new(
                        116. * f[1] - 16.,
                        500. * (f[0] - f[1]),
                        200. * (f[1] - f[2]),
                    )
                }
                "lab2xyz" => {
                    let fy = (v[0] + 16.) / 116.;
                    let f = [fy + v[1] / 500., fy, fy - v[2] / 200.];
                    Vector3::from_fn(|k, _| lab_inv(f[k]) * white[k])
                }
                "rgb2xyz" => {
                    let native = matrix * v.map(|x| linearize(unit(input, x), &space));
                    solve_bradford
                        .solve(&(bradford * native).component_mul(&ratio))
                        .expect("nonsingular Bradford matrix")
                }
                "xyz2rgb" => {
                    let native = solve_bradford
                        .solve(&(bradford * v).component_div(&ratio))
                        .expect("nonsingular Bradford matrix");
                    solve_rgb
                        .solve(&native)
                        .expect("nonsingular RGB matrix")
                        .map(|x| {
                            let x = if space == "adobe-rgb-1998" && x.abs() < 32. * f64::EPSILON {
                                0.
                            } else {
                                x
                            };
                            encode(x, &space)
                        })
                }
                _ => unreachable!(),
            };
            for k in 0..3 {
                data[base + k * plane] = scale * result[k];
            }
        }
    }
    store(e, &dims, data, output)
}
