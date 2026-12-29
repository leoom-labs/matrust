//! Argument checks for the audio builtins. The device backend and builds
//! without audio share them, so both refuse the same calls with the same text.
use crate::engine::{Engine, Value, limits};
use crate::{Array, NumericClass, Result};
use std::ops::Range;

const DEFAULT_RATE: u32 = 8192;
const MAX_RATE: u32 = 384_000;
pub(super) const NO_DURATION: &str = "recordblocking requires a duration in seconds.";
pub(super) const BAD_DURATION: &str = "Recording duration is outside the supported range.";

#[derive(Clone, Copy)]
pub(super) struct Format {
    pub rate: u32,
    pub bits: u8,
    pub channels: usize,
    pub device: i32,
}

/// The checked inputs of `sound` and `soundsc`.
pub(super) struct Sound {
    pub source: Array,
    pub rate: u32,
    pub bits: u8,
    /// `[low high]` of `soundsc`; always `None` for `sound`.
    pub range: Option<Array>,
}

pub(super) fn real_at(array: &Array, index: usize) -> f64 {
    match array {
        Array::Numeric(m) => m.data()[index],
        Array::Typed(t) => t.real(index),
        _ => unreachable!("audio arguments are validated first"),
    }
}

pub(super) fn real_array(engine: &Engine, value: &Value) -> Result<Array> {
    let array = value.clone().array(&engine.cancel)?;
    if !matches!(array, Array::Numeric(_) | Array::Typed(_)) || array.is_complex() || array.is_nd()
    {
        return Err("Audio data and parameters must be real numeric arrays.".into());
    }
    Ok(array)
}

fn integer(value: f64, min: f64, max: f64, error: &str) -> Result<f64> {
    if (min..=max).contains(&value) && value.fract() == 0. {
        Ok(value)
    } else {
        Err(error.into())
    }
}

fn scalar(array: &Array) -> Result<f64> {
    if array.len() != 1 {
        return Err("Expected a real numeric scalar.".into());
    }
    Ok(real_at(array, 0))
}

pub(super) fn rate(value: &Array) -> Result<u32> {
    integer(
        scalar(value)?,
        1.,
        MAX_RATE.into(),
        "SampleRate must be an integer from 1 to 384000 Hz.",
    )
    .map(|n| n as u32)
}

fn bits(value: &Array) -> Result<u8> {
    match scalar(value)? {
        n @ (8. | 16. | 24.) => Ok(n as u8),
        _ => Err("BitsPerSample must be 8, 16, or 24.".into()),
    }
}

fn vector_pair(array: &Array) -> bool {
    (array.rows() == 1 || array.cols() == 1) && array.len() == 2
}

pub(super) fn sound(engine: &Engine, args: &[Value], scaled: bool) -> Result<Sound> {
    let max = if scaled { 4 } else { 3 };
    if args.is_empty() || args.len() > max {
        return Err("Invalid number of inputs for sound playback.".into());
    }
    let mut parameters = args[1..]
        .iter()
        .map(|arg| real_array(engine, arg))
        .collect::<Result<Vec<_>>>()?;
    let range = if scaled && parameters.last().is_some_and(|a| a.len() != 1) {
        parameters.pop()
    } else {
        None
    };
    if parameters.len() > 2 {
        return Err("Invalid number of inputs for sound playback.".into());
    }
    Ok(Sound {
        rate: parameters.first().map_or(Ok(DEFAULT_RATE), rate)?,
        bits: parameters.get(1).map_or(Ok(16), bits)?,
        source: real_array(engine, &args[0])?,
        range,
    })
}

pub(super) fn player(engine: &Engine, args: &[Value]) -> Result<(Array, Format)> {
    if !(2..=4).contains(&args.len()) {
        return Err(
            "audioplayer requires audio data, sample rate, and optional bit depth and device ID."
                .into(),
        );
    }
    let arg = |i: usize| real_array(engine, &args[i]);
    let rate = rate(&arg(1)?)?;
    let source = arg(0)?;
    let bits = if args.len() >= 3 {
        bits(&arg(2)?)?
    } else if matches!(source.class(), "int8" | "uint8") {
        8
    } else {
        16
    };
    let device = if args.len() == 4 {
        integer(
            scalar(&arg(3)?)?,
            -1.,
            i32::MAX.into(),
            "DeviceID must be -1 or a nonnegative integer.",
        )? as i32
    } else {
        -1
    };
    let format = Format {
        rate,
        bits,
        channels: 1,
        device,
    };
    Ok((source, format))
}

pub(super) fn recorder(engine: &Engine, args: &[Value]) -> Result<Format> {
    match args {
        [] => Ok(Format {
            rate: 8000,
            bits: 8,
            channels: 1,
            device: -1,
        }),
        [fs, depth, channels] => Ok(Format {
            rate: rate(&real_array(engine, fs)?)?,
            bits: bits(&real_array(engine, depth)?)?,
            channels: integer(
                scalar(&real_array(engine, channels)?)?,
                1.,
                2.,
                "NumChannels must be 1 or 2.",
            )? as usize,
            device: -1,
        }),
        _ => Err(
            "audiorecorder takes no arguments or a sample rate, bit depth, and channel count."
                .into(),
        ),
    }
}

/// Frames and channels of a clip that fits the memory limit.
pub(super) fn clip_shape(engine: &Engine, source: &Array) -> Result<(usize, usize)> {
    let (rows, cols) = (source.rows(), source.cols());
    let shape = match (rows, cols) {
        (1, _) | (_, 1) | (0, 0) => (source.len(), 1),
        (_, 2) => (rows, 2),
        _ => return Err("Audio data must be a mono vector or an N-by-2 stereo matrix.".into()),
    };
    if source.retained_bytes() > limits::memory_bytes(&engine.limits) {
        return Err(limits::memory_error("Audio clip", &engine.limits));
    }
    Ok(shape)
}

pub(super) fn scale_range(range: &Array) -> Result<(f64, f64)> {
    if !vector_pair(range) {
        return Err("soundsc: range must be a two-element vector.".into());
    }
    let (low, high) = (real_at(range, 0), real_at(range, 1));
    if !low.is_finite() || !high.is_finite() || low >= high {
        return Err("soundsc: range must contain two increasing finite values.".into());
    }
    Ok((low, high))
}

/// Unscaled clips accept only the classes with a defined full scale.
pub(super) fn sample_class(source: &Array) -> Result<()> {
    if matches!(
        source.class(),
        "int8" | "int16" | "uint8" | "single" | "double"
    ) {
        Ok(())
    } else {
        Err("Audio samples must be double, single, int8, int16, or uint8.".into())
    }
}

pub(super) fn playback_range(
    engine: &Engine,
    value: Option<&Value>,
    frames: usize,
) -> Result<Range<usize>> {
    let Some(value) = value else {
        return Ok(0..frames);
    };
    let value = real_array(engine, value)?;
    let index = |i| {
        integer(
            real_at(&value, i),
            1.,
            frames as f64,
            "Playback sample indices must be integers within the clip.",
        )
        .map(|n| n as usize)
    };
    let (start, end) = if value.len() == 1 {
        (index(0)?, frames)
    } else if vector_pair(&value) {
        (index(0)?, index(1)?)
    } else {
        return Err("Expected a start sample or a two-element sample range.".into());
    };
    if start > end {
        return Err("Playback start sample must precede or equal its last sample.".into());
    }
    Ok(start - 1..end)
}

/// A recording length in seconds.
pub(super) fn duration(engine: &Engine, value: &Value) -> Result<f64> {
    let seconds = scalar(&real_array(engine, value)?)?;
    if !seconds.is_finite() || seconds <= 0. {
        return Err(BAD_DURATION.into());
    }
    Ok(seconds)
}

/// The class `getaudiodata` returns; `None` is double.
pub(super) fn data_class(engine: &Engine, value: &Value) -> Result<Option<NumericClass>> {
    Ok(Some(match text(engine, value)?.as_str() {
        "double" => return Ok(None),
        "single" => NumericClass::Single,
        "int16" => NumericClass::Int16,
        "int8" => NumericClass::Int8,
        "uint8" => NumericClass::Uint8,
        _ => return Err("getaudiodata: expected double, single, int16, int8, or uint8.".into()),
    }))
}

pub(in crate::engine) fn text(engine: &Engine, value: &Value) -> Result<String> {
    match value.clone().array(&engine.cancel)? {
        Array::Character(c) if c.rows() <= 1 => Ok(String::from_utf16_lossy(c.units())),
        Array::Str(s) if s.len() == 1 => s.data()[0]
            .as_ref()
            .map(ToString::to_string)
            .ok_or("Audio property text cannot be missing.".into()),
        _ => Err("Expected character text or a string scalar.".into()),
    }
}
