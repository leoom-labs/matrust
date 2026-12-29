//! Real-valued MATLAB-style numerical engine. The UI is an optional consumer.

#[cfg(feature = "plot-export")]
pub use matrust_core_model::export;
pub use matrust_core_model::{
    Array, CategoricalArray, CellArray, CharacterRow, Complex64, ComplexMatrix, DatetimeArray,
    DurationArray, FunctionHandle, GraphicsArray, GraphicsHandle, GraphicsKind, LogicalMatrix,
    MATLAB_NAN, Matrix, NumericClass, ObjectIdentity, Result, Scalar, StringArray, StructArray,
    TableArray, TypedArray, array, categorical_array, complex_matrix, containers, datetime_array,
    display_format, dsp, duration_array, files, function_handle, graphics_objects,
    initialize_worker_pool, logical, matrix, plot, scalar, script_containers, sparse, string_array,
    struct_array, syntax, table_array, typed_array,
};
pub use matrust_engine::help;

pub mod bench;
pub use matrust_fam_b::blocksim;
pub mod document;
pub mod editor;
pub mod engine {
    #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
    pub use matrust_engine::engine::audio_output_sample;
    pub use matrust_engine::engine::env_files::preferences_folder;
    pub use matrust_engine::engine::{
        DebugBreakpoint, DebugBreakpointOp, DebugFrame, DebugHoverValue, DebugStack, DebugVariable,
        DialogReply, DialogRequest, Engine, Execution, FigureButtonEvent, FigureButtonPhase,
        FigureFileEvent, FigurePointerMode, FigurePointerPick, FigurePointerPolicy,
        FigurePointerRequest, FileDiagnostic, FileFilter, GraphicsFrame, GridSpan, GridTrack, HELP,
        HostIo, Limits, MAX_FIGURE_POINTS, MessageIcon, ParforCutoffGuard, ParforCutoffOverride,
        ParforPath, RoiAction, RoiActionKind, RoiGeometry, RoiPart, UiEvent, UiKind, UiLayout,
        UiLiveValue, UiNodeSnapshot, UiSnapshot, UiTableCell, UiWidgetSnapshot, UiWindowSnapshot,
        Value, app_designer_model, app_launchers, apply_figure_button_event, apply_roi_action,
        capture_ui_snapshot, comm_app_hooks, compare, compare_builtin, debug_apply_breakpoint_op,
        debug_bp_ops_pending, debug_breakpoints, debug_clear_breakpoint,
        debug_clear_file_breakpoints, debug_hover_lookup, debug_set_breakpoint,
        debug_set_breakpoint_enabled, debug_stack, debug_sync_file_breakpoints, debug_variables,
        dispatch_trace, dispatch_ui_event, dispatch_ui_event_or_warn, figure_pointer_policies,
        flush_slot_trace, hooks, lti_class, parfor_last_path, parfor_max_retained_record_bytes,
        parfor_max_retained_results, parfor_test_cutoff_override, parfor_test_panic_at,
        parfor_test_started_mask, random, reset_parfor_test_stats, roi_drag, roi_flag, roi_handles,
        roi_interactions, slot_loop_compile_count, ws_bytes_hint_reset_stats, ws_bytes_hint_stats,
    };
    pub(crate) use matrust_engine::engine::{
        builtin_claims, categorical_fns, comm, comm_wave, cplx_poly, digital_filter, eig_more,
        fam_cplx_poly, fam_sparse_fns, filter_analysis, filter_extras, graphics_handles,
        graphics_ticks, has_user_function, host_io, iir, import_options, iter_solvers, linalg_more,
        linear_algebra2, nd, number_theory, objects, plots_2d_more, plots_compose, profiler,
        quadrature, sci_more, set_operations, signal_spectral, signal_timedomain, sparse_fns,
        special_fns, spline_toolbox, string_class, sym, trig_more, ui_components, value_equality,
        wavelet,
    };
    #[cfg(test)]
    pub(crate) use matrust_engine::engine::{
        character_values, figure_pointer, parallel, reductions, strings,
    };

    pub(crate) use matrust_fam_b::engine::{
        blocksim, blocksim_a1, blocksim_input, blocksim_sf, control_design, control_lti,
        control_reduce, control_response, curve_fit, dist_fit, dist_objects, econ, econ_tests,
        fuzzy, linear_models, mpc, nnet_plots, ode, ode_more, optim_con, optim_global, optim_nl,
        outliers, pde, pde_geometry, pde_mesher, stats_dist, stats_gaps, stats_models, stats_more,
        stats_plots, stats_tests, sysid,
    };
    pub use matrust_fam_b::engine::{
        econ_app_hooks, econ_vol, fuzzy_app_hooks, mpc_app_hooks, neural_app_hooks, nnet,
        pde_app_model, pde_model, pde_modeler_app_hooks,
    };

    pub use matrust_fam_c::engine::{
        camcal_app_hooks, implay, regest_app_hooks, volume_viewer_app_hooks,
    };
    pub(crate) use matrust_fam_c::engine::{
        camera, dicom, files_more, image_arith, image_basic, image_blocks, image_brisque,
        image_cform, image_color, image_color_diff, image_colorchecker, image_convert_rest,
        image_cpselect, image_deblur, image_demosaic, image_display_query, image_esfr,
        image_esfr_plot, image_esfr_sharp, image_exr, image_hdr, image_hdr_interfile, image_icc,
        image_index_rest, image_indexed_cmap, image_ipt_utils, image_metrics, image_morph,
        image_nifti, image_niqe, image_nitf, image_overlays, image_plots_misc, image_quadtree,
        image_raw, image_regionprops3, image_roi, image_roi_legacy, image_roi_math, image_rset,
        image_seg_metrics, image_segment, image_tiffobj, image_tonemap, image_tool_panels,
        image_viewers, image_volume_filters, image_volume_geom, image_volume_gradient,
        image_volume_morph, readers, registration, video, volume, volume_seg, volume_viewer3d,
    };
}
mod family_registry;
pub mod session;
pub mod simulation;
pub mod variable_edit;

pub use engine::blocksim::{BlocksimExt, LoggedSignal};
#[doc(hidden)]
pub use engine::dicom::collection::with_dicom_collection_count;
pub use engine::files_more::{DicomBrowserPresentation, present_dicom_browser};
#[doc(hidden)]
pub use engine::image_morph::st_min_cut as graphcut_st_min_cut;
pub use engine::image_tool_panels::{
    has_active_pixel_tools, update_pixel_tools_at, update_pixel_tools_for_axes,
};
pub use engine::mpc::estimator::MpcEstimator;
pub use engine::mpc::prediction::MpcPredictionModel;
pub use engine::mpc::{mpc_prediction_model, mpc_prediction_ss};
#[doc(hidden)]
pub use engine::pde_mesher::{MeshOpts, TriMesh, pde_mesh_from_dl};
pub use engine::{
    DebugBreakpoint, DebugBreakpointOp, DebugFrame, DebugHoverValue, DebugStack, DebugVariable,
    Engine, Execution, HostIo, debug_apply_breakpoint_op, debug_bp_ops_pending, debug_breakpoints,
    debug_clear_breakpoint, debug_clear_file_breakpoints, debug_hover_lookup, debug_set_breakpoint,
    debug_set_breakpoint_enabled, debug_stack, debug_sync_file_breakpoints, debug_variables,
    flush_slot_trace,
};

/// Release version shown by the console, the desktop banner and About.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
