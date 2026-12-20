//! MATLAB-compatible interpreter, runtime engine, help, symbolic glue,
//! signal processing, linear algebra, and graphics for MatRust.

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
pub(crate) use matrust_core_model::{broadcast2, clock, parallel, struct_display};

pub mod engine;
pub mod help;

pub use engine::{
    DebugBreakpoint, DebugBreakpointOp, DebugFrame, DebugHoverValue, DebugStack, DebugVariable,
    Engine, Execution, HostIo, debug_apply_breakpoint_op, debug_bp_ops_pending, debug_breakpoints,
    debug_clear_breakpoint, debug_clear_file_breakpoints, debug_hover_lookup, debug_set_breakpoint,
    debug_set_breakpoint_enabled, debug_stack, debug_sync_file_breakpoints, debug_variables,
    flush_slot_trace,
};
