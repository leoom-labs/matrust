//! Ordered family registry of the builtin dispatch chain
//! (`Engine::builtin_dispatch_chain`, src/engine.rs).
//!
//! Each `FAMILIES_RUN_n` is one run of consecutive `family:*` branches of the
//! chain, in chain order; the chain loops over it with
//! `trace.opt(entry.label, (entry.call)(..))`, so the dispatch trace
//! (tests/fixtures/dispatch-dump.txt) is the same as with inline branches.
//! Everything between two runs (fast paths, prehooks, guards, claims,
//! name-specific code) stays inline in the chain.
//!
//! Each adapter keeps its family's own pre-check (`handles`, `accepts`, ...)
//! and maps the family's return shape to `Option<Value>` exactly as the inline
//! branch did; `Ok(None)` falls through to the next branch. Plain `fn`
//! pointers: no allocation and no argument copy per call. Adapters for `fam_b`
//! and `fam_c` live here; `fam_cplx_poly` and `fam_sparse_fns` stay in
//! `src/engine.rs` (`engine` group under Option B).
//!
//! Two families take the argument list by value and hand it back (converted,
//! for `typed_functions`) when they decline: `sparse_fns` and
//! `typed_functions`. Borrowing would need a copy, and an owned `Vec` in every
//! entry's signature cannot serve `shape_arguments`, which gets the chain's
//! borrowed text arguments; so those two use [`FamilyArgsFn`] (`&mut Vec`,
//! moved out and back, no copy) in their own `FAMILIES_ARGS_RUN_n`.

use crate::Result;
use crate::engine::blocksim::BlocksimOpsExt;
use crate::engine::builtin_claims;
use crate::engine::control_lti::ControlLtiExt;
use crate::engine::files_more::FilesMoreExt;
use crate::engine::hooks::{
    BareNameFn, BinaryEntry, ChainEntry, ChainFn, ChainOutcome, ClaimCallFn, ClaimEntry, ClaimRun,
    ConcatEntry, EvalBareEntry, EvalExprEntry, EvalExprFn, ExecStmtEntry, ExecStmtFn, ExtStateMap,
    FamilyArgsEntry, FamilyArgsFn, FamilyEntry, FamilyFn, FamilyHooks, FigurePointerFamCHooks,
    GraphicsFamCHooks, HandleBuiltinEntry, ImageBuffer, IndexEntry, ObjectCallEntry, ObjectCallFn,
    OutputsEntry, OutputsFn, OutputsValuesEntry, StructFamHooks, TransposeEntry, UnaryEntry,
    UnaryOutcome,
};
use crate::engine::image_basic::ImageBasicExt;
use crate::engine::image_morph::ImageMorphExt;
use crate::engine::ode::OdeExt;
use crate::engine::ode_more::OdeMoreExt;
use crate::engine::readers::ReadersExt;
use crate::engine::stats_dist::StatsDistExt;
use crate::engine::stats_gaps::StatsGapsExt;
use crate::engine::stats_models::StatsModelsExt;
use crate::engine::stats_more::StatsMoreExt;
use crate::engine::stats_tests::StatsTestsExt;
use crate::engine::{
    Engine, Execution, Value, blocksim, blocksim_a1, blocksim_input, blocksim_sf, camera,
    categorical_fns, control_design, control_lti, control_reduce, control_response, curve_fit,
    dicom, dist_fit, dist_objects, econ, econ_app_hooks, econ_tests, econ_vol, fuzzy,
    fuzzy_app_hooks, image_arith, image_basic, image_blocks, image_brisque, image_cform,
    image_color, image_color_diff, image_colorchecker, image_convert_rest, image_cpselect,
    image_deblur, image_demosaic, image_display_query, image_esfr, image_esfr_plot,
    image_esfr_sharp, image_exr, image_hdr, image_hdr_interfile, image_icc, image_index_rest,
    image_indexed_cmap, image_ipt_utils, image_metrics, image_morph, image_nifti, image_niqe,
    image_nitf, image_overlays, image_plots_misc, image_quadtree, image_raw, image_regionprops3,
    image_roi, image_roi_legacy, image_roi_math, image_rset, image_seg_metrics, image_segment,
    image_tiffobj, image_tonemap, image_tool_panels, image_viewers, image_volume_filters,
    image_volume_geom, image_volume_gradient, image_volume_morph, implay, import_options,
    linear_models, mpc, mpc_app_hooks, nd, neural_app_hooks, nnet, nnet_plots, objects, ode,
    optim_con, optim_global, optim_nl, outliers, pde, pde_geometry, pde_model, profiler, readers,
    registration, set_operations, stats_gaps, stats_plots, string_class, sysid, ui_components,
    value_equality, video, volume, volume_seg, volume_viewer3d, wavelet,
};
use crate::plot::{ImageDataClass, RoiObject};
use crate::syntax::{Evaluation, Expr, PathStep, Token};
use crate::{Array, GraphicsHandle};

const fn entry(label: &'static str, call: FamilyFn) -> FamilyEntry {
    FamilyEntry { label, call }
}

const fn args_entry(label: &'static str, call: FamilyArgsFn) -> FamilyArgsEntry {
    FamilyArgsEntry { label, call }
}

const fn chain_entry(label: &'static str, call: ChainFn) -> ChainEntry {
    ChainEntry { label, call }
}

const fn claim_entry(bit: u128, label: &'static str, call: ClaimCallFn) -> ClaimEntry {
    ClaimEntry { bit, label, call }
}

const fn claim_run(entries: &'static [ClaimEntry]) -> ClaimRun {
    let mut mask = 0u128;
    let mut i = 0;
    while i < entries.len() {
        mask |= entries[i].bit;
        i += 1;
    }
    ClaimRun { mask, entries }
}

/// Prehooks after `guard:repmat_empty`, before `FAMILIES_RUN_1`.
static PREHOOKS_RUN_1: &[ChainEntry] = &[
    // imref2d and the 2-D transformation objects: before the string
    // functions (contains) and the generic object queries (isa, ...).
    chain_entry("prehook:registration", chain_registration),
    // cameraIntrinsics, cameraParameters and the calibration functions.
    chain_entry("prehook:camera", chain_camera),
    // Tiff objects: before close, read and the generic object queries.
    chain_entry("prehook:image_tiffobj", chain_image_tiffobj),
    chain_entry("prehook:sysid", chain_sysid),
];

/// After `FAMILIES_RUN_1`, before `claims:COMM`.
static CLAIMS_ECON_RUN: &[ChainEntry] = &[
    chain_entry("claims:ECON_TESTS", chain_econ_tests),
    chain_entry("claims:ECON_VOL", chain_econ_vol),
];

/// Between `claims:COMM` and `claims:COMM_WAVE`.
static CLAIMS_FUZZY_RUN: ClaimRun = claim_run(&[claim_entry(
    builtin_claims::FUZZY,
    "claims:FUZZY",
    claim_fuzzy,
)]);

/// After `claims:COMM_WAVE`, before `FAMILIES_RUN_2`.
static CLAIMS_MPC_NNET_RUN: &[ChainEntry] = &[
    chain_entry("object:mpc_sim", chain_mpc_sim),
    chain_entry("claims:NNET", chain_nnet),
];

/// After `objects:margin_edge`, before `FAMILIES_RUN_3`.
static CLAIMS_RUN_1: ClaimRun = claim_run(&[claim_entry(
    builtin_claims::IMAGE_DEBLUR,
    "claims:IMAGE_DEBLUR",
    claim_image_deblur,
)]);

/// After `FAMILIES_RUN_3`, before `claims:FIGURE_POINTER`.
static CLAIMS_RUN_2: ClaimRun = claim_run(&[
    claim_entry(
        builtin_claims::IMAGE_METRICS,
        "claims:IMAGE_METRICS",
        claim_image_metrics,
    ),
    claim_entry(
        builtin_claims::IMAGE_SEG_METRICS,
        "claims:IMAGE_SEG_METRICS",
        claim_image_seg_metrics,
    ),
    claim_entry(
        builtin_claims::IMAGE_VOLUME_FILTERS,
        "claims:IMAGE_VOLUME_FILTERS",
        claim_image_volume_filters,
    ),
    claim_entry(
        builtin_claims::IMAGE_VOLUME_GRADIENT,
        "claims:IMAGE_VOLUME_GRADIENT",
        claim_image_volume_gradient,
    ),
    claim_entry(
        builtin_claims::IMAGE_CONVERT_REST,
        "claims:IMAGE_CONVERT_REST",
        claim_image_convert_rest,
    ),
    claim_entry(
        builtin_claims::IMAGE_INDEX_REST,
        "claims:IMAGE_INDEX_REST",
        claim_image_index_rest,
    ),
    claim_entry(
        builtin_claims::IMAGE_IPT_UTILS,
        "claims:IMAGE_IPT_UTILS",
        claim_image_ipt_utils,
    ),
    claim_entry(
        builtin_claims::IMAGE_VOLUME_GEOM,
        "claims:IMAGE_VOLUME_GEOM",
        claim_image_volume_geom,
    ),
    claim_entry(
        builtin_claims::IMAGE_VOLUME_MORPH,
        "claims:IMAGE_VOLUME_MORPH",
        claim_image_volume_morph,
    ),
    claim_entry(
        builtin_claims::IMAGE_NIQE,
        "claims:IMAGE_NIQE",
        claim_image_niqe,
    ),
    claim_entry(
        builtin_claims::IMAGE_BRISQUE,
        "claims:IMAGE_BRISQUE",
        claim_image_brisque,
    ),
    claim_entry(
        builtin_claims::IMAGE_ESFR,
        "claims:IMAGE_ESFR",
        claim_image_esfr,
    ),
    claim_entry(
        builtin_claims::IMAGE_ESFR_SHARP,
        "claims:IMAGE_ESFR_SHARP",
        claim_image_esfr_sharp,
    ),
    claim_entry(
        builtin_claims::IMAGE_ESFR_PLOT,
        "claims:IMAGE_ESFR_PLOT",
        claim_image_esfr_plot,
    ),
    claim_entry(
        builtin_claims::IMAGE_OVERLAYS,
        "claims:IMAGE_OVERLAYS",
        claim_image_overlays,
    ),
    claim_entry(
        builtin_claims::IMAGE_DISPLAY_QUERY,
        "claims:IMAGE_DISPLAY_QUERY",
        claim_image_display_query,
    ),
    claim_entry(
        builtin_claims::VOLUME_SEG,
        "claims:VOLUME_SEG",
        claim_volume_seg,
    ),
    claim_entry(
        builtin_claims::VOLUME_VIEWER3D,
        "claims:VOLUME_VIEWER3D",
        claim_volume_viewer3d,
    ),
]);

/// After `claims:FIGURE_POINTER`, before `FAMILIES_RUN_4`.
static CLAIMS_RUN_3: ClaimRun = claim_run(&[
    claim_entry(
        builtin_claims::IMAGE_COLOR,
        "claims:IMAGE_COLOR",
        claim_image_color,
    ),
    claim_entry(
        builtin_claims::IMAGE_ROI_MATH,
        "claims:IMAGE_ROI_MATH",
        claim_image_roi_math,
    ),
    claim_entry(
        builtin_claims::IMAGE_ROI,
        "claims:IMAGE_ROI",
        claim_image_roi,
    ),
    claim_entry(
        builtin_claims::IMAGE_ROI_LEGACY,
        "claims:IMAGE_ROI_LEGACY",
        claim_image_roi_legacy,
    ),
    claim_entry(
        builtin_claims::IMAGE_VIEWERS,
        "claims:IMAGE_VIEWERS",
        claim_image_viewers,
    ),
    claim_entry(
        builtin_claims::IMAGE_TOOL_PANELS,
        "claims:IMAGE_TOOL_PANELS",
        claim_image_tool_panels,
    ),
    claim_entry(
        builtin_claims::IMAGE_CPSELECT,
        "claims:IMAGE_CPSELECT",
        claim_image_cpselect,
    ),
    claim_entry(
        builtin_claims::IMAGE_HDR_INTERFILE,
        "claims:IMAGE_HDR_INTERFILE",
        claim_image_hdr_interfile,
    ),
    claim_entry(
        builtin_claims::IMAGE_EXR,
        "claims:IMAGE_EXR",
        claim_image_exr,
    ),
    claim_entry(
        builtin_claims::IMAGE_REGIONPROPS3,
        "claims:IMAGE_REGIONPROPS3",
        claim_image_regionprops3,
    ),
    claim_entry(
        builtin_claims::IMAGE_NITF,
        "claims:IMAGE_NITF",
        claim_image_nitf,
    ),
    claim_entry(
        builtin_claims::IMAGE_RAW,
        "claims:IMAGE_RAW",
        claim_image_raw,
    ),
    claim_entry(
        builtin_claims::IMAGE_RSET,
        "claims:IMAGE_RSET",
        claim_image_rset,
    ),
    claim_entry(
        builtin_claims::IMAGE_NIFTI,
        "claims:IMAGE_NIFTI",
        claim_image_nifti,
    ),
]);

/// After `FAMILIES_RUN_4`, before `FAMILIES_RUN_5`.
static CLAIMS_RUN_4: ClaimRun = claim_run(&[
    claim_entry(
        builtin_claims::IMAGE_ARITH,
        "claims:IMAGE_ARITH",
        claim_image_arith,
    ),
    claim_entry(
        builtin_claims::IMAGE_BLOCKS,
        "claims:IMAGE_BLOCKS",
        claim_image_blocks,
    ),
]);

/// After `FAMILIES_RUN_5`, before `FAMILIES_RUN_6`.
static CLAIMS_RUN_5: ClaimRun = claim_run(&[
    claim_entry(
        builtin_claims::IMAGE_BASIC_REGISTRATION_HANDLES,
        "claims:IMAGE_BASIC_REGISTRATION_HANDLES",
        claim_image_basic_registration,
    ),
    // Before the N-D and class guards: images are N-D and integer-typed.
    claim_entry(
        builtin_claims::CAMERA_DETECT,
        "claims:CAMERA_DETECT",
        claim_camera_detect,
    ),
    claim_entry(
        builtin_claims::IMAGE_SEGMENT,
        "claims:IMAGE_SEGMENT",
        claim_image_segment,
    ),
    claim_entry(
        builtin_claims::IMAGE_MORPH,
        "claims:IMAGE_MORPH",
        claim_image_morph,
    ),
    // Before the datetime dispatch: timetables and duration windows.
    claim_entry(builtin_claims::OUTLIERS, "claims:OUTLIERS", claim_outliers),
]);

/// After `FAMILIES_RUN_7`, before `object:model_workspace`.
static CLAIMS_RUN_6: ClaimRun = claim_run(&[
    claim_entry(
        builtin_claims::VOLUME_ISO,
        "claims:VOLUME_ISO",
        claim_volume_iso,
    ),
    claim_entry(
        builtin_claims::VOLUME_SLICE_VIEWER,
        "claims:VOLUME_SLICE_VIEWER",
        claim_volume_slice_viewer,
    ),
]);

/// After `claims:SIGNAL_SPECTRAL`, before `claims:SIGNAL_TIMEDOMAIN`.
static CLAIMS_RUN_7: ClaimRun = claim_run(&[
    claim_entry(
        builtin_claims::CONTROL_DESIGN_CDS_HANDLES,
        "claims:CONTROL_DESIGN_CDS_HANDLES",
        claim_control_design_cds,
    ),
    claim_entry(
        builtin_claims::CONTROL_REDUCE,
        "claims:CONTROL_REDUCE",
        claim_control_reduce,
    ),
]);

/// After `claims:FILTER_EXTRAS`, before `claims:GRAPHICS_HANDLES_SURFACE_NAMES`.
static CLAIMS_RUN_8: ClaimRun = claim_run(&[claim_entry(
    builtin_claims::CONTROL_RESPONSE,
    "claims:CONTROL_RESPONSE",
    claim_control_response,
)]);

/// After `FAMILIES_RUN_8`, before `claims:WAVELET`.
static CLAIMS_RUN_9: ClaimRun = claim_run(&[
    claim_entry(
        builtin_claims::NNET_PLOTS,
        "claims:NNET_PLOTS",
        claim_nnet_plots,
    ),
    claim_entry(
        builtin_claims::STATS_PLOTS,
        "claims:STATS_PLOTS",
        claim_stats_plots,
    ),
    claim_entry(builtin_claims::DIST_FIT, "claims:DIST_FIT", claim_dist_fit),
]);

/// After `claims:PARALLEL`, before `name:designfilt`.
static CLAIMS_RUN_10: ClaimRun = claim_run(&[claim_entry(
    builtin_claims::LINEAR_MODELS,
    "claims:LINEAR_MODELS",
    claim_linear_models,
)]);

/// After `FAMILIES_RUN_12`, before `FAMILIES_ARGS_RUN_2`.
static CLAIMS_RUN_11: ClaimRun = claim_run(&[
    claim_entry(
        builtin_claims::STATS_TESTS,
        "claims:STATS_TESTS",
        claim_stats_tests,
    ),
    // Before the generic integer/single conversion: the module applies
    // its own class rule, the same for every output count.
    claim_entry(
        builtin_claims::STATS_GAPS,
        "claims:STATS_GAPS",
        claim_stats_gaps,
    ),
    claim_entry(
        builtin_claims::STATS_MODELS,
        "claims:STATS_MODELS",
        claim_stats_models,
    ),
    claim_entry(builtin_claims::MPC, "claims:MPC", claim_mpc),
]);

/// After `FAMILIES_RUN_17`, before `FAMILIES_RUN_18`.
static CLAIMS_RUN_12: ClaimRun = claim_run(&[
    claim_entry(builtin_claims::PDE, "claims:PDE", claim_pde),
    claim_entry(
        builtin_claims::PDE_GEOMETRY,
        "claims:PDE_GEOMETRY",
        claim_pde_geometry,
    ),
    claim_entry(
        builtin_claims::PDE_MODEL,
        "claims:PDE_MODEL",
        claim_pde_model,
    ),
]);

/// After `prehook:sysid`, before the econometrics/communications claims.
static FAMILIES_RUN_1: &[FamilyEntry] = &[entry("family:econ", fam_econ)];

/// After `claims:NNET`, before `objects:margin_edge`.
static FAMILIES_RUN_2: &[FamilyEntry] = &[
    entry("family:wavelet_method", fam_wavelet_method),
    entry("family:curve_fit", fam_curve_fit),
    entry("family:ui_components", fam_ui_components),
    entry("family:dialogs", fam_dialogs),
    entry("family:categorical_fns", fam_categorical_fns),
    entry("family:table_fns", fam_table_fns),
    entry("family:import_options", fam_import_options),
];

/// After `claims:IMAGE_DEBLUR`, before `claims:IMAGE_METRICS`.
static FAMILIES_RUN_3: &[FamilyEntry] = &[
    entry("family:image_cform", fam_image_cform),
    entry("family:image_icc", fam_image_icc),
    entry("family:image_tonemap", fam_image_tonemap),
    entry("family:image_esfr_display", fam_image_esfr_display),
    entry("family:image_colorchecker", fam_image_colorchecker),
    entry("family:image_color_diff", fam_image_color_diff),
    entry("family:image_hdr", fam_image_hdr),
    entry("family:image_plots_misc", fam_image_plots_misc),
];

/// After `claims:IMAGE_NIFTI`, before `claims:IMAGE_ARITH`.
static FAMILIES_RUN_4: &[FamilyEntry] = &[entry("family:image_demosaic", fam_image_demosaic)];

/// After `claims:IMAGE_BLOCKS`, before `claims:IMAGE_BASIC_REGISTRATION_HANDLES`.
static FAMILIES_RUN_5: &[FamilyEntry] = &[
    entry("family:image_quadtree", fam_image_quadtree),
    entry("family:image_indexed_cmap", fam_image_indexed_cmap),
];

/// After `claims:OUTLIERS`, before `name:repmat_sparse`.
static FAMILIES_RUN_6: &[FamilyEntry] = &[entry("family:datetime_fns", fam_datetime_fns)];

/// After `name:repmat_sparse`, before `guard:string_class`.
static FAMILIES_ARGS_RUN_1: &[FamilyArgsEntry] = &[args_entry(
    "family:sparse_fns",
    crate::engine::fam_sparse_fns,
)];

/// After `guard:string_class`, before `claims:VOLUME_ISO`.
static FAMILIES_RUN_7: &[FamilyEntry] = &[
    entry("family:string_class", fam_string_class),
    // Image functions take H-by-W-by-C arrays: before the N-D guard.
    entry("family:image_basic", fam_image_basic),
];

/// Inside the chain's `nd::needs_dispatch` check, after `guard:nd`; the chain
/// records `~family:nd` when it falls through (before `claims:SIGNAL_SPECTRAL`).
static FAMILIES_ND_RUN: &[FamilyEntry] = &[entry("family:nd", fam_nd)];

/// After `claims:PLOTS_COMPOSE` (and the browser branches), before `claims:NNET_PLOTS`.
static FAMILIES_RUN_8: &[FamilyEntry] = &[
    entry("family:control_lti", fam_control_lti),
    entry("family:cplx_poly", crate::engine::fam_cplx_poly),
];

/// After `name:designfilt`, before `name:circshift_string`.
static FAMILIES_RUN_9: &[FamilyEntry] = &[entry("family:dist_objects", fam_dist_objects)];

/// After `name:circshift_string`, before `name:round_digits`.
static FAMILIES_RUN_10: &[FamilyEntry] = &[entry("family:objects", fam_objects)];

/// After `name:round_digits`, before the chain sets `functions.lng.call_names`.
static FAMILIES_RUN_11: &[FamilyEntry] = &[
    entry("family:cplx_reduce", fam_cplx_reduce),
    entry("family:cell_ops", fam_cell_ops),
    entry("family:lang_extra", fam_lang_extra),
    entry("family:linalg_more", fam_linalg_more),
    entry("family:arrays_more", fam_arrays_more),
    entry("family:misc_more", fam_misc_more),
    entry("family:sci_more", fam_sci_more),
    entry("family:files_more", fam_files_more),
    entry("family:readers", fam_readers),
];

/// After the chain sets `functions.lng.call_names` (names are `&[]` here and
/// in every later run), before `claims:STATS_TESTS`.
static FAMILIES_RUN_12: &[FamilyEntry] = &[
    entry("family:lang_more", fam_lang_more),
    entry("family:host_io", fam_host_io),
];

/// After `claims:MPC`, before `family:eig_more`. `typed_functions` hands back
/// its arguments with integer and single values as doubles.
static FAMILIES_ARGS_RUN_2: &[FamilyArgsEntry] =
    &[args_entry("family:typed_functions", fam_typed_functions)];

/// After `typed_functions`, before `name:run`. With the `EIG_MORE` claim the
/// chain passes the arguments as they were before `typed_functions`.
static FAMILIES_RUN_13: &[FamilyEntry] = &[entry("family:eig_more", fam_eig_more)];

/// After `claims:CHARACTER_VALUES_KEEPS_CHARACTER_CLASS`, before `name:isequal`.
static FAMILIES_RUN_14: &[FamilyEntry] = &[
    entry("family:complex_math", fam_complex_math),
    entry("family:core_more", fam_core_more),
    entry("family:elementary", fam_elementary),
    entry("family:stats_more", fam_stats_more),
    entry("family:stats_dist", fam_stats_dist),
    entry("family:special_fns", fam_special_fns),
];

/// After `claims:SPLINE_TOOLBOX`, before `name:polyval`.
static FAMILIES_RUN_15: &[FamilyEntry] = &[
    entry("family:poly_interp", fam_poly_interp),
    entry("family:optim_con", fam_optim_con),
    entry("family:optim_global", fam_optim_global),
    entry("family:optim_nl", fam_optim_nl),
];

/// After `name:fourier`, before `name:ismember`.
static FAMILIES_RUN_16: &[FamilyEntry] = &[entry("family:set_operations", fam_set_operations)];

/// After `name:isempty`, before `claims:PDE`.
static FAMILIES_RUN_17: &[FamilyEntry] = &[
    entry("family:handles", fam_handles),
    entry("family:shape_queries", fam_shape_queries),
    entry("family:logarithms", fam_logarithms),
    entry("family:trig_more", fam_trig_more),
    entry("family:env_files", fam_env_files),
    entry("family:file_io", fam_file_io),
    entry("family:strings2", fam_strings2),
    entry("family:lang_utils", fam_lang_utils),
    entry("family:ode", fam_ode),
    entry("family:blocksim", fam_blocksim),
];

/// After `claims:PDE_MODEL`, before `guard:script_path`.
static FAMILIES_RUN_18: &[FamilyEntry] = &[
    entry("family:ode_more", fam_ode_more),
    entry("family:dates", fam_dates),
    entry("family:quadrature", fam_quadrature),
    entry("family:iter_solvers", fam_iter_solvers),
];

/// After `guard:script_path`, before `name:complex_divide`.
static FAMILIES_RUN_19: &[FamilyEntry] = &[
    entry("family:graphics_handles", fam_graphics_handles),
    entry("family:container_values", fam_container_values),
    entry("family:structs", fam_structs),
    entry("family:errors", fam_errors),
];

/// After `name:complex_divide`, before `claims:STRINGS`.
static FAMILIES_RUN_20: &[FamilyEntry] = &[
    entry("family:linear_algebra2", fam_linear_algebra2),
    entry("family:script_paths", fam_script_paths),
];

/// After `name:accumarray_apply`, before `guard:text_arguments`.
static FAMILIES_RUN_21: &[FamilyEntry] = &[
    entry("family:matrix_build", fam_matrix_build),
    // Typed numeric consumers run before legacy text-option projection.
    // In particular, double(char) must not first decode UTF-16 into UTF-8.
    entry("family:complex_values", fam_complex_values),
    entry("family:logical_values", fam_logical_values),
];

/// After `name:repmat`, before `name:save_load`; gets the text arguments of
/// `guard:text_arguments`.
static FAMILIES_RUN_22: &[FamilyEntry] = &[entry("family:shape_arguments", fam_shape_arguments)];

// --- chain & claim adapters ---------------------------------------------------

fn chain_registration(
    e: &mut Engine,
    _claims: u128,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<ChainOutcome> {
    let Some(mut values) = registration::call(e, name, args, 1, out)? else {
        return Ok(ChainOutcome::Skip);
    };
    Ok(ChainOutcome::Return(if values.is_empty() {
        Value::Void
    } else {
        values.swap_remove(0)
    }))
}

fn chain_camera(
    e: &mut Engine,
    _claims: u128,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<ChainOutcome> {
    let Some(mut values) = camera::call(e, name, args, 1, out)? else {
        return Ok(ChainOutcome::Skip);
    };
    Ok(ChainOutcome::Return(if values.is_empty() {
        Value::Void
    } else {
        values.swap_remove(0)
    }))
}

fn chain_image_tiffobj(
    e: &mut Engine,
    claims: u128,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<ChainOutcome> {
    if claims & builtin_claims::IMAGE_TIFFOBJ == 0 {
        return Ok(ChainOutcome::Skip);
    }
    if !image_tiffobj::accepts(e, name, args) {
        return Ok(ChainOutcome::Pass);
    }
    let mut values = image_tiffobj::call(e, name, args, 1, out)?;
    Ok(ChainOutcome::Return(if values.is_empty() {
        Value::Void
    } else {
        values.swap_remove(0)
    }))
}

fn chain_sysid(
    e: &mut Engine,
    _claims: u128,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<ChainOutcome> {
    let Some(mut values) = sysid::call(e, name, args, 1, out)? else {
        return Ok(ChainOutcome::Skip);
    };
    Ok(ChainOutcome::Return(if values.is_empty() {
        Value::Void
    } else {
        values.swap_remove(0)
    }))
}

fn chain_econ_tests(
    e: &mut Engine,
    claims: u128,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<ChainOutcome> {
    if claims & builtin_claims::ECON_TESTS == 0 {
        return Ok(ChainOutcome::Skip);
    }
    Ok(ChainOutcome::Return(
        econ_tests::call(e, name, args, 1, out)?.remove(0),
    ))
}

fn chain_econ_vol(
    e: &mut Engine,
    claims: u128,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<ChainOutcome> {
    if claims & builtin_claims::ECON_VOL == 0 && !econ_vol::method(e, name, args) {
        return Ok(ChainOutcome::Skip);
    }
    Ok(ChainOutcome::Return(
        econ_vol::call(e, name, args, 1, out)?.remove(0),
    ))
}

fn chain_mpc_sim(
    e: &mut Engine,
    _claims: u128,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<ChainOutcome> {
    if name != "sim" {
        return Ok(ChainOutcome::Skip);
    }
    if !args.first().is_some_and(|v| mpc::is_mpc(e, v)) {
        return Ok(ChainOutcome::Pass);
    }
    let outputs = mpc::outputs(e, name, args, 1, out)?;
    e.charge_function_outputs(&outputs)?;
    Ok(ChainOutcome::Return(outputs.into_iter().next().unwrap()))
}

fn chain_nnet(
    e: &mut Engine,
    claims: u128,
    name: &str,
    args: &[Value],
    _out: &mut Execution,
) -> Result<ChainOutcome> {
    if claims & builtin_claims::NNET != 0
        || (name == "sim" && args.first().is_some_and(|v| nnet::is_nnet(e, v)))
    {
        return Ok(ChainOutcome::Return(
            nnet::call(e, name, args, 1)?.remove(0),
        ));
    }
    Ok(ChainOutcome::Skip)
}

fn claim_fuzzy(e: &mut Engine, name: &str, args: &[Value], out: &mut Execution) -> Result<Value> {
    Ok(fuzzy::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_deblur(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_deblur::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_metrics(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_metrics::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_seg_metrics(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_seg_metrics::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_volume_filters(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_volume_filters::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_volume_gradient(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_volume_gradient::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_convert_rest(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_convert_rest::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_index_rest(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_index_rest::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_ipt_utils(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_ipt_utils::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_volume_geom(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_volume_geom::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_volume_morph(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_volume_morph::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_niqe(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_niqe::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_brisque(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_brisque::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_esfr(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_esfr::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_esfr_sharp(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_esfr_sharp::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_esfr_plot(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_esfr_plot::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_overlays(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_overlays::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_display_query(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_display_query::call(e, name, args, 1, out)?.remove(0))
}

fn claim_volume_seg(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(volume_seg::call(e, name, args, 1, out)?.remove(0))
}

fn claim_volume_viewer3d(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(volume_viewer3d::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_color(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_color::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_roi_math(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_roi_math::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_roi(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_roi::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_roi_legacy(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_roi_legacy::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_viewers(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_viewers::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_tool_panels(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_tool_panels::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_cpselect(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_cpselect::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_hdr_interfile(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_hdr_interfile::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_exr(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_exr::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_regionprops3(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_regionprops3::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_nitf(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_nitf::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_raw(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_raw::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_rset(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_rset::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_nifti(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_nifti::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_arith(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_arith::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_blocks(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_blocks::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_basic_registration(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_basic::registration_call(e, name, args, 1, out)?.remove(0))
}

fn claim_camera_detect(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(camera::detect::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_segment(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(image_segment::call(e, name, args, 1, out)?.remove(0))
}

fn claim_image_morph(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(e.image_morph_call(name, args, 1, out)?.remove(0))
}

fn claim_outliers(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(outliers::call(e, name, args, 1, out)?.remove(0))
}

fn claim_volume_iso(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(volume::iso::call(e, name, args, 1, out)?.remove(0))
}

fn claim_volume_slice_viewer(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(volume::slice_viewer::call(e, name, args, 1, out)?.remove(0))
}

fn claim_control_design_cds(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(control_design::cds_call(e, name, args, 1, out)?.remove(0))
}

fn claim_control_reduce(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(control_reduce::call(e, name, args, 1, out)?.remove(0))
}

fn claim_control_response(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(control_response::call(e, name, args, 1, out)?.remove(0))
}

fn claim_nnet_plots(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(nnet_plots::call(e, name, args, 1, out)?.remove(0))
}

fn claim_stats_plots(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    let mut values = stats_plots::call(e, name, args, 1, out)?;
    Ok(if values.is_empty() {
        Value::Void
    } else {
        values.remove(0)
    })
}

fn claim_dist_fit(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    let mut values = dist_fit::call(e, name, args, 1, out)?;
    Ok(if values.is_empty() {
        Value::Void
    } else {
        values.remove(0)
    })
}

fn claim_linear_models(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(linear_models::call(e, name, args, 1, out)?.remove(0))
}

fn claim_stats_tests(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(e.stt_call(name, args, 1, out)?.remove(0))
}

fn claim_stats_gaps(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _out: &mut Execution,
) -> Result<Value> {
    Ok(e.stats_gaps_call(name, args, 1)?.remove(0))
}

fn claim_stats_models(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    Ok(e.stm_outputs(name, args, 1, out)?.remove(0))
}

fn claim_mpc(e: &mut Engine, name: &str, args: &[Value], out: &mut Execution) -> Result<Value> {
    let outputs = mpc::outputs(e, name, args, 1, out)?;
    e.charge_function_outputs(&outputs)?;
    Ok(outputs.into_iter().next().unwrap())
}

fn claim_pde(e: &mut Engine, name: &str, args: &[Value], out: &mut Execution) -> Result<Value> {
    pde::call(e, name, args, 1, out).map(|mut v| v.remove(0))
}

fn claim_pde_geometry(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    pde_geometry::call(e, name, args, 1, out).map(|mut v| v.remove(0))
}

fn claim_pde_model(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    pde_model::call(e, name, args, 1, out).map(|mut v| v.remove(0))
}

// --- adapters, in chain order -------------------------------------------------

fn fam_econ(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !econ::accepts(e, name, args) {
        return Ok(None);
    }
    Ok(Some(econ::call(e, name, args, 1, out)?.remove(0)))
}

fn fam_wavelet_method(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !wavelet::method(name, args) {
        return Ok(None);
    }
    Ok(Some(wavelet::call(e, name, args, 1, out)?.swap_remove(0)))
}

fn fam_curve_fit(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    Ok(curve_fit::call(e, name, args, 1, out)?.map(|mut values| {
        if values.is_empty() {
            Value::Void
        } else {
            values.swap_remove(0)
        }
    }))
}

fn fam_ui_components(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    ui_components::call(e, name, args, out)
}

fn fam_dialogs(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.dlg_call(name, args, out)
}

fn fam_categorical_fns(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    Ok(categorical_fns::outputs(e, name, args, 1)?.map(|mut values| values.remove(0)))
}

fn fam_table_fns(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.tbl_call(name, args, names, out)
}

fn fam_import_options(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    import_options::call(e, name, args, out)
}

fn fam_image_cform(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_cform::handles(name) {
        return Ok(None);
    }
    Ok(Some(image_cform::call(e, name, args, 1, out)?.remove(0)))
}

fn fam_image_icc(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_icc::handles(name) {
        return Ok(None);
    }
    Ok(Some(image_icc::call(e, name, args, 1, out)?.remove(0)))
}

fn fam_image_tonemap(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_tonemap::handles(name) {
        return Ok(None);
    }
    Ok(Some(image_tonemap::call(e, name, args, 1, out)?.remove(0)))
}

/// displayChart(chart, ...) with an esfrChart; the name alone is colorChecker's.
fn fam_image_esfr_display(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_esfr::displays(e, name, args) {
        return Ok(None);
    }
    Ok(Some(image_esfr::call(e, name, args, 1, out)?.remove(0)))
}

fn fam_image_colorchecker(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_colorchecker::handles(name) {
        return Ok(None);
    }
    Ok(Some(
        image_colorchecker::call(e, name, args, 1, out)?.remove(0),
    ))
}

fn fam_image_color_diff(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_color_diff::handles(name) {
        return Ok(None);
    }
    Ok(Some(
        image_color_diff::call(e, name, args, 1, out)?.remove(0),
    ))
}

fn fam_image_hdr(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_hdr::handles(name) {
        return Ok(None);
    }
    Ok(Some(image_hdr::call(e, name, args, 1, out)?.remove(0)))
}

fn fam_image_plots_misc(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_plots_misc::handles(name) {
        return Ok(None);
    }
    Ok(Some(
        image_plots_misc::call(e, name, args, 1, out)?.remove(0),
    ))
}

fn fam_image_demosaic(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_demosaic::handles(name) {
        return Ok(None);
    }
    Ok(Some(image_demosaic::call(e, name, args, 1, out)?.remove(0)))
}

fn fam_image_quadtree(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_quadtree::handles(name) {
        return Ok(None);
    }
    Ok(Some(image_quadtree::call(e, name, args, 1, out)?.remove(0)))
}

fn fam_image_indexed_cmap(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !image_indexed_cmap::handles(name) {
        return Ok(None);
    }
    let mut values = image_indexed_cmap::call(e, name, args, 1, out)?;
    Ok(Some(if values.is_empty() {
        Value::Void
    } else {
        values.remove(0)
    }))
}

fn fam_datetime_fns(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.dtm_call(name, args, out)
}

fn fam_string_class(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.str_call(name, args, out)
}

fn fam_image_basic(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.image_basic_call(name, args)
}

fn fam_nd(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    nd::call(e, name, args, out)
}

fn fam_control_lti(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.ctl_call(name, args, out)
}

fn fam_dist_objects(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    dist_objects::call(e, name, args)
}

fn fam_objects(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.obj_call(name, args, out)
}

fn fam_cplx_reduce(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.cxr_call(name, args, out)
}

fn fam_cell_ops(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.cel_call(name, args, out)
}

fn fam_lang_extra(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.lg3_call(name, args, out)
}

fn fam_linalg_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.lax_call(name, args, out)
}

fn fam_arrays_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.arx_call(name, args)
}

fn fam_misc_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.msc_call(name, args)
}

fn fam_sci_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.sc2_call(name, args, out)
}

fn fam_files_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.fl2_call(name, args, out)
}

fn fam_readers(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.rdx_call(name, args, out)
}

fn fam_lang_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.lng_call(name, args, out)
}

fn fam_host_io(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.hostio_call(name, args, out)
}

/// Moves the arguments out; on decline puts back the list `typed_call` returned
/// (integer and single values as doubles).
fn fam_typed_functions(
    e: &mut Engine,
    name: &str,
    args: &mut Vec<Value>,
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    match e.typed_call(name, std::mem::take(args), out)? {
        Ok(value) => Ok(Some(value)),
        Err(passed_on) => {
            *args = passed_on;
            Ok(None)
        }
    }
}

fn fam_eig_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.eigx_call(name, args, out)
}

fn fam_complex_math(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.complex_math_call(name, args)
}

fn fam_core_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.core_more_call(name, args, out)
}

fn fam_elementary(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.everyday_math_call(name, args, out)
}

fn fam_stats_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.statsx_call(name, args)
}

fn fam_stats_dist(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.stats_dist_call(name, args)
}

fn fam_special_fns(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.special_fns_call(name, args)
}

fn fam_poly_interp(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.polyopt_call(name, args, out)
}

fn fam_optim_con(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    optim_con::ocn_call(e, name, args, out)
}

fn fam_optim_global(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    optim_global::og_call(e, name, args, out)
}

fn fam_optim_nl(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    optim_nl::onl_call(e, name, args, out)
}

fn fam_set_operations(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let Some(operation) = set_operations::operation(name) else {
        return Ok(None);
    };
    let values = e.set_operation_call(operation, args, [true, false, false])?;
    e.cel_rows_warning(args, 2, out)?;
    Ok(Some(values.into_iter().next().unwrap()))
}

fn fam_handles(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.handle_call(name, args, out)
}

fn fam_shape_queries(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.shape_query_call(name, args)
}

fn fam_logarithms(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.logarithm_call(name, args)
}

fn fam_trig_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.trigx_call(name, args)
}

fn fam_env_files(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.envx_call(name, args, out)
}

fn fam_file_io(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.fileio_call(name, args, out)
}

fn fam_strings2(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.strings2_call(name, args)
}

fn fam_lang_utils(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.lang_utils_call(name, args, out)
}

fn fam_ode(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.ode_call(name, args, out)
}

fn fam_ode_more(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.od2_call(name, args, out)
}

fn fam_dates(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.datex_call(name, args)
}

fn fam_quadrature(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.quadx_call(name, args, out)
}

fn fam_iter_solvers(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.slv_call(name, args, out)
}

fn fam_graphics_handles(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.graphics_handle_call(name, args, out)
}

fn fam_container_values(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.container_call(name, args)
}

fn fam_structs(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.struct_call(name, args)
}

fn fam_errors(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.error_call(name, args)
}

fn fam_linear_algebra2(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    Ok(e.linalg2_call_with_output(name, args, 1, out)?
        .map(|mut values| values.remove(0)))
}

fn fam_script_paths(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.script_path_call(name, args)
}

fn fam_matrix_build(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.matbuild_call(name, args)
}

fn fam_complex_values(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.complex_call(name, args)
}

fn fam_logical_values(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.logical_call(name, args)
}

fn fam_shape_arguments(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    e.shape_call(name, args)
}

// ---------------------------------------------------------------------------
// Multi-output builtin chain (`Engine::eval_outputs`, src/engine.rs).
//
// Each `OUTPUTS_RUN_n` is one run of consecutive fam_a/fam_b/fam_c branches of
// `eval_outputs`, in chain order; the chain loops over it and returns the
// first `Some`. Adapters live in their family's own module and keep the
// branch's guards (count, contains_array, resolve_function, name match,
// argument evaluation, charge_function_outputs) in today's order; `Ok(None)`
// falls through exactly where the inline branch fell through. Branches of
// the engine group stay inline and split the runs.
// Modules with several adapters (and `image_esfr`, imported above) are named
// through the `use` at the top: one layer edge per module.

const fn outputs_entry(label: &'static str, call: OutputsFn) -> OutputsEntry {
    OutputsEntry { label, call }
}

/// `eval_outputs` run 1: src/engine.rs branches sparse_fns .. sparse_fns.
static OUTPUTS_RUN_1: &[OutputsEntry] = &[
    outputs_entry("sparse_fns", crate::engine::sparse_fns::eval_outputs_branch),
    outputs_entry("sym", crate::engine::sym::eval_outputs_branch),
];

/// `eval_outputs` run 2: src/engine.rs branches sysid .. registration.
static OUTPUTS_RUN_2: &[OutputsEntry] = &[
    outputs_entry("sysid", crate::engine::sysid::eval_outputs_branch),
    outputs_entry("sysid:2", crate::engine::sysid::eval_outputs_branch_2),
    outputs_entry("pde", crate::engine::pde::eval_outputs_branch),
    outputs_entry(
        "pde_geometry",
        crate::engine::pde_geometry::eval_outputs_branch,
    ),
    outputs_entry("pde_model", crate::engine::pde_model::eval_outputs_branch),
    outputs_entry(
        "digital_filter",
        crate::engine::digital_filter::eval_outputs_branch,
    ),
    outputs_entry(
        "linear_models",
        crate::engine::linear_models::eval_outputs_branch,
    ),
    outputs_entry("registration", registration::eval_outputs_branch),
];

/// `eval_outputs` run 3: src/engine.rs branches image_tiffobj .. image_tiffobj.
static OUTPUTS_RUN_3: &[OutputsEntry] = &[outputs_entry(
    "image_tiffobj",
    image_tiffobj::eval_outputs_branch,
)];

/// `eval_outputs` run 4: src/engine.rs branches image_tiffobj:2 .. wavelet.
static OUTPUTS_RUN_4: &[OutputsEntry] = &[
    outputs_entry("image_tiffobj:2", image_tiffobj::eval_outputs_branch_2),
    outputs_entry("registration:2", registration::eval_outputs_branch_2),
    outputs_entry("camera", camera::eval_outputs_branch),
    outputs_entry("registration:3", registration::eval_outputs_branch_3),
    outputs_entry("curve_fit", crate::engine::curve_fit::eval_outputs_branch),
    outputs_entry(
        "control_design",
        crate::engine::control_design::eval_outputs_branch,
    ),
    outputs_entry(
        "control_reduce",
        crate::engine::control_reduce::eval_outputs_branch,
    ),
    outputs_entry("volume", volume::eval_outputs_branch),
    outputs_entry(
        "graphics_handles",
        crate::engine::graphics_handles::eval_outputs_branch,
    ),
    outputs_entry("econ", crate::engine::econ::eval_outputs_branch),
    outputs_entry("econ_vol", crate::engine::econ_vol::eval_outputs_branch),
    outputs_entry("econ_tests", crate::engine::econ_tests::eval_outputs_branch),
    outputs_entry("comm", crate::engine::comm::eval_outputs_branch),
    outputs_entry("fuzzy", crate::engine::fuzzy::eval_outputs_branch),
    outputs_entry("comm_wave", crate::engine::comm_wave::eval_outputs_branch),
    outputs_entry("nnet_plots", crate::engine::nnet_plots::eval_outputs_branch),
    outputs_entry("dist_fit", crate::engine::dist_fit::eval_outputs_branch),
    outputs_entry("nnet", crate::engine::nnet::eval_outputs_branch),
    outputs_entry("wavelet", crate::engine::wavelet::eval_outputs_branch),
];

/// `eval_outputs` run 5: src/engine.rs branches plots_2d_more .. control_lti.
static OUTPUTS_RUN_5: &[OutputsEntry] = &[
    outputs_entry(
        "plots_2d_more",
        crate::engine::plots_2d_more::eval_outputs_branch,
    ),
    outputs_entry(
        "plots_compose",
        crate::engine::plots_compose::eval_outputs_branch,
    ),
    outputs_entry(
        "graphics_handles:2",
        crate::engine::graphics_handles::eval_outputs_branch_2,
    ),
    outputs_entry(
        "control_response",
        crate::engine::control_response::eval_outputs_branch,
    ),
    outputs_entry(
        "control_lti",
        crate::engine::control_lti::eval_outputs_branch,
    ),
];

/// `eval_outputs` run 6: src/engine.rs branches eig_more .. eig_more.
static OUTPUTS_RUN_6: &[OutputsEntry] = &[outputs_entry(
    "eig_more",
    crate::engine::eig_more::eval_outputs_branch,
)];

/// `eval_outputs` run 7: src/engine.rs branches linalg_more .. iter_solvers.
static OUTPUTS_RUN_7: &[OutputsEntry] = &[
    outputs_entry(
        "linalg_more",
        crate::engine::linalg_more::eval_outputs_branch,
    ),
    outputs_entry(
        "linear_algebra2",
        crate::engine::linear_algebra2::eval_outputs_branch,
    ),
    outputs_entry("ode", crate::engine::ode::eval_outputs_branch),
    outputs_entry("ode_more", crate::engine::ode_more::eval_outputs_branch),
    outputs_entry("quadrature", crate::engine::quadrature::eval_outputs_branch),
    outputs_entry("volume:2", volume::eval_outputs_branch_2),
    outputs_entry("sci_more", crate::engine::sci_more::eval_outputs_branch),
    outputs_entry(
        "iter_solvers",
        crate::engine::iter_solvers::eval_outputs_branch,
    ),
];

/// `eval_outputs` run 8: src/engine.rs branches stats_more .. volume_seg.
static OUTPUTS_RUN_8: &[OutputsEntry] = &[
    outputs_entry("stats_more", crate::engine::stats_more::eval_outputs_branch),
    outputs_entry(
        "image_deblur",
        crate::engine::image_deblur::eval_outputs_branch,
    ),
    outputs_entry(
        "image_blocks",
        crate::engine::image_blocks::eval_outputs_branch,
    ),
    outputs_entry(
        "image_quadtree",
        crate::engine::image_quadtree::eval_outputs_branch,
    ),
    outputs_entry(
        "image_indexed_cmap",
        crate::engine::image_indexed_cmap::eval_outputs_branch,
    ),
    outputs_entry("image_icc", crate::engine::image_icc::eval_outputs_branch),
    outputs_entry(
        "image_tonemap",
        crate::engine::image_tonemap::eval_outputs_branch,
    ),
    outputs_entry(
        "image_cform",
        crate::engine::image_cform::eval_outputs_branch,
    ),
    outputs_entry(
        "image_brisque",
        crate::engine::image_brisque::eval_outputs_branch,
    ),
    outputs_entry(
        "image_colorchecker",
        crate::engine::image_colorchecker::eval_outputs_branch,
    ),
    outputs_entry(
        "image_metrics",
        crate::engine::image_metrics::eval_outputs_branch,
    ),
    outputs_entry(
        "image_seg_metrics",
        crate::engine::image_seg_metrics::eval_outputs_branch,
    ),
    outputs_entry(
        "image_volume_filters",
        crate::engine::image_volume_filters::eval_outputs_branch,
    ),
    outputs_entry(
        "image_volume_morph",
        crate::engine::image_volume_morph::eval_outputs_branch,
    ),
    outputs_entry(
        "image_volume_gradient",
        crate::engine::image_volume_gradient::eval_outputs_branch,
    ),
    outputs_entry(
        "image_hdr_interfile",
        crate::engine::image_hdr_interfile::eval_outputs_branch,
    ),
    outputs_entry(
        "image_ipt_utils",
        crate::engine::image_ipt_utils::eval_outputs_branch,
    ),
    outputs_entry(
        "image_convert_rest",
        crate::engine::image_convert_rest::eval_outputs_branch,
    ),
    outputs_entry(
        "image_index_rest",
        crate::engine::image_index_rest::eval_outputs_branch,
    ),
    outputs_entry("image_niqe", crate::engine::image_niqe::eval_outputs_branch),
    outputs_entry(
        "image_roi_math",
        crate::engine::image_roi_math::eval_outputs_branch,
    ),
    outputs_entry(
        "volume_viewer3d",
        crate::engine::volume_viewer3d::eval_outputs_branch,
    ),
    outputs_entry("image_esfr", image_esfr::eval_outputs_branch),
    outputs_entry(
        "image_esfr_sharp",
        crate::engine::image_esfr_sharp::eval_outputs_branch,
    ),
    outputs_entry(
        "image_esfr_plot",
        crate::engine::image_esfr_plot::eval_outputs_branch,
    ),
    outputs_entry(
        "image_display_query",
        crate::engine::image_display_query::eval_outputs_branch,
    ),
    outputs_entry(
        "image_overlays",
        crate::engine::image_overlays::eval_outputs_branch,
    ),
    outputs_entry("image_nitf", crate::engine::image_nitf::eval_outputs_branch),
    outputs_entry("volume_seg", crate::engine::volume_seg::eval_outputs_branch),
];

/// `eval_outputs` run 9: src/engine.rs branches image_color .. stats_models.
static OUTPUTS_RUN_9: &[OutputsEntry] = &[
    outputs_entry(
        "image_color",
        crate::engine::image_color::eval_outputs_branch,
    ),
    outputs_entry("image_roi", crate::engine::image_roi::eval_outputs_branch),
    outputs_entry(
        "image_roi_legacy",
        crate::engine::image_roi_legacy::eval_outputs_branch,
    ),
    outputs_entry(
        "image_viewers",
        crate::engine::image_viewers::eval_outputs_branch,
    ),
    outputs_entry(
        "image_tool_panels",
        crate::engine::image_tool_panels::eval_outputs_branch,
    ),
    outputs_entry(
        "image_cpselect",
        crate::engine::image_cpselect::eval_outputs_branch,
    ),
    outputs_entry("image_rset", crate::engine::image_rset::eval_outputs_branch),
    outputs_entry("image_exr", crate::engine::image_exr::eval_outputs_branch),
    outputs_entry("image_hdr", crate::engine::image_hdr::eval_outputs_branch),
    outputs_entry(
        "image_demosaic",
        crate::engine::image_demosaic::eval_outputs_branch,
    ),
    outputs_entry(
        "image_color_diff",
        crate::engine::image_color_diff::eval_outputs_branch,
    ),
    outputs_entry(
        "image_plots_misc",
        crate::engine::image_plots_misc::eval_outputs_branch,
    ),
    outputs_entry(
        "image_basic",
        crate::engine::image_basic::eval_outputs_branch,
    ),
    outputs_entry("camera:2", camera::eval_outputs_branch_2),
    outputs_entry(
        "image_segment",
        crate::engine::image_segment::eval_outputs_branch,
    ),
    outputs_entry(
        "image_morph",
        crate::engine::image_morph::eval_outputs_branch,
    ),
    outputs_entry(
        "stats_tests",
        crate::engine::stats_tests::eval_outputs_branch,
    ),
    outputs_entry("stats_gaps", crate::engine::stats_gaps::eval_outputs_branch),
    outputs_entry("outliers", crate::engine::outliers::eval_outputs_branch),
    outputs_entry("stats_dist", crate::engine::stats_dist::eval_outputs_branch),
    outputs_entry(
        "stats_models",
        crate::engine::stats_models::eval_outputs_branch,
    ),
];

/// `eval_outputs` run 10: src/engine.rs branches signal_spectral .. signal_spectral.
static OUTPUTS_RUN_10: &[OutputsEntry] = &[outputs_entry(
    "signal_spectral",
    crate::engine::signal_spectral::eval_outputs_branch,
)];

/// `eval_outputs` run 11: src/engine.rs branches signal_timedomain .. filter_extras.
static OUTPUTS_RUN_11: &[OutputsEntry] = &[
    outputs_entry(
        "signal_timedomain",
        crate::engine::signal_timedomain::eval_outputs_branch,
    ),
    outputs_entry("iir", crate::engine::iir::eval_outputs_branch),
    outputs_entry(
        "filter_analysis",
        crate::engine::filter_analysis::eval_outputs_branch,
    ),
    outputs_entry(
        "filter_extras",
        crate::engine::filter_extras::eval_outputs_branch,
    ),
];

/// `eval_outputs` run 12: src/engine.rs branches trig_more .. spline_toolbox.
static OUTPUTS_RUN_12: &[OutputsEntry] = &[
    outputs_entry("trig_more", crate::engine::trig_more::eval_outputs_branch),
    outputs_entry(
        "spline_toolbox",
        crate::engine::spline_toolbox::eval_outputs_branch,
    ),
];

/// `eval_outputs` run 13: src/engine.rs branches mpc .. special_fns.
static OUTPUTS_RUN_13: &[OutputsEntry] = &[
    outputs_entry("mpc", crate::engine::mpc::eval_outputs_branch),
    outputs_entry("optim_con", crate::engine::optim_con::eval_outputs_branch),
    outputs_entry(
        "optim_global",
        crate::engine::optim_global::eval_outputs_branch,
    ),
    outputs_entry("optim_nl", crate::engine::optim_nl::eval_outputs_branch),
    outputs_entry(
        "number_theory",
        crate::engine::number_theory::eval_outputs_branch,
    ),
    outputs_entry(
        "special_fns",
        crate::engine::special_fns::eval_outputs_branch,
    ),
];

/// `eval_outputs` run 14: src/engine.rs branches econ:2 .. econ:2.
static OUTPUTS_RUN_14: &[OutputsEntry] = &[outputs_entry(
    "econ:2",
    crate::engine::econ::eval_outputs_branch_2,
)];

/// `eval_outputs` after the sort/sortrows branch, before the filter/size tail.
static OUTPUTS_VALUES_RUN_1: &[OutputsValuesEntry] = &[OutputsValuesEntry {
    label: "cplx_poly",
    call: crate::engine::cplx_poly::eval_outputs_values,
}];

/// I/O shape of an LTI container, for the multi-output `size` tail of
/// `eval_outputs` (`control_lti::io_shape`).
static OUTPUTS_IO_SHAPE: fn(&crate::Array) -> Option<(usize, usize)> =
    crate::engine::control_lti::io_shape;

// ---------------------------------------------------------------------------
// Statement execution hooks (`Engine::execute_evaluation`, src/engine.rs).

const fn exec_entry(label: &'static str, call: ExecStmtFn) -> ExecStmtEntry {
    ExecStmtEntry { label, call }
}

const fn eval_expr_entry(label: &'static str, call: EvalExprFn) -> EvalExprEntry {
    EvalExprEntry { label, call }
}

const fn eval_bare_entry(label: &'static str, matches: BareNameFn) -> EvalBareEntry {
    EvalBareEntry { label, matches }
}

const fn object_call_entry(label: &'static str, call: ObjectCallFn) -> ObjectCallEntry {
    ObjectCallEntry { label, call }
}

fn eval_call(expr: &Expr) -> Option<(&str, &[Expr])> {
    match expr {
        Expr::Call(name, args) => Some((name.as_str(), args.as_slice())),
        Expr::Name(name) => Some((name.as_str(), &[])),
        _ => None,
    }
}

/// Before `filter_analysis::statement`.
static EXEC_RUN_1: &[ExecStmtEntry] = &[exec_entry("econ_vol", exec_econ_vol)];

/// After `filter_analysis::statement`, before `web`/`pkg`/`obj`/`cls`.
static EXEC_RUN_2: &[ExecStmtEntry] = &[
    exec_entry("econ:summarize", exec_econ_summarize),
    exec_entry("mpc:sim_review", exec_mpc_sim_review),
];

/// Inside `statement.targets.is_empty()` for `Expr::Field | Expr::Index`,
/// before script/user-function resolution.
static EXEC_RUN_3: &[ExecStmtEntry] = &[
    exec_entry("image_tiffobj:eval", exec_image_tiffobj_eval),
    exec_entry("image_roi:eval", exec_image_roi_eval),
];

/// After `dlg_statement`, before `spline_toolbox`.
static EXEC_RUN_4: &[ExecStmtEntry] = &[exec_entry("control_lti:damp", exec_damp)];

/// After `signal_spectral`, before `graphics_handles::gobj_statement`.
static EXEC_RUN_5: &[ExecStmtEntry] = &[
    exec_entry("pde_model", exec_pde_model),
    exec_entry("volume:alphamap", exec_alphamap),
];

/// After `graphics_handles::gobj_statement`, before `phasedelay`.
static EXEC_RUN_6: &[ExecStmtEntry] = &[exec_entry("image_morph", exec_image_morph)];

/// After `findpeaks`, before `graphics_handles::surface_names`.
static EXEC_RUN_7: &[ExecStmtEntry] = &[exec_entry(
    "volume:iso_slice_viewer",
    exec_volume_iso_slice_viewer,
)];

/// After `graphics_handles::surface_names`, before `comm_wave`.
static EXEC_RUN_8: &[ExecStmtEntry] = &[
    exec_entry("image_indexed_cmap:rgbplot", exec_rgbplot),
    exec_entry("image_basic:registration", exec_image_basic_registration),
    exec_entry("fuzzy", exec_fuzzy),
];

/// After `comm_wave`, before `voronoi`.
static EXEC_RUN_9: &[ExecStmtEntry] = &[exec_entry("nnet_stats_plots", exec_nnet_stats_plots)];

/// After `voronoi`, before `wavelet`.
static EXEC_RUN_10: &[ExecStmtEntry] = &[
    exec_entry("dist_fit", exec_dist_fit),
    exec_entry("image_tiffobj:call", exec_image_tiffobj_call),
];

/// After `plots_compose`, before `browser`/`rng`/`envx_statement`.
static EXEC_RUN_11: &[ExecStmtEntry] = &[exec_entry("control_response", exec_control_response)];

/// After `envx_statement`, before `fprintf`/`plot`/`clear`/`syms`.
static EXEC_RUN_12: &[ExecStmtEntry] = &[
    exec_entry("files_more:fl2", exec_fl2),
    exec_entry("readers:rdx", exec_rdx),
];

/// After `summary`, before `subplot`/`tiledlayout`/`nexttile`.
static EXEC_RUN_13: &[ExecStmtEntry] = &[
    exec_entry("blocksim", exec_blocksim),
    exec_entry("control_design:rlocus", exec_rlocus),
    exec_entry("econ_tests", exec_econ_tests),
    exec_entry("image_hdr_interfile", exec_image_hdr_interfile),
    exec_entry("image_plots_misc", exec_image_plots_misc),
    exec_entry("image_esfr_plot", exec_image_esfr_plot),
    exec_entry("image_overlays", exec_image_overlays),
    exec_entry("image_display_query", exec_image_display_query),
    exec_entry("image_tool_panels", exec_image_tool_panels),
    exec_entry("image_cpselect", exec_image_cpselect),
];

/// After `subplot`/`tiledlayout`/`nexttile`, before `handle_statement`.
static EXEC_RUN_14: &[ExecStmtEntry] = &[exec_entry("stats_more:hist", exec_statsx_no_output)];

fn exec_econ_vol(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    econ_vol::statement(e, st, out)
}

fn exec_econ_summarize(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if st.targets.is_empty()
        && st.indexed_target.is_none()
        && st.path_target.is_none()
        && let Expr::Call(name, args) = &st.expr
        && name == "summarize"
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
        && econ::expression_method(e, name, args)?
    {
        // nargout = 0 prints the summary instead of displaying ans.
        let values = string_class::arguments(e, name, args, out)?;
        if econ::accepts(e, name, &values) {
            econ::call(e, name, &values, 0, out)?;
            return Ok(true);
        }
    }
    Ok(false)
}

fn exec_mpc_sim_review(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if st.targets.is_empty()
        && st.indexed_target.is_none()
        && st.path_target.is_none()
        && let Expr::Call(name, args) = &st.expr
        && matches!(name.as_str(), "sim" | "review")
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        if values.first().is_some_and(|v| mpc::is_mpc(e, v)) {
            mpc::outputs(e, name, &values, 0, out)?;
        } else {
            let value = e.call(name, values, out)?;
            if !matches!(value, Value::Void) {
                let cancel = e.cancellation();
                let array = value.array(&cancel)?;
                e.assign_workspace_array("ans", array, st.quiet, out)?;
            }
        }
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_tiffobj_eval(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if matches!(st.expr, Expr::Field(..) | Expr::Index(..))
        && st.list_target.is_none()
        && let Some(value) = image_tiffobj::eval(e, &st.expr, out)?
    {
        if !matches!(value, Value::Void) {
            let cancel = e.cancellation();
            let value = value.array(&cancel)?;
            e.assign_workspace_array("ans", value, st.quiet, out)?;
        }
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_roi_eval(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if matches!(st.expr, Expr::Field(..) | Expr::Index(..))
        && st.list_target.is_none()
        && let Some(value) = image_roi::eval(e, &st.expr, out)?
    {
        let cancel = e.cancellation();
        let value = value.array(&cancel)?;
        e.assign_workspace_array("ans", value, st.quiet, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_damp(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && name == "damp"
        && !e.contains_array(name)
    {
        let values = string_class::arguments(e, "damp", args, out)?;
        let values = sysid::lti_args(e, values, out)?;
        e.ctl_data("damp", &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_pde_model(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && pde_model::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        profiler::dispatch(e, name, |engine| {
            pde_model::call(engine, name, &values, 0, out)
        })?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_alphamap(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && name == "alphamap"
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        volume::show::alphamap_call(e, &values, 0)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_morph(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && image_morph::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        // Images are N-D: no generic N-D argument guard.
        let values = e.function_arguments(args, None, out)?;
        profiler::dispatch(e, name, |engine| {
            engine.image_morph_call(name, &values, 0, out)
        })?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_volume_iso_slice_viewer(
    e: &mut Engine,
    st: &Evaluation,
    out: &mut Execution,
) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && (volume::iso::handles(name) || volume::slice_viewer::handles(name))
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        profiler::dispatch(e, name, |engine| {
            if volume::slice_viewer::handles(name) {
                volume::slice_viewer::call(engine, name, &values, 0, out)
            } else {
                volume::iso::call(engine, name, &values, 0, out)
            }
        })?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_rgbplot(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && name == "rgbplot"
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        // Images are N-D: no generic N-D argument guard.
        let values = e.function_arguments(args, None, out)?;
        profiler::dispatch(e, name, |engine| {
            image_indexed_cmap::call(engine, name, &values, 0, out)
        })?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_basic_registration(
    e: &mut Engine,
    st: &Evaluation,
    out: &mut Execution,
) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && matches!(name, "imshowpair" | "freqz2")
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        // Images are N-D: no generic N-D argument guard.
        let values = e.function_arguments(args, None, out)?;
        profiler::dispatch(e, name, |engine| {
            image_basic::registration_call(engine, name, &values, 0, out)
        })?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_fuzzy(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && matches!(name, "plotmf" | "gensurf" | "plotfis" | "writefis")
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        profiler::dispatch(e, name, |engine| fuzzy::call(engine, name, &values, 0, out))?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_nnet_stats_plots(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && (matches!(name, "gplot" | "histfit" | "boxplot") || nnet_plots::is_plot(name))
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        profiler::dispatch(e, name, |engine| {
            if nnet_plots::handles(name) {
                nnet_plots::call(engine, name, &values, 0, out)
            } else {
                stats_plots::call(engine, name, &values, 0, out)
            }
        })?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_dist_fit(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && dist_fit::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        profiler::dispatch(e, name, |engine| {
            dist_fit::call(engine, name, &values, 0, out)
        })?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_tiffobj_call(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    // `read(t)`, `close(c{1})`, ... on a Tiff object, before the video,
    // figure and file statements that share these names. Only a first
    // argument that is plain workspace access is evaluated here: when
    // it is not a Tiff object the statement goes on and evaluates it
    // again (`disp(fgetl(fid))` must read one line).
    if let Some((name, args)) = eval_call(&st.expr)
        && image_tiffobj::handles(name)
        && image_tiffobj::has_objects(e)
        && args
            .first()
            .is_some_and(|x| image_tiffobj::probe_safe(e, x))
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let first = e.function_arguments(&args[..1], None, out)?;
        if first
            .first()
            .is_some_and(|v| image_tiffobj::is_object(e, v))
        {
            let mut values = first;
            values.extend(e.function_arguments(&args[1..], None, out)?);
            let mut values = profiler::dispatch(e, name, |engine| {
                image_tiffobj::call(engine, name, &values, 0, out)
            })?;
            if !values.is_empty() {
                let cancel = e.cancellation();
                let value = values.swap_remove(0).array(&cancel)?;
                e.assign_workspace_array("ans", value, st.quiet, out)?;
            }
            return Ok(true);
        }
    }
    Ok(false)
}

fn exec_control_response(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && control_response::plots(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        let values = sysid::lti_args(e, values, out)?;
        if name == "margin" && e.obj_call(name, &values, out)?.is_some() {
            return Ok(true);
        }
        profiler::dispatch(e, name, |engine| {
            control_response::call(engine, name, &values, 0, out)
        })?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_fl2(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && !e.contains_array(name)
        && e.fl2_statement(name, args, st.quiet, out)?
    {
        return Ok(true);
    }
    Ok(false)
}

fn exec_rdx(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some((name, args)) = eval_call(&st.expr)
        && !e.contains_array(name)
        && e.rdx_statement(name, args, st.quiet, out)?
    {
        return Ok(true);
    }
    Ok(false)
}

fn exec_rlocus(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Expr::Call(name, args) = &st.expr
        && name == "rlocus"
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        control_design::cds_call(e, name, &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_econ_tests(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Expr::Call(name, args) = &st.expr
        && econ_tests::is_correlogram(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        econ_tests::call(e, name, &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_hdr_interfile(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Some(name) = image_hdr_interfile::statement(&st.expr)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        image_hdr_interfile::call(e, name, &[], 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_plots_misc(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Expr::Call(name, args) = &st.expr
        && image_plots_misc::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = e.function_arguments(args, None, out)?;
        image_plots_misc::call(e, name, &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_esfr_plot(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Expr::Call(name, args) = &st.expr
        && image_esfr_plot::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = e.function_arguments(args, None, out)?;
        image_esfr_plot::call(e, name, &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_overlays(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Expr::Call(name, args) = &st.expr
        && image_overlays::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = e.function_arguments(args, None, out)?;
        image_overlays::call(e, name, &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_display_query(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Expr::Call(name, args) = &st.expr
        && image_display_query::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = e.function_arguments(args, None, out)?;
        image_display_query::call(e, name, &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_tool_panels(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Expr::Call(name, args) = &st.expr
        && image_tool_panels::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = e.function_arguments(args, None, out)?;
        image_tool_panels::call(e, name, &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_image_cpselect(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if let Expr::Call(name, args) = &st.expr
        && image_cpselect::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = e.function_arguments(args, None, out)?;
        image_cpselect::call(e, name, &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn exec_statsx_no_output(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    e.statsx_no_output(&st.expr, out)
}

// ---------------------------------------------------------------------------
// Eval, arithmetic, concat and object-call hooks (`eval_inner`, `arith_value`,
// `finish_matrix_literal`, `graphics_call_with_line_defaults`, `eval_outputs`).

static EVAL_PRE_OBJ_HOOKS: &[EvalExprEntry] = &[eval_expr_entry("image_roi", image_roi::eval)];

static EVAL_POST_OBJ_HOOKS: &[EvalExprEntry] =
    &[eval_expr_entry("image_tiffobj", image_tiffobj::eval)];

static EVAL_BARE_HOOKS: &[EvalBareEntry] = &[
    eval_bare_entry("fuzzy", fuzzy::bare),
    eval_bare_entry("econ_vol", econ_vol::handles),
    eval_bare_entry("nnet", nnet::constructor),
    eval_bare_entry("registration", registration::bare),
    eval_bare_entry("camera", camera::bare),
    eval_bare_entry("image_plots_misc", image_plots_misc::handles),
    eval_bare_entry("pde_geometry", pde_geometry::bare),
    eval_bare_entry("pde_model", pde_model::bare),
];

fn unary_control_lti(e: &mut Engine, negative: bool, value: &Value) -> Result<UnaryOutcome> {
    if !control_lti::is_lti(value) {
        return Ok(UnaryOutcome::Pass);
    }
    if negative {
        Ok(UnaryOutcome::Return(control_lti::negate(e, value)?))
    } else {
        Ok(UnaryOutcome::Keep)
    }
}

static UNARY_HOOKS: &[UnaryEntry] = &[UnaryEntry {
    label: "control_lti",
    call: unary_control_lti,
}];

fn transpose_image_integral(
    e: &mut Engine,
    _conjugate: bool,
    value: &Value,
) -> Result<Option<Value>> {
    if image_basic::integral::is_kernel(value) {
        return image_basic::integral::transpose_value(e, value).map(Some);
    }
    Ok(None)
}

static TRANSPOSE_HOOKS: &[TransposeEntry] = &[TransposeEntry {
    label: "image_basic:integral",
    call: transpose_image_integral,
}];

static INDEX_HOOKS: &[IndexEntry] = &[IndexEntry {
    label: "sysid",
    call: sysid::index,
}];

fn binary_control_lti(
    e: &mut Engine,
    op: &Token,
    a: &Value,
    b: &Value,
    out: &mut Execution,
) -> Result<Value> {
    e.ctl_binary(op, a, b, out)
}

static BINARY_HOOKS: &[BinaryEntry] = &[BinaryEntry {
    label: "control_lti",
    matches: control_lti::is_lti,
    call: binary_control_lti,
}];

fn concat_matches_control_lti(_e: &Engine, values: &[Vec<Value>]) -> bool {
    values.iter().flatten().any(control_lti::is_lti)
}

static CONCAT_HOOKS: &[ConcatEntry] = &[
    ConcatEntry {
        label: "control_lti",
        matches: concat_matches_control_lti,
        call: control_lti::literal,
    },
    ConcatEntry {
        label: "fuzzy",
        matches: fuzzy::concat_matches,
        call: fuzzy::concat_call,
    },
];

/// Pre-hooks before `sci_more::triangulation` in `graphics_call_with_line_defaults`.
static OBJECT_CALL_HOOKS_1: &[ObjectCallEntry] = &[
    object_call_entry("image_brisque", image_brisque::object_call_hook),
    object_call_entry("image_colorchecker", image_colorchecker::object_call_hook),
    object_call_entry("image_esfr", image_esfr::object_call_hook),
    object_call_entry("volume_viewer3d", volume_viewer3d::object_call_hook),
    object_call_entry("image_roi", image_roi::object_call_hook),
    object_call_entry("image_niqe", image_niqe::object_call_hook),
    object_call_entry("fuzzy", fuzzy::object_call_hook),
    object_call_entry("nnet", nnet::object_call_hook),
];

/// Pre-hooks after `sci_more::triangulation` in `graphics_call_with_line_defaults`.
static OBJECT_CALL_HOOKS_2: &[ObjectCallEntry] = &[
    object_call_entry("registration", registration::object_call_hook),
    object_call_entry("camera", camera::object_call_hook),
];

fn hook_fl2_eval_outputs(
    e: &mut Engine,
    expression: &Expr,
    count: usize,
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    e.fl2_eval_outputs(expression, count, out)
}

fn hook_rdx_eval_outputs(
    e: &mut Engine,
    expression: &Expr,
    count: usize,
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    e.rdx_eval_outputs(expression, count, out)
}

fn hook_obj_call_constructors(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _out: &mut Execution,
) -> Result<Option<Value>> {
    match name {
        "VideoWriter" => {
            let writer = video::Writer::new(e, args)?;
            objects::obj_new_ext(e, Box::new(writer)).map(Some)
        }
        "VideoReader" => {
            let reader = video::Reader::new(e, args)?;
            objects::obj_new_ext(e, Box::new(reader)).map(Some)
        }
        _ => Ok(None),
    }
}

fn hook_obj_eval_registration(
    e: &mut Engine,
    expr: &Expr,
    out: &mut Execution,
) -> Result<Option<Value>> {
    if let Some((name, args)) = registration::qualified_constructor(expr)
        && !e.contains_array("images")
    {
        let values = match args {
            Some(args) => e.function_arguments(args, None, out)?,
            None => Vec::new(),
        };
        return registration::call(e, name, &values, 1, out).map(|v| v.and_then(|mut a| a.pop()));
    }
    Ok(None)
}

fn hook_obj_eval_registration_config(
    e: &mut Engine,
    expr: &Expr,
    out: &mut Execution,
) -> Result<Option<Value>> {
    if let Some((index, args)) = image_basic::registration_config::constructor_expr(expr)
        && !e.contains_array("registration")
    {
        let values = match args {
            Some(args) => e.function_arguments(args, None, out)?,
            None => Vec::new(),
        };
        return image_basic::registration_config::construct(e, index, &values).map(Some);
    }
    Ok(None)
}

fn hook_obj_eval_video(e: &mut Engine, expr: &Expr, out: &mut Execution) -> Result<Option<Value>> {
    match expr {
        Expr::Index(base, args) => {
            let Expr::Field(inner, member) = base.as_ref() else {
                return Ok(None);
            };
            if member == "getProfiles"
                && matches!(inner.as_ref(), Expr::Name(n) if n == "VideoWriter")
                && !e.contains_array("VideoWriter")
            {
                if !args.is_empty() {
                    return Err(objects::MANY.into());
                }
                return video::profiles(e).map(Some);
            }
            if member == "getFileFormats"
                && matches!(inner.as_ref(), Expr::Name(n) if n == "VideoReader")
                && !e.contains_array("VideoReader")
            {
                if !args.is_empty() {
                    return Err(objects::MANY.into());
                }
                return video::formats(e).map(Some);
            }
            Ok(None)
        }
        Expr::Call(name, args)
            if matches!(name.as_str(), "VideoWriter" | "VideoReader")
                && !e.contains_array(name)
                && !crate::engine::has_user_function(e, name)? =>
        {
            // Assigned constructors reach the object hooks before builtin dispatch.
            #[cfg(target_arch = "wasm32")]
            {
                let _ = (args, out);
                Err(matrust_engine::engine::browser::NO_FILES.into())
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let values = e.function_arguments(args, None, out)?;
                if name == "VideoWriter" {
                    let writer = video::Writer::new(e, &values)?;
                    objects::obj_new_ext(e, Box::new(writer)).map(Some)
                } else {
                    let reader = video::Reader::new(e, &values)?;
                    objects::obj_new_ext(e, Box::new(reader)).map(Some)
                }
            }
        }
        _ => Ok(None),
    }
}

static OBJ_EVAL_HOOKS: &[EvalExprEntry] = &[
    eval_expr_entry("blocksim_input", blocksim_input::constructor),
    eval_expr_entry("blocksim_a1", blocksim_a1::constructor),
    eval_expr_entry("blocksim_sf", blocksim_sf::constructor),
    eval_expr_entry("registration", hook_obj_eval_registration),
    eval_expr_entry("registration_config", hook_obj_eval_registration_config),
    eval_expr_entry("video", hook_obj_eval_video),
];

fn hook_obj_stmt_setter(
    e: &mut Engine,
    name: &str,
    args: &[Expr],
    values: &[Value],
    target_path: Option<(String, Vec<PathStep>)>,
    quiet: bool,
    out: &mut Execution,
) -> Result<bool> {
    if matches!(name, "setEstimator" | "setindist" | "setoutdist")
        && let Some(Expr::Name(var)) = args.first()
        && let Some(updated) = mpc::stmt_estimator_setter(e, name, values, out)?
    {
        e.assign_workspace_array(var, updated, true, out)?;
        return Ok(true);
    }
    if name == "set" && values.len() > 1 && values.first().is_some_and(|v| mpc::is_mpc(e, v)) {
        let (root, steps) = target_path.ok_or("mpc: no-output set target must be assignable")?;
        let cancel = e.cancellation();
        let updated = e
            .obj_call(name, values, out)?
            .expect("mpc set handles this")
            .array(&cancel)?;
        let updated = e.assign_step(e.array(&root), &steps, updated, false, out)?;
        e.assign_workspace_array(&root, updated, true, out)?;
        e.obj_echo(&root, quiet, out)?;
        return Ok(true);
    }
    if name == "set"
        && let Some(Value::Container(a)) = values.first()
        && matches!(control_lti::class(a), Some("tf" | "zpk" | "ss"))
    {
        let (root, steps) = target_path.ok_or("No-output LTI set requires an assignable model")?;
        let cancel = e.cancellation();
        let value = control_lti::lti_set_options(e, a, &values[1..])?.array(&cancel)?;
        let updated = e.assign_step(e.array(&root), &steps, value, false, out)?;
        e.assign_workspace_array(&root, updated, true, out)?;
        return Ok(true);
    }
    Ok(false)
}

// ---------------------------------------------------------------------------
// Scattered fam_b / fam_c engine hooks (P10).

fn hook_volume_surface_call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    match name {
        "slice" => volume::slice::call(e, args, out),
        "contourslice" => volume::contourslice::call(e, args),
        "coneplot" => volume::coneplot::call(e, args, out),
        "volshow" => volume::show::volshow_call(e, args),
        _ => unreachable!("unexpected volume surface command: {name}"),
    }
}

fn hook_image_decode(e: &Engine, name: &str, value: &Value) -> Result<ImageBuffer> {
    let img = image_basic::image(e, name, value)?;
    let class = match img.kind {
        image_basic::Kind::Double => ImageDataClass::Double,
        image_basic::Kind::Logical => ImageDataClass::Logical,
        image_basic::Kind::Typed(c) => ImageDataClass::Typed(c),
    };
    Ok(ImageBuffer {
        h: img.h,
        w: img.w,
        c: img.c,
        class,
        data: img.data,
    })
}

fn hook_image_encode(e: &Engine, buf: ImageBuffer) -> Result<Value> {
    let kind = match buf.class {
        ImageDataClass::Double => image_basic::Kind::Double,
        ImageDataClass::Logical => image_basic::Kind::Logical,
        ImageDataClass::Typed(c) => image_basic::Kind::Typed(c),
    };
    image_basic::to_value(
        e,
        image_basic::Img {
            h: buf.h,
            w: buf.w,
            c: buf.c,
            kind,
            data: buf.data,
        },
    )
}

fn hook_roi_update(
    e: &mut Engine,
    h: &GraphicsHandle,
    f: &mut dyn FnMut(&mut Vec<RoiObject>, usize) -> Result<()>,
) -> Result<()> {
    image_roi::update_rois(e, h, |rois, i| f(rois, i))
}

fn hook_struct_display_pre(e: &Engine, array: &Array) -> Result<Option<String>> {
    if let Some(text) = control_lti::display(e, array)? {
        return Ok(Some(text));
    }
    sysid::display(array)
}

fn hook_lti_field_value(e: &Engine, a: &Array, name: &str) -> Result<Option<Value>> {
    if control_lti::class(a).is_none() {
        return Ok(None);
    }
    if control_lti::private_property(name) {
        return Err("The LTI type tag is private".into());
    }
    let facade = control_lti::property_facade(e, a)?;
    let resolved = control_lti::property_name(&facade, name)?;
    if let Some(index) = facade.field_index(&resolved) {
        return Ok(Some(facade.get(index, 0)?.as_ref().clone().into()));
    }
    Err(format!("Unknown LTI property '{name}'"))
}

static HANDLE_BUILTIN_HOOKS_1: &[HandleBuiltinEntry] = &[
    HandleBuiltinEntry {
        label: "control_design",
        handles: control_design::cds_handles,
        call: control_design::cds_call,
    },
    HandleBuiltinEntry {
        label: "volume::iso",
        handles: volume::iso::handles,
        call: volume::iso::call,
    },
];

static HANDLE_BUILTIN_HOOKS_2: &[HandleBuiltinEntry] = &[
    HandleBuiltinEntry {
        label: "pde",
        handles: pde::handles,
        call: pde::call,
    },
    HandleBuiltinEntry {
        label: "pde_geometry",
        handles: pde_geometry::handles,
        call: pde_geometry::call,
    },
    HandleBuiltinEntry {
        label: "pde_model",
        handles: pde_model::handles,
        call: pde_model::call,
    },
];

fn hook_nd_fuzzy_mf(name: &str) -> bool {
    fuzzy::mf::NAMES.contains(&name)
}

fn hook_nd_image_fam_c(name: &str) -> bool {
    image_basic::handles(name)
        || image_indexed_cmap::handles(name)
        || image_demosaic::handles(name)
        || image_tonemap::handles(name)
        || image_color_diff::handles(name)
        || image_icc::handles(name)
        || camera::detect::handles(name)
        || camera::takes_nd(name)
        || camera::takes_images(name)
}

fn hook_fam_tag_class(tag: f64) -> Option<&'static str> {
    match tag {
        image_morph::OFFSETSTREL_TAG => Some("offsetstrel"),
        image_basic::gabor::TAG => Some("gabor"),
        image_basic::integral::KERNEL_TAG => Some("integralKernel"),
        _ => None,
    }
}

fn hook_fam_hidden_struct_field(name: &str) -> bool {
    name == image_morph::STREL_HEIGHT_FIELD
}

fn hook_open_fam_app(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    if matches!(
        name,
        "nnstart" | "nftool" | "nprtool" | "nctool" | "ntstool"
    ) {
        neural_app_hooks::open(name, args.len(), count)?;
        return Ok(Some(vec![]));
    }
    if name == "mpcDesigner" {
        mpc_app_hooks::open(e, args, count)?;
        return Ok(Some(vec![]));
    }
    if name == "econometricModeler" {
        econ_app_hooks::open(args.len(), count)?;
        return Ok(Some(vec![]));
    }
    if name == "fuzzyLogicDesigner" {
        fuzzy_app_hooks::open(e, args, count, out)?;
        return Ok(Some(vec![]));
    }
    if name == "implay" {
        return implay::open(e, args, count).map(Some);
    }
    Ok(None)
}

fn hook_fam_equal_mut(
    e: &mut Engine,
    a: &Array,
    b: &Array,
    compare: fn(&mut Engine, &Array, &Array) -> Result<bool>,
) -> Result<Option<bool>> {
    if let Some((a, b)) = fuzzy::fis_comparison(e, a, b) {
        value_equality::equal_depth_enter(e, "isequal: fuzzy object nesting is too deep")?;
        let equal = fuzzy::equal(&a, &b, |x, y| compare(e, x, y));
        value_equality::equal_depth_exit(e);
        return equal.map(Some);
    }
    if let Some((a, b)) = nnet::nnet_comparison(e, a, b)? {
        value_equality::equal_depth_enter(e, "isequal: network nesting is too deep")?;
        let equal = compare(e, &a, &b);
        value_equality::equal_depth_exit(e);
        return equal.map(Some);
    }
    Ok(None)
}

fn hook_fam_equal_ref(
    e: &Engine,
    a: &Array,
    b: &Array,
    network_depth: usize,
    compare: fn(&Engine, &Array, &Array, usize) -> Result<bool>,
) -> Result<Option<bool>> {
    if let Some((a, b)) = fuzzy::fis_comparison(e, a, b) {
        if network_depth >= 64 {
            return Err("isequaln: fuzzy object nesting is too deep".into());
        }
        return fuzzy::equal(&a, &b, |x, y| compare(e, x, y, network_depth + 1)).map(Some);
    }
    if let Some((a, b)) = nnet::nnet_comparison(e, a, b)? {
        if network_depth >= 64 {
            return Err("isequaln: network nesting is too deep".into());
        }
        return compare(e, &a, &b, network_depth + 1).map(Some);
    }
    Ok(None)
}

fn hook_family_program_file(name: &str) -> bool {
    stats_gaps::PROGRAM_FILES.contains(&name) || outliers::PROGRAM_FILES.contains(&name)
}

static HOOKS: FamilyHooks = FamilyHooks {
    prehooks_run_1: PREHOOKS_RUN_1,
    claims_econ_run: CLAIMS_ECON_RUN,
    claims_fuzzy_run: CLAIMS_FUZZY_RUN,
    claims_mpc_nnet_run: CLAIMS_MPC_NNET_RUN,
    claims_run_1: CLAIMS_RUN_1,
    claims_run_2: CLAIMS_RUN_2,
    claims_run_3: CLAIMS_RUN_3,
    claims_run_4: CLAIMS_RUN_4,
    claims_run_5: CLAIMS_RUN_5,
    claims_run_6: CLAIMS_RUN_6,
    claims_run_7: CLAIMS_RUN_7,
    claims_run_8: CLAIMS_RUN_8,
    claims_run_9: CLAIMS_RUN_9,
    claims_run_10: CLAIMS_RUN_10,
    claims_run_11: CLAIMS_RUN_11,
    claims_run_12: CLAIMS_RUN_12,
    volume_display: volume::show::volume_display,
    econ_vol_undefined_method: econ_vol::undefined_method,
    families_run_1: FAMILIES_RUN_1,
    families_run_2: FAMILIES_RUN_2,
    families_run_3: FAMILIES_RUN_3,
    families_run_4: FAMILIES_RUN_4,
    families_run_5: FAMILIES_RUN_5,
    families_run_6: FAMILIES_RUN_6,
    families_args_run_1: FAMILIES_ARGS_RUN_1,
    families_run_7: FAMILIES_RUN_7,
    families_nd_run: FAMILIES_ND_RUN,
    families_run_8: FAMILIES_RUN_8,
    families_run_9: FAMILIES_RUN_9,
    families_run_10: FAMILIES_RUN_10,
    families_run_11: FAMILIES_RUN_11,
    families_run_12: FAMILIES_RUN_12,
    families_args_run_2: FAMILIES_ARGS_RUN_2,
    families_run_13: FAMILIES_RUN_13,
    families_run_14: FAMILIES_RUN_14,
    families_run_15: FAMILIES_RUN_15,
    families_run_16: FAMILIES_RUN_16,
    families_run_17: FAMILIES_RUN_17,
    families_run_18: FAMILIES_RUN_18,
    families_run_19: FAMILIES_RUN_19,
    families_run_20: FAMILIES_RUN_20,
    families_run_21: FAMILIES_RUN_21,
    families_run_22: FAMILIES_RUN_22,
    outputs_run_1: OUTPUTS_RUN_1,
    outputs_run_2: OUTPUTS_RUN_2,
    outputs_run_3: OUTPUTS_RUN_3,
    outputs_run_4: OUTPUTS_RUN_4,
    outputs_run_5: OUTPUTS_RUN_5,
    outputs_run_6: OUTPUTS_RUN_6,
    outputs_run_7: OUTPUTS_RUN_7,
    outputs_run_8: OUTPUTS_RUN_8,
    outputs_run_9: OUTPUTS_RUN_9,
    outputs_run_10: OUTPUTS_RUN_10,
    outputs_run_11: OUTPUTS_RUN_11,
    outputs_run_12: OUTPUTS_RUN_12,
    outputs_run_13: OUTPUTS_RUN_13,
    outputs_run_14: OUTPUTS_RUN_14,
    outputs_values_run_1: OUTPUTS_VALUES_RUN_1,
    outputs_io_shape: OUTPUTS_IO_SHAPE,
    family_claims,
    exec_run_1: EXEC_RUN_1,
    exec_run_2: EXEC_RUN_2,
    exec_run_3: EXEC_RUN_3,
    exec_run_4: EXEC_RUN_4,
    exec_run_5: EXEC_RUN_5,
    exec_run_6: EXEC_RUN_6,
    exec_run_7: EXEC_RUN_7,
    exec_run_8: EXEC_RUN_8,
    exec_run_9: EXEC_RUN_9,
    exec_run_10: EXEC_RUN_10,
    exec_run_11: EXEC_RUN_11,
    exec_run_12: EXEC_RUN_12,
    exec_run_13: EXEC_RUN_13,
    exec_run_14: EXEC_RUN_14,
    eval_pre_obj_hooks: EVAL_PRE_OBJ_HOOKS,
    eval_post_obj_hooks: EVAL_POST_OBJ_HOOKS,
    tiff_class_constants: image_tiffobj::class_constants,
    eval_bare_hooks: EVAL_BARE_HOOKS,
    unary_hooks: UNARY_HOOKS,
    transpose_hooks: TRANSPOSE_HOOKS,
    index_hooks: INDEX_HOOKS,
    binary_hooks: BINARY_HOOKS,
    concat_hooks: CONCAT_HOOKS,
    object_call_hooks_1: OBJECT_CALL_HOOKS_1,
    object_call_hooks_2: OBJECT_CALL_HOOKS_2,
    lti_class: control_lti::class,
    sysid_class: sysid::class,
    sweep_tiff_objects: image_tiffobj::sweep,
    fl2_eval_outputs: hook_fl2_eval_outputs,
    rdx_eval_outputs: hook_rdx_eval_outputs,
    obj_call_constructors: hook_obj_call_constructors,
    obj_eval_hooks: OBJ_EVAL_HOOKS,
    obj_stmt_setter: hook_obj_stmt_setter,
    graphics_fam_c: GraphicsFamCHooks {
        roi_legacy_class_name_in: image_roi_legacy::class_name_in,
        roi_is_property: image_roi::is_property,
        roi_is_roi: image_roi::is_roi,
        roi_call: image_roi::call,
        roi_get_property: image_roi::get_property,
        roi_set_properties: image_roi::set_properties,
        slice_viewer_get: volume::slice_viewer::slice_viewer_get,
        orthoslice_viewer_get: volume::slice_viewer::orthoslice_viewer_get,
        viewer_set: volume::slice_viewer::viewer_set,
        retire_axes_viewer: volume::slice_viewer::retire_axes_viewer,
        volume_get: volume::show::volume_get,
        volume_set: volume::show::volume_set,
        alphamap_call: volume::show::alphamap_call,
        volume_surface_call: hook_volume_surface_call,
        image_decode: hook_image_decode,
        image_encode: hook_image_encode,
        ipt_imshow_border_tight: image_ipt_utils::imshow_border_tight,
        ipt_imshow_initial_magnification: image_ipt_utils::imshow_initial_magnification,
        fl2_run: hook_fl2_run,
    },
    figure_pointer_fam_c: FigurePointerFamCHooks {
        color_arity: image_color::arity,
        color_nums: image_color::nums,
        color_world_pixel: image_color::world_pixel,
        color_pixels: image_color::pixels,
        roipoly: image_roi_math::roipoly,
        roi_legacy_apply_drag: image_roi_legacy::apply_drag_position,
        roi_update: hook_roi_update,
        roi_fire_event: image_roi::fire_event,
        roi_delete: image_roi::delete_roi,
    },
    struct_fam: StructFamHooks {
        display_pre: hook_struct_display_pre,
        roi_eval: image_roi::eval,
        lti_field_value: hook_lti_field_value,
        roi_legacy_is_method: image_roi_legacy::is_method,
        roi_is_method: image_roi::method,
        ctl_set: hook_ctl_set,
    },
    handle_builtin_hooks_1: HANDLE_BUILTIN_HOOKS_1,
    handle_builtin_hooks_2: HANDLE_BUILTIN_HOOKS_2,
    nd_fuzzy_mf: hook_nd_fuzzy_mf,
    nd_image_fam_c: hook_nd_image_fam_c,
    fam_tag_class: hook_fam_tag_class,
    fam_hidden_struct_field: hook_fam_hidden_struct_field,
    open_fam_app: hook_open_fam_app,
    rdx_read_sheet: readers::rdx_read_sheet,
    rdx_sheet_request: readers::rdx_sheet_request,
    rdx_sheet_write_error: readers::rdx_sheet_write_error,
    fam_equal_mut: hook_fam_equal_mut,
    fam_equal_ref: hook_fam_equal_ref,
    lti_index: control_lti::index,
    family_program_file: hook_family_program_file,
    curve_fit_methods: curve_fit::METHODS,
    curve_fit_feval: curve_fit::feval,
    refresh_display_ranges: image_display_query::refresh_display_ranges,
    init_ext_states: hook_init_ext_states,
    tiff_objects_bytes: image_tiffobj::bytes,
    statsx_outputs: hook_statsx_outputs,
    rdx_read_matrix_sheet: hook_rdx_read_matrix_sheet,
    rdx_readcell: hook_rdx_readcell,
    rdx_write_sheet: hook_rdx_write_sheet,
    rdx_writecell: hook_rdx_writecell,
    is_sim_input_var: blocksim_input::is_sim_input_var,
    assign_sim_indexed: blocksim_input::assign_sim_indexed,
    model_workspace_clear: hook_model_workspace_clear,
    model_workspace_run: MODEL_WORKSPACE_RUN,
    model_workspace_in_workspace: hook_model_workspace_in_workspace,
};

static MODEL_WORKSPACE_RUN: &[ChainEntry] =
    &[chain_entry("object:model_workspace", chain_model_workspace)];

fn fam_blocksim(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    _names: &[String],
    out: &mut Execution,
) -> Result<Option<Value>> {
    e.blocksim_call(name, args, 1, out)
}

fn exec_blocksim(e: &mut Engine, st: &Evaluation, out: &mut Execution) -> Result<bool> {
    if st.targets.is_empty()
        && st.indexed_target.is_none()
        && st.path_target.is_none()
        && let Expr::Call(name, args) = &st.expr
        && blocksim::statement(name)
        && !e.contains_array(name)
        && !crate::engine::has_user_function(e, name)?
    {
        let values = string_class::arguments(e, name, args, out)?;
        e.blocksim_call(name, &values, 0, out)?;
        return Ok(true);
    }
    Ok(false)
}

fn hook_model_workspace_clear(
    e: &mut Engine,
    first: &Value,
    rest_args: &[Expr],
    out: &mut Execution,
) -> Result<bool> {
    let Some(handle) = blocksim::model_workspace_handle(e, first) else {
        return Ok(false);
    };
    let rest = e.function_arguments(rest_args, None, out)?;
    blocksim::model_workspace_method(e, handle, "clear", &rest, out)?;
    Ok(true)
}

fn chain_model_workspace(
    e: &mut Engine,
    _claims: u128,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<ChainOutcome> {
    if !blocksim::MODEL_WORKSPACE_METHODS.contains(&name) {
        return Ok(ChainOutcome::Skip);
    }
    if let Some(handle) = args
        .first()
        .and_then(|v| blocksim::model_workspace_handle(e, v))
    {
        let value = blocksim::model_workspace_method(e, handle, name, &args[1..], out)?
            .ok_or_else(|| "Invalid model workspace method.".to_string())?;
        return Ok(ChainOutcome::Return(value));
    }
    Ok(ChainOutcome::Pass)
}

fn hook_model_workspace_in_workspace(
    e: &mut Engine,
    args: &[Value],
    assign: bool,
    requested: bool,
    out: &mut Execution,
) -> Result<Option<Value>> {
    let Some(handle) = blocksim::model_workspace_handle(e, &args[0]) else {
        return Ok(None);
    };
    let value = if assign {
        blocksim::model_workspace_method(e, handle, "assignin", &args[1..], out)?
            .ok_or_else(|| "Invalid model workspace method.".to_string())?
    } else {
        blocksim::model_workspace_eval(e, handle, &args[1..], requested, out)?
    };
    Ok(Some(value))
}

fn hook_init_ext_states(ext: &mut ExtStateMap) {
    ext.insert(crate::blocksim::Registry::default());
    ext.insert(dicom::custom_dict::Dictionary::default());
    ext.insert(image_tiffobj::Table::default());
    ext.insert(image_tool_panels::State::default());
    ext.insert(image_cpselect::State::default());
    ext.insert(image_ipt_utils::IptPrefs::default());
    ext.insert(image_hdr_interfile::Registry::default());
    ext.insert(ode::OdePlotState::default());
}

fn hook_fl2_run(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.fl2_run(name, args, nargout, out)
}

fn hook_ctl_set(
    e: &mut Engine,
    a: &Array,
    steps: &[PathStep],
    value: &Array,
    deletion: bool,
    out: &mut Execution,
) -> Result<Option<Array>> {
    e.ctl_set(a, steps, value, deletion, out)
}

fn hook_statsx_outputs(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    e.statsx_outputs(name, args, count)
}

fn hook_rdx_read_matrix_sheet(e: &Engine, filename: &str, rest: &[Value]) -> Result<Value> {
    e.rdx_read_matrix_sheet(filename, rest)
}

fn hook_rdx_readcell(e: &Engine, args: &[Value]) -> Result<Value> {
    e.rdx_readcell(args)
}

fn hook_rdx_write_sheet(e: &mut Engine, args: &[Value]) -> Result<()> {
    e.rdx_write_sheet(args)
}

fn hook_rdx_writecell(e: &Engine, args: &[Value]) -> Result<()> {
    e.rdx_writecell(args)
}

#[unsafe(no_mangle)]
pub extern "Rust" fn matrust_family_hooks() -> &'static FamilyHooks {
    &HOOKS
}

// ---------------------------------------------------------------------------
// Family-side builtin claim predicates (`engine::builtin_claims`).

fn family_claims(name: &str) -> u128 {
    use crate::engine::{
        camera, comm, comm_wave, control_design, control_reduce, control_response, dist_fit,
        econ_tests, econ_vol, eig_more, filter_analysis, filter_extras, fuzzy, graphics_handles,
        graphics_ticks, iir, image_arith, image_basic, image_blocks, image_brisque, image_color,
        image_convert_rest, image_cpselect, image_deblur, image_display_query, image_esfr,
        image_esfr_plot, image_esfr_sharp, image_exr, image_hdr_interfile, image_index_rest,
        image_ipt_utils, image_metrics, image_morph, image_nifti, image_niqe, image_nitf,
        image_overlays, image_raw, image_regionprops3, image_roi, image_roi_legacy, image_roi_math,
        image_rset, image_seg_metrics, image_segment, image_tiffobj, image_tool_panels,
        image_viewers, image_volume_filters, image_volume_geom, image_volume_gradient,
        image_volume_morph, linear_models, mpc, nnet, nnet_plots, number_theory, outliers, pde,
        pde_geometry, pde_model, plots_2d_more, plots_compose, signal_spectral, signal_timedomain,
        spline_toolbox, stats_gaps, stats_models, stats_plots, stats_tests, volume, volume_seg,
        volume_viewer3d, wavelet,
    };
    use builtin_claims::*;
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
    if image_deblur::handles(name) {
        bits |= IMAGE_DEBLUR;
    }
    if image_metrics::handles(name) {
        bits |= IMAGE_METRICS;
    }
    if image_volume_filters::handles(name) {
        bits |= IMAGE_VOLUME_FILTERS;
    }
    if image_convert_rest::handles(name) {
        bits |= IMAGE_CONVERT_REST;
    }
    if image_seg_metrics::handles(name) {
        bits |= IMAGE_SEG_METRICS;
    }
    if image_ipt_utils::handles(name) {
        bits |= IMAGE_IPT_UTILS;
    }
    if image_volume_gradient::handles(name) {
        bits |= IMAGE_VOLUME_GRADIENT;
    }
    if image_index_rest::handles(name) {
        bits |= IMAGE_INDEX_REST;
    }
    if image_volume_geom::handles(name) {
        bits |= IMAGE_VOLUME_GEOM;
    }
    if image_volume_morph::handles(name) {
        bits |= IMAGE_VOLUME_MORPH;
    }
    if image_niqe::handles(name) {
        bits |= IMAGE_NIQE;
    }
    if image_brisque::handles(name) {
        bits |= IMAGE_BRISQUE;
    }
    if image_esfr::handles(name) {
        bits |= IMAGE_ESFR;
    }
    if image_esfr_sharp::handles(name) {
        bits |= IMAGE_ESFR_SHARP;
    }
    if image_esfr_plot::handles(name) {
        bits |= IMAGE_ESFR_PLOT;
    }
    if image_overlays::handles(name) {
        bits |= IMAGE_OVERLAYS;
    }
    if image_display_query::handles(name) {
        bits |= IMAGE_DISPLAY_QUERY;
    }
    if volume_viewer3d::handles(name) {
        bits |= VOLUME_VIEWER3D;
    }
    if volume_seg::handles(name) {
        bits |= VOLUME_SEG;
    }
    if image_color::handles(name) {
        bits |= IMAGE_COLOR;
    }
    if image_roi_math::handles(name) {
        bits |= IMAGE_ROI_MATH;
    }
    if image_roi::handles(name) {
        bits |= IMAGE_ROI;
    }
    if image_roi_legacy::handles(name) {
        bits |= IMAGE_ROI_LEGACY;
    }
    if image_viewers::handles(name) {
        bits |= IMAGE_VIEWERS;
    }
    if image_tool_panels::handles(name) {
        bits |= IMAGE_TOOL_PANELS;
    }
    if image_cpselect::handles(name) {
        bits |= IMAGE_CPSELECT;
    }
    if image_hdr_interfile::handles(name) {
        bits |= IMAGE_HDR_INTERFILE;
    }
    if image_exr::handles(name) {
        bits |= IMAGE_EXR;
    }
    if image_regionprops3::handles(name) {
        bits |= IMAGE_REGIONPROPS3;
    }
    if image_nitf::handles(name) {
        bits |= IMAGE_NITF;
    }
    if image_raw::handles(name) {
        bits |= IMAGE_RAW;
    }
    if image_rset::handles(name) {
        bits |= IMAGE_RSET;
    }
    if image_tiffobj::handles(name) {
        bits |= IMAGE_TIFFOBJ;
    }
    if image_nifti::handles(name) {
        bits |= IMAGE_NIFTI;
    }
    if image_blocks::handles(name) {
        bits |= IMAGE_BLOCKS;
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
    if graphics_ticks::is_tick_or_colororder(name) {
        bits |= GRAPHICS_TICKS_IS_TICK_OR_COLORORDER;
    }
    if stats_models::NAMES.contains(&name) {
        bits |= STATS_MODELS;
    }
    if econ_vol::METHODS.contains(&name) {
        bits |= ECON_VOL_METHODS;
    }
    if image_arith::handles(name) {
        bits |= IMAGE_ARITH;
    }
    bits
}

#[cfg(test)]
mod tests {
    use crate::engine::builtin_claims::*;
    use crate::engine::{
        camera, character_values, comm, comm_wave, control_design, control_reduce,
        control_response, dist_fit, econ_tests, econ_vol, eig_more, figure_pointer,
        filter_analysis, filter_extras, fuzzy, graphics_handles, graphics_ticks, iir, image_arith,
        image_basic, image_blocks, image_brisque, image_color, image_convert_rest, image_cpselect,
        image_deblur, image_display_query, image_esfr, image_esfr_plot, image_esfr_sharp,
        image_exr, image_hdr_interfile, image_index_rest, image_ipt_utils, image_metrics,
        image_morph, image_nifti, image_niqe, image_nitf, image_overlays, image_raw,
        image_regionprops3, image_roi, image_roi_legacy, image_roi_math, image_rset,
        image_seg_metrics, image_segment, image_tiffobj, image_tool_panels, image_viewers,
        image_volume_filters, image_volume_geom, image_volume_gradient, image_volume_morph,
        linear_models, mpc, nnet, nnet_plots, number_theory, outliers, parallel, pde, pde_geometry,
        pde_model, plots_2d_more, plots_compose, reductions, signal_spectral, signal_timedomain,
        spline_toolbox, stats_gaps, stats_models, stats_plots, stats_tests, strings, volume,
        volume_seg, volume_viewer3d, wavelet,
    };

    fn names() -> Vec<String> {
        let mut names: Vec<_> = include_str!("../tests/fixtures/builtin-claims-names.txt")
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
            (IMAGE_METRICS, image_metrics::handles(name)),
            (IMAGE_VOLUME_FILTERS, image_volume_filters::handles(name)),
            (IMAGE_CONVERT_REST, image_convert_rest::handles(name)),
            (IMAGE_VOLUME_GRADIENT, image_volume_gradient::handles(name)),
            (IMAGE_SEG_METRICS, image_seg_metrics::handles(name)),
            (IMAGE_INDEX_REST, image_index_rest::handles(name)),
            (IMAGE_IPT_UTILS, image_ipt_utils::handles(name)),
            (IMAGE_VOLUME_GEOM, image_volume_geom::handles(name)),
            (IMAGE_NIQE, image_niqe::handles(name)),
            (IMAGE_ESFR, image_esfr::handles(name)),
            (IMAGE_ESFR_SHARP, image_esfr_sharp::handles(name)),
            (IMAGE_ESFR_PLOT, image_esfr_plot::handles(name)),
            (IMAGE_OVERLAYS, image_overlays::handles(name)),
            (IMAGE_DISPLAY_QUERY, image_display_query::handles(name)),
            (VOLUME_VIEWER3D, volume_viewer3d::handles(name)),
            (VOLUME_SEG, volume_seg::handles(name)),
            (FIGURE_POINTER, figure_pointer::handles(name)),
            (IMAGE_COLOR, image_color::handles(name)),
            (IMAGE_ROI_MATH, image_roi_math::handles(name)),
            (IMAGE_ROI, image_roi::handles(name)),
            (IMAGE_ROI_LEGACY, image_roi_legacy::handles(name)),
            (IMAGE_VIEWERS, image_viewers::handles(name)),
            (IMAGE_TOOL_PANELS, image_tool_panels::handles(name)),
            (IMAGE_CPSELECT, image_cpselect::handles(name)),
            (IMAGE_BRISQUE, image_brisque::handles(name)),
            (IMAGE_VOLUME_MORPH, image_volume_morph::handles(name)),
            (IMAGE_HDR_INTERFILE, image_hdr_interfile::handles(name)),
            (IMAGE_EXR, image_exr::handles(name)),
            (IMAGE_REGIONPROPS3, image_regionprops3::handles(name)),
            (IMAGE_NIFTI, image_nifti::handles(name)),
            (IMAGE_NITF, image_nitf::handles(name)),
            (IMAGE_RAW, image_raw::handles(name)),
            (IMAGE_RSET, image_rset::handles(name)),
            (IMAGE_TIFFOBJ, image_tiffobj::handles(name)),
            (IMAGE_DEBLUR, image_deblur::handles(name)),
            (IMAGE_BLOCKS, image_blocks::handles(name)),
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
            (IMAGE_ARITH, image_arith::handles(name)),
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
            ((1u128 << 47) - 1)
                | IMAGE_ARITH
                | IMAGE_BLOCKS
                | IMAGE_DEBLUR
                | IMAGE_METRICS
                | IMAGE_VOLUME_FILTERS
                | IMAGE_CONVERT_REST
                | IMAGE_VOLUME_GRADIENT
                | IMAGE_SEG_METRICS
                | IMAGE_INDEX_REST
                | IMAGE_IPT_UTILS
                | IMAGE_VOLUME_GEOM
                | IMAGE_HDR_INTERFILE
                | IMAGE_EXR
                | IMAGE_REGIONPROPS3
                | IMAGE_NIFTI
                | IMAGE_NITF
                | IMAGE_RAW
                | IMAGE_VOLUME_MORPH
                | IMAGE_NIQE
                | IMAGE_BRISQUE
                | IMAGE_ESFR
                | IMAGE_ESFR_SHARP
                | IMAGE_ESFR_PLOT
                | IMAGE_OVERLAYS
                | IMAGE_DISPLAY_QUERY
                | VOLUME_SEG
                | IMAGE_RSET
                | VOLUME_VIEWER3D
                | IMAGE_ROI_MATH
                | IMAGE_TIFFOBJ
                | IMAGE_ROI
                | IMAGE_ROI_LEGACY
                | IMAGE_VIEWERS
                | FIGURE_POINTER
                | IMAGE_TOOL_PANELS
                | IMAGE_CPSELECT,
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
