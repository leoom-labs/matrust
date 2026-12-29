//! Dynamics, ODE/PDE, control, MPC, optimization, statistics, machine
//! learning, and block-diagram simulation for MatRust.

pub(crate) use matrust_core_model::parallel;
pub(crate) use matrust_core_model::{
    Array, CategoricalArray, CellArray, CharacterRow, Complex64, ComplexMatrix, FunctionHandle,
    GraphicsArray, GraphicsHandle, GraphicsKind, LogicalMatrix, MATLAB_NAN, Matrix, NumericClass,
    Result, StringArray, StructArray, TableArray, TypedArray, containers, display_format, dsp,
    files, matrix, plot, script_containers, sparse, struct_array, syntax, table_array, typed_array,
};
pub(crate) use matrust_engine::{Engine, help};

pub mod blocksim;

pub mod engine {
    pub(crate) use matrust_core_model::syntax::Expr;
    pub(crate) use matrust_engine::engine::{
        Engine, Execution, Fma, Value, arrays_more, classdef, complex_values, graphics,
        graphics_pictures, indexing, lang_more, lang_utils, limits, lti_class, nd_reduce, objects,
        poly_interp, profiler, random, shape_arguments, sparse_solve, special_fns, string_class,
        table_fns, timeseries, user_functions,
    };

    pub mod blocksim;
    pub mod blocksim_a1;
    pub mod blocksim_input;
    pub mod blocksim_sf;
    mod classifier_objects;
    pub mod control_design;
    pub mod control_lti;
    pub mod control_reduce;
    pub mod control_response;
    pub mod curve_fit;
    pub mod dist_fit;
    pub mod dist_objects;
    pub mod econ;
    pub mod econ_app_hooks;
    pub mod econ_tests;
    pub mod econ_vol;
    pub mod fuzzy;
    pub mod fuzzy_app_hooks;
    pub mod linear_models;
    pub mod mpc;
    pub mod mpc_app_hooks;
    pub mod neural_app_hooks;
    pub mod nnet;
    pub mod nnet_plots;
    pub mod ode;
    pub(crate) mod ode_api;
    pub mod ode_more;
    pub mod optim_con;
    pub mod optim_global;
    pub mod optim_nl;
    pub mod outliers;
    pub mod pde;
    pub mod pde_app_model;
    pub mod pde_geometry;
    mod pde_legacy;
    mod pde_mesh;
    pub mod pde_mesher;
    pub mod pde_model;
    pub mod pde_modeler_app_hooks;
    mod pde_plot;
    mod pde_solve;
    pub mod stats_dist;
    pub mod stats_gaps;
    pub mod stats_models;
    pub mod stats_more;
    pub mod stats_plots;
    pub mod stats_tests;
    pub mod sysid;
}

pub use engine::blocksim::{BlocksimExt, BlocksimOpsExt, LoggedSignal};

/// Extension traits implemented on [`matrust_engine::Engine`] by `matrust-fam-b`.
pub mod prelude {
    pub use crate::engine::blocksim::{BlocksimExt, BlocksimOpsExt};
    pub use crate::engine::control_lti::ControlLtiExt;
    pub use crate::engine::ode::OdeExt;
    pub use crate::engine::ode_more::OdeMoreExt;
    pub use crate::engine::stats_dist::StatsDistExt;
    pub use crate::engine::stats_gaps::StatsGapsExt;
    pub use crate::engine::stats_models::StatsModelsExt;
    pub use crate::engine::stats_more::StatsMoreExt;
    pub use crate::engine::stats_tests::StatsTestsExt;
}

#[cfg(test)]
mod test_hooks {
    use crate::Result;
    use crate::engine::control_lti::ControlLtiExt;
    use crate::engine::{Engine, Execution, Value, ode, ode_more};
    use matrust_engine::engine::hooks::{FamilyEntry, FamilyHooks, OutputsEntry, test_stub};

    fn fam_control_lti(
        e: &mut Engine,
        name: &str,
        args: &[Value],
        _names: &[String],
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        e.ctl_call(name, args, out)
    }

    const FAM_B_FAMILIES_RUN_9: &[FamilyEntry] =
        &[test_stub::entry("family:control_lti", fam_control_lti)];

    const FAM_B_OUTPUTS_RUN_8: &[OutputsEntry] = &[
        test_stub::outputs_entry("ode", ode::eval_outputs_branch),
        test_stub::outputs_entry("ode_more", ode_more::eval_outputs_branch),
    ];

    static FAM_B_TEST_HOOKS: FamilyHooks = FamilyHooks {
        families_run_9: FAM_B_FAMILIES_RUN_9,
        outputs_run_8: FAM_B_OUTPUTS_RUN_8,
        ..test_stub::EMPTY_HOOKS
    };

    #[unsafe(no_mangle)]
    extern "Rust" fn matrust_family_hooks() -> &'static FamilyHooks {
        &FAM_B_TEST_HOOKS
    }
}
