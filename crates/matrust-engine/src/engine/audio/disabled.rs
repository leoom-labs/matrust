//! The audio builtins of a build without a device backend. Arguments are
//! checked as usual; a valid call warns and does nothing.
use super::args;
use crate::engine::{Engine, Execution, Value, objects::MANY};
use crate::{Array, LogicalMatrix, Matrix, Result, TypedArray};

/// `None` leaves the call to the other builtins: `name` is not an audio
/// function, or its first argument cannot be an audio object of this build.
pub(in crate::engine) fn call(
    engine: &mut Engine,
    name: &str,
    values: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let result = match name {
        "sound" | "soundsc" => {
            let scaled = name == "soundsc";
            let sound = args::sound(engine, values, scaled)?;
            args::clip_shape(engine, &sound.source)?;
            if let Some(range) = &sound.range {
                args::scale_range(range)?;
            } else if !scaled {
                args::sample_class(&sound.source)?;
            }
            Value::Void
        }
        "audioplayer" => {
            let (source, _) = args::player(engine, values)?;
            args::clip_shape(engine, &source)?;
            args::sample_class(&source)?;
            empty()?
        }
        "audiorecorder" => {
            args::recorder(engine, values)?;
            empty()?
        }
        "play" | "playblocking" | "pause" | "resume" | "stop" | "isplaying" | "record"
        | "recordblocking" | "getaudiodata" | "getplayer" => match values {
            [receiver, rest @ ..] if is_placeholder(receiver) => method(engine, name, rest)?,
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    engine.lng_warn(
        "Audio output is not available in this build.",
        "MatRust:audio:Unavailable",
        out,
    )?;
    Ok(Some(result))
}

fn empty() -> Result<Value> {
    Ok(Value::Matrix(Matrix::filled(0, 0, 0.)?))
}

/// The `[]` that `audioplayer` and `audiorecorder` return in this build.
fn is_placeholder(value: &Value) -> bool {
    matches!(
        value,
        Value::Matrix(m) | Value::Container(Array::Numeric(m))
            if m.rows() == 0 && m.cols() == 0 && !m.is_nd()
    )
}

fn method(engine: &Engine, name: &str, rest: &[Value]) -> Result<Value> {
    match (name, rest) {
        ("play" | "playblocking", [] | [_]) => {
            // The placeholder has no clip length to check against.
            args::playback_range(engine, rest.first(), usize::MAX)?;
        }
        ("recordblocking", []) => return Err(args::NO_DURATION.into()),
        ("record" | "recordblocking", [seconds]) => {
            args::duration(engine, seconds)?;
        }
        ("record" | "pause" | "resume" | "stop", []) => {}
        ("isplaying", []) => return Ok(Value::Logical(LogicalMatrix::scalar(false))),
        ("getaudiodata" | "getplayer", []) => return empty(),
        ("getaudiodata", [class]) => {
            return match args::data_class(engine, class)? {
                None => empty(),
                Some(class) => Ok(Value::from(Array::Typed(TypedArray::from_reals(
                    class,
                    0,
                    0,
                    std::iter::empty(),
                )?))),
            };
        }
        _ => return Err(MANY.into()),
    }
    Ok(Value::Void)
}
