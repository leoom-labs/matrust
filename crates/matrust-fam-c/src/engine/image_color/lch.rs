//! CIE cylindrical Lab, NTSC YIQ and ICC v2 encodings. See the independent
//! NumPy formulas in tool/refs/image/image_color_lch.py and task notes.
use super::*;

fn layout(e: &Engine, name: &str, v: &Value, stacks: bool) -> Result<(Vec<usize>, usize)> {
    let dims = v.dims().to_vec();
    if !(dims.len() == 2 && dims[1] == 3
        || (dims.len() == 3 || stacks && dims.len() == 4) && dims[2] == 3)
    {
        return Err(format!(
            "{name}: expected M-by-3 colour list or M-by-N-by-3 image{}",
            if stacks {
                " or M-by-N-by-3-by-P stack"
            } else {
                ""
            }
        ));
    }
    let len = dims
        .iter()
        .try_fold(1usize, |n, &d| n.checked_mul(d))
        .ok_or_else(|| format!("{name}: dimensions overflow"))?;
    bounded(e, name, len, 8)?;
    e.preflight_elements(len)?;
    let plane = if dims.len() == 2 {
        dims[0]
    } else {
        dims[0] * dims[1]
    };
    Ok((dims, plane))
}

fn polar(e: &Engine, data: &mut [f64], plane: usize, inverse: bool) -> Result<()> {
    for i in 0..data.len() / 3 {
        basic::poll(e, i)?;
        let base = i / plane * 3 * plane + i % plane;
        let a = data[base + plane];
        let b = data[base + 2 * plane];
        let (x, y) = if inverse {
            // Reduce first so 0 and 360 degrees have identical results.
            let angle = b.rem_euclid(360.).to_radians();
            (a * angle.cos(), a * angle.sin())
        } else {
            (
                a.hypot(b),
                if a == 0. && b == 0. {
                    0.
                } else {
                    b.atan2(a).to_degrees().rem_euclid(360.)
                },
            )
        };
        data[base + plane] = x;
        data[base + 2 * plane] = y;
    }
    Ok(())
}

pub(super) fn call(e: &Engine, name: &str, a: &[Value]) -> Result<Value> {
    arity(
        name,
        a,
        1,
        match name {
            "rgb2lch" => 5,
            "lch2rgb" => 7,
            _ => 1,
        },
    )?;
    let cylindrical = matches!(name, "rgb2lch" | "lch2rgb" | "lab2lch" | "lch2lab");
    let (dims, plane) = layout(e, name, &a[0], cylindrical)?;
    let input = kind(&a[0]);
    if matches!(
        name,
        "lab2double" | "lab2uint8" | "lab2uint16" | "xyz2double" | "xyz2uint16"
    ) {
        return icc(e, name, &a[0], &dims, plane);
    }
    let allowed = xyz::real_class(
        &a[0],
        !matches!(name, "rgb2lch" | "rgb2lightness" | "rgb2ntsc" | "ntsc2rgb"),
    ) || matches!(name, "rgb2ntsc" | "ntsc2rgb")
        && matches!(input, Kind::Typed(NumericClass::Int16));
    if !allowed {
        return Err(format!("{name}: unsupported input class"));
    }
    if matches!(name, "rgb2ntsc" | "ntsc2rgb") {
        return yiq(e, name, &a[0], &dims, plane);
    }
    let output = if input == Kind::Typed(NumericClass::Single)
        || name == "rgb2lightness" && input != Kind::Double
    {
        Kind::Typed(NumericClass::Single)
    } else {
        Kind::Double
    };
    let mut data = nums(name, &a[0])?;
    if matches!(name, "lab2lch" | "lch2lab") {
        polar(e, &mut data, plane, name == "lch2lab")?;
        return store(e, &dims, data, output);
    }
    let mut white = None;
    let mut rgb_opts = Vec::new();
    let mut rgb_output = output;
    for (key, v) in pairs(e, name, &a[1..])? {
        match key.as_str() {
            "whitepoint" => {
                xyz::reference_white(e, v)?;
                white = Some(v.clone());
            }
            "colorspace" => {}
            "outputtype" if name == "lch2rgb" => {
                rgb_output = xyz::output_kind(e, name, v)?;
            }
            _ => return Err(format!("{name}: unknown option '{key}'")),
        }
        rgb_opts.push(Value::Text(key));
        rgb_opts.push(v.clone());
    }
    let mut lab_opts = Vec::new();
    if let Some(w) = white {
        lab_opts.push(Value::Text("whitepoint".into()));
        lab_opts.push(w);
    }
    if name == "lch2rgb" {
        polar(e, &mut data, plane, true)?;
        let mut args = vec![store(e, &dims, data, Kind::Double)?];
        args.extend(lab_opts);
        let xyz = xyz::call(e, "lab2xyz", &args)?;
        let mut args = vec![xyz];
        args.extend(rgb_opts);
        // Preserve single defaults without quantizing the intermediate Lab/XYZ.
        let result = xyz::call(e, "xyz2rgb", &args)?;
        return store(e, &dims, nums(name, &result)?, rgb_output);
    }
    for (i, x) in data.iter_mut().enumerate() {
        basic::poll(e, i)?;
        *x = unit(input, *x);
    }
    let mut args = vec![store(e, &dims, data, Kind::Double)?];
    args.extend(rgb_opts);
    let xyz = xyz::call(e, "rgb2xyz", &args)?;
    let mut args = vec![xyz];
    args.extend(lab_opts);
    let lab = xyz::call(e, "xyz2lab", &args)?;
    let mut data = nums(name, &lab)?;
    if name == "rgb2lightness" {
        // rgb2lightness also accepts colour lists, returning one L* per row.
        data.truncate(plane);
        let shape = if dims.len() == 2 {
            vec![dims[0], 1]
        } else {
            dims[..2].to_vec()
        };
        return store(e, &shape, data, output);
    }
    polar(e, &mut data, plane, false)?;
    store(e, &dims, data, output)
}

fn yiq(e: &Engine, name: &str, v: &Value, dims: &[usize], plane: usize) -> Result<Value> {
    let input = kind(v);
    let mut data = nums(name, v)?;
    // Published NTSC forward matrix. Solve this system for a numerically
    // reversible pair instead of using independently rounded inverse entries.
    let matrix = Matrix3::from_row_slice(&[
        0.299, 0.587, 0.114, 0.596, -0.274, -0.322, 0.211, -0.523, 0.312,
    ]);
    let solve = matrix.lu();
    for i in 0..data.len() / 3 {
        basic::poll(e, i)?;
        let x = Vector3::from_fn(|k, _| unit(input, data[i + k * plane]));
        let y = if name == "rgb2ntsc" {
            matrix * x
        } else {
            let rgb = solve
                .solve(&x)
                .expect("nonsingular NTSC matrix")
                .map(|x| x.max(0.));
            rgb / rgb.max().max(1.)
        };
        for k in 0..3 {
            data[i + k * plane] = y[k];
        }
    }
    let output = if name == "ntsc2rgb" && input == Kind::Typed(NumericClass::Single) {
        input
    } else {
        Kind::Double
    };
    store(e, dims, data, output)
}

fn icc(e: &Engine, name: &str, v: &Value, dims: &[usize], plane: usize) -> Result<Value> {
    let input = kind(v);
    let double = matches!(v, Value::Matrix(_) | Value::Container(Array::Numeric(_)));
    let valid = match name {
        "lab2double" => matches!(
            input,
            Kind::Typed(NumericClass::Uint8 | NumericClass::Uint16)
        ),
        "lab2uint8" => double || input == Kind::Typed(NumericClass::Uint16),
        "lab2uint16" => double || input == Kind::Typed(NumericClass::Uint8),
        "xyz2double" => input == Kind::Typed(NumericClass::Uint16),
        "xyz2uint16" => double,
        _ => unreachable!(),
    };
    if !valid {
        return Err(format!("{name}: unsupported input class"));
    }
    let output = match name {
        "lab2double" | "xyz2double" => Kind::Double,
        "lab2uint8" => Kind::Typed(NumericClass::Uint8),
        _ => Kind::Typed(NumericClass::Uint16),
    };
    let mut data = nums(name, v)?;
    for (i, x) in data.iter_mut().enumerate() {
        basic::poll(e, i)?;
        *x = match name {
            "xyz2double" => *x / 32768.,
            "xyz2uint16" => *x * 32768.,
            "lab2uint16" if input == Kind::Typed(NumericClass::Uint8) => *x * 256.,
            "lab2uint8" if input == Kind::Typed(NumericClass::Uint16) => *x / 256.,
            _ => {
                let light = i < plane;
                if name == "lab2double" {
                    let scale = if input == Kind::Typed(NumericClass::Uint8) {
                        1.
                    } else {
                        256.
                    };
                    if light {
                        *x * 100. / (255. * scale)
                    } else {
                        *x / scale - 128.
                    }
                } else {
                    let scale = if name == "lab2uint8" { 1. } else { 256. };
                    scale * if light { *x * 255. / 100. } else { *x + 128. }
                }
            }
        };
    }
    store(e, dims, data, output)
}
