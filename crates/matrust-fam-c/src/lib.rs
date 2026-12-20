//! Image processing, volume, registration, camera calibration, DICOM, video,
//! and file readers for MatRust.

pub(crate) use matrust_core_model::parallel;
pub(crate) use matrust_core_model::{
    Array, CategoricalArray, CellArray, CharacterRow, Complex64, ComplexMatrix, DatetimeArray,
    FunctionHandle, GraphicsArray, GraphicsHandle, GraphicsKind, LogicalMatrix, Matrix,
    NumericClass, ObjectIdentity, Result, StringArray, StructArray, TableArray, TypedArray, array,
    complex_matrix, datetime_array, display_format, dsp, files, matrix, plot, script_containers,
    sparse, struct_array, syntax, table_array, typed_array,
};
pub(crate) use matrust_engine::Engine;

pub mod engine {
    pub(crate) use matrust_core_model::syntax::Expr;
    #[cfg(target_arch = "wasm32")]
    pub(crate) use matrust_engine::engine::browser;
    pub(crate) use matrust_engine::engine::{
        DialogReply, DialogRequest, Engine, Execution, FigurePointerMode, FigurePointerRequest,
        MAX_FIGURE_POINTS, RoiActionKind, Value, classdef, dates, dialogs, env_files,
        figure_pointer, graphics_handles, import_options, lang_more, lang_utils, limits, nd,
        objects, plot_properties, plots_2d_more, profiler, sci_more, sparse_fns, string_class,
        table_fns,
    };
    pub(crate) use matrust_fam_b::engine::{pde_modeler_app_hooks, stats_dist, stats_models};

    pub mod camcal_app_hooks;
    pub mod camera;
    pub mod dicom;
    pub mod files_more;
    mod image_analyze_dpx;
    pub mod image_arith;
    pub mod image_basic;
    pub mod image_blocks;
    pub mod image_brisque;
    #[cfg(feature = "plot-export")]
    mod image_ccitt;
    pub mod image_cform;
    pub mod image_color;
    pub mod image_color_diff;
    pub mod image_colorchecker;
    pub mod image_convert_rest;
    pub mod image_cpselect;
    pub mod image_deblur;
    pub mod image_demosaic;
    pub mod image_display_query;
    pub mod image_esfr;
    pub mod image_esfr_plot;
    pub mod image_esfr_sharp;
    pub mod image_exr;
    pub mod image_hdr;
    pub mod image_hdr_interfile;
    pub mod image_icc;
    pub mod image_index_rest;
    pub mod image_indexed_cmap;
    pub mod image_ipt_utils;
    mod image_jp2;
    #[cfg(feature = "plot-export")]
    mod image_jpeg_ext;
    pub mod image_metrics;
    pub mod image_morph;
    pub mod image_nifti;
    pub mod image_niqe;
    pub mod image_nitf;
    pub mod image_overlays;
    pub mod image_plots_misc;
    pub mod image_quadtree;
    pub mod image_raw;
    pub mod image_regionprops3;
    pub mod image_roi;
    pub mod image_roi_legacy;
    pub mod image_roi_math;
    pub mod image_rset;
    pub mod image_seg_metrics;
    pub mod image_segment;
    pub mod image_tiffobj;
    pub mod image_tonemap;
    pub mod image_tool_panels;
    pub mod image_viewers;
    pub mod image_volume_filters;
    pub mod image_volume_geom;
    pub mod image_volume_gradient;
    pub mod image_volume_morph;
    pub mod implay;
    pub mod readers;
    pub mod regest_app_hooks;
    pub mod registration;
    pub mod video;
    pub mod volume;
    pub mod volume_seg;
    pub mod volume_viewer3d;
    pub mod volume_viewer_app_hooks;
}

/// Extension traits implemented on [`matrust_engine::Engine`] by `matrust-fam-c`.
pub mod prelude {
    pub use crate::engine::files_more::FilesMoreExt;
    pub use crate::engine::image_basic::ImageBasicExt;
    pub use crate::engine::image_morph::ImageMorphExt;
    pub use crate::engine::readers::ReadersExt;
}

#[cfg(test)]
mod test_hooks {
    use crate::Result;
    use crate::engine::image_basic::ImageBasicExt;
    use crate::engine::{Engine, Execution, Value, dicom, image_basic, image_color};
    use matrust_engine::engine::hooks::{
        ExtStateMap, FamilyEntry, FamilyHooks, OutputsEntry, test_stub,
    };

    fn init_fam_c_ext_states(ext: &mut ExtStateMap) {
        ext.insert(dicom::custom_dict::Dictionary::default());
    }

    fn fam_image_color(
        e: &mut Engine,
        name: &str,
        args: &[Value],
        _names: &[String],
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        if !image_color::handles(name) {
            return Ok(None);
        }
        Ok(Some(image_color::call(e, name, args, 1, out)?.remove(0)))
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

    const FAM_C_FAMILIES_RUN_3: &[FamilyEntry] = &[
        test_stub::entry("family:image_color", fam_image_color),
        test_stub::entry("family:image_basic", fam_image_basic),
    ];

    const FAM_C_OUTPUTS_RUN_9: &[OutputsEntry] = &[
        test_stub::outputs_entry("image_color", image_color::eval_outputs_branch),
        test_stub::outputs_entry("image_basic", image_basic::eval_outputs_branch),
    ];

    static FAM_C_TEST_HOOKS: FamilyHooks = FamilyHooks {
        families_run_3: FAM_C_FAMILIES_RUN_3,
        outputs_run_9: FAM_C_OUTPUTS_RUN_9,
        init_ext_states: init_fam_c_ext_states,
        ..test_stub::EMPTY_HOOKS
    };

    #[unsafe(no_mangle)]
    extern "Rust" fn matrust_family_hooks() -> &'static FamilyHooks {
        &FAM_C_TEST_HOOKS
    }
}
