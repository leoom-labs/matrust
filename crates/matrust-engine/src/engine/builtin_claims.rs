//! Memoized, name-only claims for the ordered single-output builtin dispatcher.
//!
//! These predicates read only literal names / constant name slices. Keep argument,
//! object, path and engine checks in the dispatcher, including mixed guards.
//! Family-group claim predicates live in `src/family_registry.rs` behind
//! [`super::hooks::hooks`]; engine-group claim predicates stay here.
use std::{
    collections::HashMap,
    sync::{OnceLock, RwLock},
};

use super::{character_values, figure_pointer, hooks, parallel, reductions, strings};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Claims(pub u128);

impl Claims {
    #[inline]
    pub fn has(self, bit: u128) -> bool {
        self.0 & bit != 0
    }
}

pub const ECON_TESTS: u128 = 1 << 0;
pub const ECON_VOL: u128 = 1 << 1;
pub const COMM: u128 = 1 << 2;
pub const FUZZY: u128 = 1 << 3;
pub const COMM_WAVE: u128 = 1 << 4;
pub const NNET: u128 = 1 << 5;
pub const IMAGE_BRISQUE: u128 = 1 << 66;
pub const IMAGE_COLOR: u128 = 1 << 6;
pub const IMAGE_VOLUME_MORPH: u128 = 1 << 64;
pub const IMAGE_BASIC_REGISTRATION_HANDLES: u128 = 1 << 7;
pub const CAMERA_DETECT: u128 = 1 << 8;
pub const IMAGE_SEGMENT: u128 = 1 << 9;
pub const IMAGE_MORPH: u128 = 1 << 10;
pub const OUTLIERS: u128 = 1 << 11;
pub const VOLUME_ISO: u128 = 1 << 12;
pub const VOLUME_SLICE_VIEWER: u128 = 1 << 13;
pub const SIGNAL_SPECTRAL: u128 = 1 << 14;
pub const CONTROL_DESIGN_CDS_HANDLES: u128 = 1 << 15;
pub const CONTROL_REDUCE: u128 = 1 << 16;
pub const SIGNAL_TIMEDOMAIN: u128 = 1 << 17;
pub const IIR: u128 = 1 << 18;
pub const FILTER_ANALYSIS: u128 = 1 << 19;
pub const FILTER_EXTRAS: u128 = 1 << 20;
pub const CONTROL_RESPONSE: u128 = 1 << 21;
pub const GRAPHICS_HANDLES_SURFACE_NAMES: u128 = 1 << 22;
pub const PLOTS_2D_MORE: u128 = 1 << 23;
pub const PLOTS_COMPOSE: u128 = 1 << 24;
pub const PLOTS_COMPOSE_NO_OUTPUT: u128 = 1 << 25;
pub const NNET_PLOTS: u128 = 1 << 26;
pub const STATS_PLOTS: u128 = 1 << 27;
pub const DIST_FIT: u128 = 1 << 28;
pub const WAVELET: u128 = 1 << 29;
pub const PARALLEL: u128 = 1 << 30;
pub const LINEAR_MODELS: u128 = 1 << 31;
pub const STATS_TESTS: u128 = 1 << 32;
pub const STATS_GAPS: u128 = 1 << 33;
pub const MPC: u128 = 1 << 34;
pub const EIG_MORE: u128 = 1 << 35;
pub const CHARACTER_VALUES_KEEPS_CHARACTER_CLASS: u128 = 1 << 36;
pub const NUMBER_THEORY: u128 = 1 << 37;
pub const SPLINE_TOOLBOX: u128 = 1 << 38;
pub const PDE: u128 = 1 << 39;
pub const PDE_GEOMETRY: u128 = 1 << 40;
pub const PDE_MODEL: u128 = 1 << 41;
pub const STRINGS: u128 = 1 << 42;
pub const REDUCTIONS: u128 = 1 << 43;
pub const GRAPHICS_TICKS_IS_TICK_OR_COLORORDER: u128 = 1 << 44;
pub const STATS_MODELS: u128 = 1 << 45;
pub const ECON_VOL_METHODS: u128 = 1 << 46;
pub const IMAGE_ARITH: u128 = 1 << 50;
pub const IMAGE_BLOCKS: u128 = 1 << 51;

pub const IMAGE_DEBLUR: u128 = 1 << 52;
pub const IMAGE_METRICS: u128 = 1 << 53;
pub const IMAGE_VOLUME_FILTERS: u128 = 1 << 54;
pub const IMAGE_CONVERT_REST: u128 = 1 << 55;
pub const IMAGE_VOLUME_GRADIENT: u128 = 1 << 57;
pub const IMAGE_SEG_METRICS: u128 = 1 << 56;
pub const IMAGE_INDEX_REST: u128 = 1 << 58;
pub const IMAGE_IPT_UTILS: u128 = 1 << 59;
pub const IMAGE_VOLUME_GEOM: u128 = 1 << 60;
pub const IMAGE_HDR_INTERFILE: u128 = 1 << 62;
pub const IMAGE_EXR: u128 = 1 << 61;
pub const IMAGE_REGIONPROPS3: u128 = 1 << 65;
pub const IMAGE_NIFTI: u128 = 1 << 63;
pub const IMAGE_NITF: u128 = 1 << 68;
pub const IMAGE_RAW: u128 = 1 << 69;
pub const IMAGE_NIQE: u128 = 1 << 67;
pub const IMAGE_ESFR: u128 = 1 << 72;
pub const IMAGE_ESFR_SHARP: u128 = 1 << 73;
pub const IMAGE_ESFR_PLOT: u128 = 1 << 74;
pub const VOLUME_VIEWER3D: u128 = 1 << 76;
pub const VOLUME_SEG: u128 = 1 << 71;
pub const IMAGE_RSET: u128 = 1 << 70;
pub const IMAGE_TIFFOBJ: u128 = 1 << 75;
pub const IMAGE_ROI_MATH: u128 = 1 << 77;
pub const IMAGE_OVERLAYS: u128 = 1 << 78;
pub const IMAGE_DISPLAY_QUERY: u128 = 1 << 80;
pub const IMAGE_ROI: u128 = 1 << 79;
pub const IMAGE_VIEWERS: u128 = 1 << 82;
pub const FIGURE_POINTER: u128 = 1 << 81;
pub const IMAGE_TOOL_PANELS: u128 = 1 << 84;
pub const IMAGE_ROI_LEGACY: u128 = 1 << 83;
pub const IMAGE_CPSELECT: u128 = 1 << 86;

/// Image and volume module claim bits admitted by `nd::image_function` and `feval_forwards`.
/// Excludes `IMAGE_TIFFOBJ`, whose `handles()` also matches generic names (`close`, `read`, `write`, `class`, ...).
pub const IMAGE_CLAIMS: u128 = IMAGE_COLOR
    | IMAGE_BASIC_REGISTRATION_HANDLES
    | CAMERA_DETECT
    | IMAGE_SEGMENT
    | IMAGE_MORPH
    | VOLUME_ISO
    | VOLUME_SLICE_VIEWER
    | IMAGE_ARITH
    | IMAGE_BLOCKS
    | IMAGE_DEBLUR
    | IMAGE_METRICS
    | IMAGE_VOLUME_FILTERS
    | IMAGE_CONVERT_REST
    | IMAGE_SEG_METRICS
    | IMAGE_VOLUME_GRADIENT
    | IMAGE_INDEX_REST
    | IMAGE_IPT_UTILS
    | IMAGE_VOLUME_GEOM
    | IMAGE_EXR
    | IMAGE_HDR_INTERFILE
    | IMAGE_NIFTI
    | IMAGE_VOLUME_MORPH
    | IMAGE_REGIONPROPS3
    | IMAGE_BRISQUE
    | IMAGE_NIQE
    | IMAGE_NITF
    | IMAGE_RAW
    | IMAGE_RSET
    | VOLUME_SEG
    | IMAGE_ESFR
    | IMAGE_ESFR_SHARP
    | IMAGE_ESFR_PLOT
    | VOLUME_VIEWER3D
    | IMAGE_ROI_MATH
    | IMAGE_OVERLAYS
    | IMAGE_DISPLAY_QUERY
    | IMAGE_VIEWERS
    | IMAGE_ROI
    | FIGURE_POINTER
    | IMAGE_TOOL_PANELS
    | IMAGE_ROI_LEGACY
    | IMAGE_CPSELECT;

pub const MAX_CACHED_NAMES: usize = 4096;
// Bound retained key bytes as well as entry count; long names still compute normally.
pub const MAX_CACHED_NAME_BYTES: usize = 256;
pub type Cache = RwLock<HashMap<Box<str>, Claims>>;
static CACHE: OnceLock<Cache> = OnceLock::new();

/// Share immutable answers between engines; no per-engine lifecycle or invalidation.
pub fn claims(name: &str) -> Claims {
    claims_with_cache(CACHE.get_or_init(Cache::default), name)
}

pub fn claims_with_cache(cache: &Cache, name: &str) -> Claims {
    if name.len() > MAX_CACHED_NAME_BYTES {
        return compute_claims(name);
    }
    let can_insert = {
        let entries = cache
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(&claims) = entries.get(name) {
            return claims;
        }
        entries.len() < MAX_CACHED_NAMES
    };
    // No predicate runs under a lock. At capacity, misses need only the read lock.
    let claims = compute_claims(name);
    if can_insert {
        let mut entries = cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Another engine may have filled the cache while we computed this name.
        if entries.len() < MAX_CACHED_NAMES {
            entries.entry(name.into()).or_insert(claims);
        }
    }
    claims
}

fn compute_claims(name: &str) -> Claims {
    let mut bits = (hooks::hooks().family_claims)(name);
    if figure_pointer::handles(name) {
        bits |= FIGURE_POINTER;
    }
    if parallel::handles(name) {
        bits |= PARALLEL;
    }
    if character_values::keeps_character_class(name) {
        bits |= CHARACTER_VALUES_KEEPS_CHARACTER_CLASS;
    }
    if strings::handles(name) {
        bits |= STRINGS;
    }
    if reductions::handles(name) {
        bits |= REDUCTIONS;
    }
    Claims(bits)
}
