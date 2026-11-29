//! Memoized, name-only claims for the ordered single-output builtin dispatcher.
//!
//! These predicates read only literal names / constant name slices. Keep argument,
//! object, path and engine checks in the dispatcher, including mixed guards.
use std::{
    collections::HashMap,
    sync::{OnceLock, RwLock},
};

use super::{
    camera, character_values, comm, comm_wave, control_design, control_reduce, control_response,
    dist_fit, econ_tests, econ_vol, eig_more, filter_analysis, filter_extras, fuzzy,
    graphics_handles, graphics_ticks, iir, image_basic, image_color, image_morph, image_segment,
    linear_models, mpc, nnet, nnet_plots, number_theory, outliers, parallel, pde, pde_geometry,
    pde_model, plots_2d_more, plots_compose, reductions, signal_spectral, signal_timedomain,
    spline_toolbox, stats_gaps, stats_models, stats_plots, stats_tests, strings, volume, wavelet,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Claims(u128);

impl Claims {
    #[inline]
    pub(super) fn has(self, bit: u128) -> bool {
        self.0 & bit != 0
    }
}

pub(super) const ECON_TESTS: u128 = 1 << 0;
pub(super) const ECON_VOL: u128 = 1 << 1;
pub(super) const COMM: u128 = 1 << 2;
pub(super) const FUZZY: u128 = 1 << 3;
pub(super) const COMM_WAVE: u128 = 1 << 4;
pub(super) const NNET: u128 = 1 << 5;
pub(super) const IMAGE_COLOR: u128 = 1 << 6;
pub(super) const IMAGE_BASIC_REGISTRATION_HANDLES: u128 = 1 << 7;
pub(super) const CAMERA_DETECT: u128 = 1 << 8;
pub(super) const IMAGE_SEGMENT: u128 = 1 << 9;
pub(super) const IMAGE_MORPH: u128 = 1 << 10;
pub(super) const OUTLIERS: u128 = 1 << 11;
pub(super) const VOLUME_ISO: u128 = 1 << 12;
pub(super) const VOLUME_SLICE_VIEWER: u128 = 1 << 13;
pub(super) const SIGNAL_SPECTRAL: u128 = 1 << 14;
pub(super) const CONTROL_DESIGN_CDS_HANDLES: u128 = 1 << 15;
pub(super) const CONTROL_REDUCE: u128 = 1 << 16;
pub(super) const SIGNAL_TIMEDOMAIN: u128 = 1 << 17;
pub(super) const IIR: u128 = 1 << 18;
pub(super) const FILTER_ANALYSIS: u128 = 1 << 19;
pub(super) const FILTER_EXTRAS: u128 = 1 << 20;
pub(super) const CONTROL_RESPONSE: u128 = 1 << 21;
pub(super) const GRAPHICS_HANDLES_SURFACE_NAMES: u128 = 1 << 22;
pub(super) const PLOTS_2D_MORE: u128 = 1 << 23;
pub(super) const PLOTS_COMPOSE: u128 = 1 << 24;
pub(super) const PLOTS_COMPOSE_NO_OUTPUT: u128 = 1 << 25;
pub(super) const NNET_PLOTS: u128 = 1 << 26;
pub(super) const STATS_PLOTS: u128 = 1 << 27;
pub(super) const DIST_FIT: u128 = 1 << 28;
pub(super) const WAVELET: u128 = 1 << 29;
pub(super) const PARALLEL: u128 = 1 << 30;
pub(super) const LINEAR_MODELS: u128 = 1 << 31;
pub(super) const STATS_TESTS: u128 = 1 << 32;
pub(super) const STATS_GAPS: u128 = 1 << 33;
pub(super) const MPC: u128 = 1 << 34;
pub(super) const EIG_MORE: u128 = 1 << 35;
pub(super) const CHARACTER_VALUES_KEEPS_CHARACTER_CLASS: u128 = 1 << 36;
pub(super) const NUMBER_THEORY: u128 = 1 << 37;
pub(super) const SPLINE_TOOLBOX: u128 = 1 << 38;
pub(super) const PDE: u128 = 1 << 39;
pub(super) const PDE_GEOMETRY: u128 = 1 << 40;
pub(super) const PDE_MODEL: u128 = 1 << 41;
pub(super) const STRINGS: u128 = 1 << 42;
pub(super) const REDUCTIONS: u128 = 1 << 43;
pub(super) const GRAPHICS_TICKS_IS_TICK_OR_COLORORDER: u128 = 1 << 44;
pub(super) const STATS_MODELS: u128 = 1 << 45;
pub(super) const ECON_VOL_METHODS: u128 = 1 << 46;

const MAX_CACHED_NAMES: usize = 4096;
// Bound retained key bytes as well as entry count; long names still compute normally.
const MAX_CACHED_NAME_BYTES: usize = 256;
type Cache = RwLock<HashMap<Box<str>, Claims>>;
static CACHE: OnceLock<Cache> = OnceLock::new();

/// Share immutable answers between engines; no per-engine lifecycle or invalidation.
pub(super) fn claims(name: &str) -> Claims {
    claims_with_cache(CACHE.get_or_init(Cache::default), name)
}

fn claims_with_cache(cache: &Cache, name: &str) -> Claims {
    if name.len() > MAX_CACHED_NAME_BYTES {
        return compute(name);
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
    let claims = compute(name);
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

fn compute(name: &str) -> Claims {
    let mut bits = 0;
    if econ_tests::handles(name) {
        bits |= ECON_TESTS;
    }
    if econ_vol::handles(name) {
        bits |= ECON_VOL;
    }
    if comm::handles(name) {
        bits |= COMM;
    }
    if fuzzy::handles(name) {
        bits |= FUZZY;
    }
    if comm_wave::handles(name) {
        bits |= COMM_WAVE;
    }
    if nnet::handles(name) {
        bits |= NNET;
    }
    if image_color::handles(name) {
        bits |= IMAGE_COLOR;
    }
    if image_basic::registration_handles(name) {
        bits |= IMAGE_BASIC_REGISTRATION_HANDLES;
    }
    if camera::detect::handles(name) {
        bits |= CAMERA_DETECT;
    }
    if image_segment::handles(name) {
        bits |= IMAGE_SEGMENT;
    }
    if image_morph::handles(name) {
        bits |= IMAGE_MORPH;
    }
    if outliers::handles(name) {
        bits |= OUTLIERS;
    }
    if volume::iso::handles(name) {
        bits |= VOLUME_ISO;
    }
    if volume::slice_viewer::handles(name) {
        bits |= VOLUME_SLICE_VIEWER;
    }
    if signal_spectral::handles(name) {
        bits |= SIGNAL_SPECTRAL;
    }
    if control_design::cds_handles(name) {
        bits |= CONTROL_DESIGN_CDS_HANDLES;
    }
    if control_reduce::handles(name) {
        bits |= CONTROL_REDUCE;
    }
    if signal_timedomain::handles(name) {
        bits |= SIGNAL_TIMEDOMAIN;
    }
    if iir::handles(name) {
        bits |= IIR;
    }
    if filter_analysis::handles(name) {
        bits |= FILTER_ANALYSIS;
    }
    if filter_extras::handles(name) {
        bits |= FILTER_EXTRAS;
    }
    if control_response::handles(name) {
        bits |= CONTROL_RESPONSE;
    }
    if graphics_handles::surface_names(name) {
        bits |= GRAPHICS_HANDLES_SURFACE_NAMES;
    }
    if plots_2d_more::handles(name) {
        bits |= PLOTS_2D_MORE;
    }
    if plots_compose::handles(name) {
        bits |= PLOTS_COMPOSE;
    }
    if plots_compose::no_output(name) {
        bits |= PLOTS_COMPOSE_NO_OUTPUT;
    }
    if nnet_plots::handles(name) {
        bits |= NNET_PLOTS;
    }
    if stats_plots::handles(name) {
        bits |= STATS_PLOTS;
    }
    if dist_fit::handles(name) {
        bits |= DIST_FIT;
    }
    if wavelet::handles(name) {
        bits |= WAVELET;
    }
    if parallel::handles(name) {
        bits |= PARALLEL;
    }
    if linear_models::handles(name) {
        bits |= LINEAR_MODELS;
    }
    if stats_tests::handles(name) {
        bits |= STATS_TESTS;
    }
    if stats_gaps::handles(name) {
        bits |= STATS_GAPS;
    }
    if mpc::handles(name) {
        bits |= MPC;
    }
    if eig_more::handles(name) {
        bits |= EIG_MORE;
    }
    if character_values::keeps_character_class(name) {
        bits |= CHARACTER_VALUES_KEEPS_CHARACTER_CLASS;
    }
    if number_theory::handles(name) {
        bits |= NUMBER_THEORY;
    }
    if spline_toolbox::handles(name) {
        bits |= SPLINE_TOOLBOX;
    }
    if pde::handles(name) {
        bits |= PDE;
    }
    if pde_geometry::handles(name) {
        bits |= PDE_GEOMETRY;
    }
    if pde_model::handles(name) {
        bits |= PDE_MODEL;
    }
    if strings::handles(name) {
        bits |= STRINGS;
    }
    if reductions::handles(name) {
        bits |= REDUCTIONS;
    }
    if graphics_ticks::is_tick_or_colororder(name) {
        bits |= GRAPHICS_TICKS_IS_TICK_OR_COLORORDER;
    }
    if stats_models::NAMES.contains(&name) {
        bits |= STATS_MODELS;
    }
    if econ_vol::METHODS.contains(&name) {
        bits |= ECON_VOL_METHODS;
    }
    Claims(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        let mut names: Vec<_> = include_str!("../../tests/fixtures/builtin-claims-names.txt")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once(':').map(|(_, names)| names))
            .flat_map(str::split_whitespace)
            .chain(crate::session::FUNCTIONS.iter().copied())
            .map(str::to_owned)
            .collect();
        names.extend((0..20).map(|i| format!("not_a_builtin_claim_{i}")));
        names.extend([
            String::new(),
            "x".repeat(200),
            "x".repeat(MAX_CACHED_NAME_BYTES + 1),
            "sqrt".repeat(100_000),
            "平方根".into(),
            "λ".into(),
            "🦀".into(),
            "\0".into(),
            "sqrt\0".into(),
            " randn".into(),
            "randn\n".into(),
            "SQRT".into(),
            "Randn".into(),
            "foo::sqrt".into(),
        ]);
        names.sort();
        names.dedup();
        assert!(names.len() >= 300);
        names
    }

    // Call every original predicate directly, independently of compute's bit assembly.
    fn direct(name: &str) -> Claims {
        let predicates = [
            (ECON_TESTS, econ_tests::handles(name)),
            (ECON_VOL, econ_vol::handles(name)),
            (COMM, comm::handles(name)),
            (FUZZY, fuzzy::handles(name)),
            (COMM_WAVE, comm_wave::handles(name)),
            (NNET, nnet::handles(name)),
            (IMAGE_COLOR, image_color::handles(name)),
            (
                IMAGE_BASIC_REGISTRATION_HANDLES,
                image_basic::registration_handles(name),
            ),
            (CAMERA_DETECT, camera::detect::handles(name)),
            (IMAGE_SEGMENT, image_segment::handles(name)),
            (IMAGE_MORPH, image_morph::handles(name)),
            (OUTLIERS, outliers::handles(name)),
            (VOLUME_ISO, volume::iso::handles(name)),
            (VOLUME_SLICE_VIEWER, volume::slice_viewer::handles(name)),
            (SIGNAL_SPECTRAL, signal_spectral::handles(name)),
            (
                CONTROL_DESIGN_CDS_HANDLES,
                control_design::cds_handles(name),
            ),
            (CONTROL_REDUCE, control_reduce::handles(name)),
            (SIGNAL_TIMEDOMAIN, signal_timedomain::handles(name)),
            (IIR, iir::handles(name)),
            (FILTER_ANALYSIS, filter_analysis::handles(name)),
            (FILTER_EXTRAS, filter_extras::handles(name)),
            (CONTROL_RESPONSE, control_response::handles(name)),
            (
                GRAPHICS_HANDLES_SURFACE_NAMES,
                graphics_handles::surface_names(name),
            ),
            (PLOTS_2D_MORE, plots_2d_more::handles(name)),
            (PLOTS_COMPOSE, plots_compose::handles(name)),
            (PLOTS_COMPOSE_NO_OUTPUT, plots_compose::no_output(name)),
            (NNET_PLOTS, nnet_plots::handles(name)),
            (STATS_PLOTS, stats_plots::handles(name)),
            (DIST_FIT, dist_fit::handles(name)),
            (WAVELET, wavelet::handles(name)),
            (PARALLEL, parallel::handles(name)),
            (LINEAR_MODELS, linear_models::handles(name)),
            (STATS_TESTS, stats_tests::handles(name)),
            (STATS_GAPS, stats_gaps::handles(name)),
            (MPC, mpc::handles(name)),
            (EIG_MORE, eig_more::handles(name)),
            (
                CHARACTER_VALUES_KEEPS_CHARACTER_CLASS,
                character_values::keeps_character_class(name),
            ),
            (NUMBER_THEORY, number_theory::handles(name)),
            (SPLINE_TOOLBOX, spline_toolbox::handles(name)),
            (PDE, pde::handles(name)),
            (PDE_GEOMETRY, pde_geometry::handles(name)),
            (PDE_MODEL, pde_model::handles(name)),
            (STRINGS, strings::handles(name)),
            (REDUCTIONS, reductions::handles(name)),
            (
                GRAPHICS_TICKS_IS_TICK_OR_COLORORDER,
                graphics_ticks::is_tick_or_colororder(name),
            ),
            (STATS_MODELS, stats_models::NAMES.contains(&name)),
            (ECON_VOL_METHODS, econ_vol::METHODS.contains(&name)),
        ];
        let mut bits = 0;
        let mut seen = 0;
        for (bit, claimed) in predicates {
            assert_eq!(bit.count_ones(), 1);
            assert_eq!(seen & bit, 0, "duplicate claim bit for {name:?}");
            seen |= bit;
            if claimed {
                bits |= bit;
            }
        }
        Claims(bits)
    }

    #[test]
    fn builtin_claims_equal_direct_predicates_and_repeat() {
        let mut covered = 0;
        for name in names() {
            let expected = direct(&name);
            let actual = claims(&name);
            assert_eq!(actual, expected, "{name:?}");
            assert_eq!(claims(&name), actual, "repeat {name:?}");
            covered |= actual.0;
        }
        assert_eq!(
            covered,
            (1u128 << 47) - 1,
            "every predicate needs a positive case"
        );
        // Overlapping predicates and the name-only part of a mixed object guard.
        assert!(claims("fliplr").has(STRINGS));
        assert!(claims("fliplr").has(CHARACTER_VALUES_KEEPS_CHARACTER_CLASS));
        assert!(!claims("sim").has(NNET));
        assert!(claims("margin").has(STATS_MODELS));
        assert!(claims("margin").has(CONTROL_RESPONSE));
    }

    #[test]
    fn builtin_claims_full_cache_and_long_names_match_cached_answers() {
        let cached = Cache::default();
        let full = Cache::default();
        let existing = claims_with_cache(&full, "sqrt");
        for i in 1..MAX_CACHED_NAMES {
            claims_with_cache(&full, &format!("not_a_cached_builtin_{i}"));
        }
        assert_eq!(full.read().unwrap().len(), MAX_CACHED_NAMES);
        for name in names() {
            let expected = direct(&name);
            assert_eq!(
                claims_with_cache(&cached, &name),
                expected,
                "cached {name:?}"
            );
            assert_eq!(
                claims_with_cache(&cached, &name),
                expected,
                "repeat {name:?}"
            );
            assert_eq!(claims_with_cache(&full, &name), expected, "full {name:?}");
        }
        assert_eq!(full.read().unwrap().len(), MAX_CACHED_NAMES);
        assert_eq!(claims_with_cache(&full, "sqrt"), existing);
        assert!(!full.read().unwrap().contains_key("randn"));
        assert!(
            cached
                .read()
                .unwrap()
                .keys()
                .all(|name| name.len() <= MAX_CACHED_NAME_BYTES)
        );
        assert!(
            !cached
                .read()
                .unwrap()
                .contains_key(&"x".repeat(MAX_CACHED_NAME_BYTES + 1)[..])
        );
    }

    #[test]
    fn builtin_claims_concurrent_misses_respect_cap() {
        let cache = Cache::default();
        std::thread::scope(|scope| {
            for worker in 0..4 {
                let cache = &cache;
                scope.spawn(move || {
                    for i in 0..MAX_CACHED_NAMES / 2 {
                        let name = format!("not_a_builtin_worker_{worker}_{i}");
                        assert_eq!(claims_with_cache(cache, &name), Claims::default());
                        assert_eq!(claims_with_cache(cache, "fliplr"), direct("fliplr"));
                    }
                });
            }
        });
        assert_eq!(cache.read().unwrap().len(), MAX_CACHED_NAMES);
    }
}
