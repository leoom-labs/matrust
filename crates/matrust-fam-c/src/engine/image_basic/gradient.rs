//! Directional differences and image gradients. Public imgradient[xy] doc text
//! defines the API; SciPy ndimage supplies independent Sobel/Prewitt oracles.
use super::filters::{Boundary, filter_image};
use super::{Img, Kind, arity, image, poll, text, to_value};
use crate::engine::{Engine, Value, limits};
use crate::{NumericClass, Result};

fn input(engine: &Engine, name: &str, value: &Value) -> Result<Img> {
    if value.ndims() > 2 {
        return Err(format!("{name}: expected a 2-D image"));
    }
    let img = image(engine, name, value)?;
    if !matches!(
        img.kind,
        Kind::Double
            | Kind::Logical
            | Kind::Typed(
                NumericClass::Single
                    | NumericClass::Int8
                    | NumericClass::Int16
                    | NumericClass::Int32
                    | NumericClass::Uint8
                    | NumericClass::Uint16
                    | NumericClass::Uint32
            )
    ) {
        return Err(format!("{name}: unsupported image class"));
    }
    Ok(img)
}

fn floating(kind: Kind) -> Kind {
    if kind == Kind::Typed(NumericClass::Single) {
        kind
    } else {
        Kind::Double
    }
}

fn components(engine: &Engine, name: &str, img: &Img, method: &str) -> Result<(Img, Img)> {
    let filter = |kernel: &[f64], size| {
        filter_image(engine, name, img, kernel, size, Boundary::Replicate, false)
    };
    let (mut x, mut y) = match method {
        "sobel" | "prewitt" => {
            let w = if method == "sobel" { 2. } else { 1. };
            // Correlation kernels: positive derivatives point right and down.
            (
                filter(&[-1., -w, -1., 0., 0., 0., 1., w, 1.], (3, 3))?,
                filter(&[-1., 0., 1., -w, 0., w, -1., 0., 1.], (3, 3))?,
            )
        }
        "central" => (
            filter(&[-0.5, 0., 0.5], (1, 3))?,
            filter(&[-0.5, 0., 0.5], (3, 1))?,
        ),
        "intermediate" => (filter(&[-1., 1.], (1, 2))?, filter(&[-1., 1.], (2, 1))?),
        "roberts" if name == "imgradient" => {
            let mut a = filter(&[-1., 0., 0., 1.], (2, 2))?;
            let mut b = filter(&[0., -1., 1., 0.], (2, 2))?;
            // Rotate the diagonal derivatives onto the image axes. The
            // orthonormal rotation preserves the unnormalised Roberts magnitude.
            for i in 0..a.data.len() {
                poll(engine, i)?;
                let (u, v) = (a.data[i], b.data[i]);
                a.data[i] = (u + v) / std::f64::consts::SQRT_2;
                b.data[i] = (u - v) / std::f64::consts::SQRT_2;
            }
            (a, b)
        }
        _ => return Err(format!("{name}: unknown gradient method '{method}'")),
    };
    x.kind = floating(img.kind);
    y.kind = x.kind;
    Ok((x, y))
}

pub(in crate::engine) fn call(
    engine: &Engine,
    name: &str,
    args: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    engine.check_cancel()?;
    if count > 2 {
        return Err(format!("{name}: at most two outputs are supported"));
    }
    arity(name, args, 1, 2)?;
    // Admit all live copies before reading an integer input into doubles.
    let n = args[0].dims().iter().product::<usize>();
    let dims = args[0].dims();
    let padding = dims[0]
        .saturating_add(2)
        .saturating_mul(dims[1].saturating_add(2));
    if n.saturating_mul(5)
        .saturating_add(padding)
        .saturating_add(64)
        > limits::memory_units(&engine.limits)
    {
        return Err(limits::memory_error(
            &format!("{name}: workspace"),
            &engine.limits,
        ));
    }
    let img = input(engine, name, &args[0])?;
    let (mut x, mut y) =
        if name == "imgradient" && args.len() == 2 && text(engine, &args[1]).is_none() {
            let other = input(engine, name, &args[1])?;
            if (img.h, img.w) != (other.h, other.w) {
                return Err("imgradient: Gx and Gy must have the same size".into());
            }
            if img.kind == Kind::Logical || other.kind == Kind::Logical {
                return Err("imgradient: Gx and Gy must be numeric".into());
            }
            let kind = if img.kind == Kind::Typed(NumericClass::Single)
                || other.kind == Kind::Typed(NumericClass::Single)
            {
                Kind::Typed(NumericClass::Single)
            } else {
                Kind::Double
            };
            (Img { kind, ..img }, Img { kind, ..other })
        } else {
            let method = args
                .get(1)
                .map(|v| text(engine, v).ok_or_else(|| format!("{name}: method must be text")))
                .transpose()?
                .unwrap_or_else(|| "sobel".into())
                .to_ascii_lowercase();
            components(engine, name, &img, &method)?
        };
    if name == "imgradient" {
        for i in 0..x.data.len() {
            poll(engine, i)?;
            let (gx, gy) = (x.data[i], y.data[i]);
            x.data[i] = gx.hypot(gy);
            // Image rows grow down, while positive angles turn counterclockwise.
            y.data[i] = if gx == 0. && gy == 0. {
                0.
            } else {
                (-gy).atan2(gx).to_degrees()
            };
        }
    }
    let mut result = vec![to_value(engine, x)?];
    if count > 1 {
        result.push(to_value(engine, y)?);
    }
    engine.check_cancel()?;
    Ok(result)
}
