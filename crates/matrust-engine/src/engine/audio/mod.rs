//! Script audio builtins. The native device backend is optional.

// Without a backend the parsed values are only validated.
#[cfg_attr(
    not(all(feature = "audio", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
mod args;
#[cfg(not(all(feature = "audio", not(target_arch = "wasm32"))))]
mod disabled;
#[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
mod enabled;
#[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
mod native;

#[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
pub(super) use {
    args::text,
    enabled::{Handle, Session, sound},
};

#[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
pub use enabled::audio_output_sample;

#[cfg(not(all(feature = "audio", not(target_arch = "wasm32"))))]
pub(super) use disabled::call;
