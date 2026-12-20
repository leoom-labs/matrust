//! Link-time facade seam for engine-to-family dispatch and builtin claims.
//!
//! `matrust-engine` calls [`hooks`] to reach the ordered family tables and
//! family claim predicates implemented in `src/family_registry.rs` (`facade`)
//! without importing any family module. The facade exports the single
//! `#[unsafe(no_mangle)] extern "Rust" fn matrust_family_hooks()` symbol, so
//! hot dispatch paths pay no lock, allocation, or registration step.

use super::graphics_handles::Located;
use super::import_options::{CellGrid, CellRange, SheetChoice};
use super::{Engine, Execution, Value};
use crate::{
    Array, GraphicsHandle, ObjectIdentity, Result,
    plot::{
        Figure, ImageDataClass, OrthosliceViewerObject, RoiObject, RoiShape, SliceViewerObject,
        VolumeObject,
    },
    syntax::{Evaluation, Expr, PathStep, Token},
};
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    path::Path,
    sync::atomic::AtomicBool,
};

/// Type-erased per-`Engine` extension state owned by family crates.
pub trait EngineExtState: Any + Send + Sync {
    fn clone_box(&self) -> Box<dyn EngineExtState>;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
}

impl<T: Clone + Send + Sync + 'static> EngineExtState for T {
    fn clone_box(&self) -> Box<dyn EngineExtState> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// Heterogeneous map of family-owned state attached to an [`Engine`].
#[derive(Default)]
pub struct ExtStateMap(HashMap<TypeId, Box<dyn EngineExtState>>);

impl Clone for ExtStateMap {
    fn clone(&self) -> Self {
        Self(
            self.0
                .iter()
                .map(|(&k, v)| (k, (**v).clone_box()))
                .collect(),
        )
    }
}

impl ExtStateMap {
    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.0
            .get(&TypeId::of::<T>())
            .and_then(|v| (**v).as_any().downcast_ref::<T>())
    }

    pub fn get_or_default<T: Default + Clone + Send + Sync + 'static>(&mut self) -> &mut T {
        (**self
            .0
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(T::default())))
        .as_any_mut()
        .downcast_mut::<T>()
        .expect("ExtStateMap TypeId mismatch")
    }

    pub fn insert<T: Clone + Send + Sync + 'static>(&mut self, value: T) {
        self.0.insert(TypeId::of::<T>(), Box::new(value));
    }

    pub fn remove<T: 'static>(&mut self) -> Option<T> {
        self.0
            .remove(&TypeId::of::<T>())
            .and_then(|v| v.into_any().downcast::<T>().ok().map(|b| *b))
    }
}

/// One family's call: `(engine, name, args, names, out)`. `names` are the
/// call's output names (`table_fns`); the chain passes `&[]` once it has
/// handed them to `lang_more` (`functions.lng.call_names`).
pub type FamilyFn =
    fn(&mut Engine, &str, &[Value], &[String], &mut Execution) -> Result<Option<Value>>;

/// One labelled `family:*` branch of the dispatch chain.
pub struct FamilyEntry {
    /// Dispatch-trace label (`family:<name>`).
    pub label: &'static str,
    pub call: FamilyFn,
}

/// [`FamilyFn`] for the families that take the argument list by value:
/// the adapter moves `args` out and, when the family declines (`Ok(None)`),
/// puts the list it handed back (possibly converted) in its place.
pub type FamilyArgsFn =
    fn(&mut Engine, &str, &mut Vec<Value>, &[String], &mut Execution) -> Result<Option<Value>>;

/// One labelled `family:*` branch whose family takes the argument list by value.
pub struct FamilyArgsEntry {
    /// Dispatch-trace label (`family:<name>`).
    pub label: &'static str,
    pub call: FamilyArgsFn,
}

/// One multi-output branch: `(engine, expression, targets, out)`.
pub type OutputsFn =
    fn(&mut Engine, &Expr, &[Option<String>], &mut Execution) -> Result<Option<Vec<Value>>>;

/// One labelled fam_a/fam_b/fam_c branch of `eval_outputs`.
pub struct OutputsEntry {
    /// `<module>` or `<module>:<n>` of the adapter (`eval_outputs_branch[_n]`).
    /// Names the entry for readers; `eval_outputs` has no dispatch trace.
    #[allow(dead_code)]
    pub label: &'static str,
    pub call: OutputsFn,
}

/// [`OutputsFn`] for a branch after `eval_outputs` has evaluated the call's
/// arguments: `(engine, name, values, count, out)`; `values` is borrowed.
pub type OutputsValuesFn =
    fn(&mut Engine, &str, &[Value], usize, &mut Execution) -> Result<Option<Vec<Value>>>;

/// One labelled fam_a/fam_b branch that takes the evaluated arguments.
pub struct OutputsValuesEntry {
    /// `<module>` of the adapter (`eval_outputs_values`).
    /// Names the entry for readers; `eval_outputs` has no dispatch trace.
    #[allow(dead_code)]
    pub label: &'static str,
    pub call: OutputsValuesFn,
}

/// I/O shape of an LTI container, for the multi-output `size` tail of
/// `eval_outputs` (`control_lti::io_shape`).
pub type OutputsIoShapeFn = fn(&Array) -> Option<(usize, usize)>;

/// Result of a guarded chain branch (`prehook:*`, mixed `claims:*`, `object:*`).
pub enum ChainOutcome {
    /// Branch did not match (no dispatch trace entry).
    Skip,
    /// Branch name pre-check matched but fell through (`trace.pass(label)`).
    Pass,
    /// Branch ended dispatch (`trace.hit(label)`).
    Return(Value),
}

/// One guarded chain branch: `(engine, claim_bits, name, args, out)`.
pub type ChainFn = fn(&mut Engine, u128, &str, &[Value], &mut Execution) -> Result<ChainOutcome>;

/// One labelled branch of the dispatch chain with custom guard/pass semantics.
pub struct ChainEntry {
    /// Dispatch-trace label (`prehook:*`, `claims:*`, `object:*`).
    pub label: &'static str,
    pub call: ChainFn,
}

/// One claim-gated branch of the dispatch chain: `(engine, name, args, out)`.
pub type ClaimCallFn = fn(&mut Engine, &str, &[Value], &mut Execution) -> Result<Value>;

/// One labelled `claims:*` branch gated solely by `claims.has(bit)`.
pub struct ClaimEntry {
    pub bit: u128,
    /// Dispatch-trace label (`claims:<BIT>`).
    pub label: &'static str,
    pub call: ClaimCallFn,
}

/// One consecutive run of `claims:*` branches, pre-filtered by `mask` (bitwise OR
/// of every entry's `bit`) so non-matching calls pay a single bitwise AND.
#[derive(Clone, Copy)]
pub struct ClaimRun {
    pub mask: u128,
    pub entries: &'static [ClaimEntry],
}

/// Custom display hook for 3-D volume objects in `disp` (`volume::show::volume_display`).
pub type VolumeDisplayFn = fn(&Engine, &Array) -> Option<String>;

/// Undefined-method diagnostic for econometrics volatility models (`econ_vol::undefined_method`).
pub type UndefinedMethodFn = fn(&str) -> String;

/// Family-side builtin claim bitmask computation (`builtin_claims`).
pub type ClaimsFn = fn(&str) -> u128;

/// One statement-execution hook (`execute_evaluation`): returns `Ok(true)` when
/// the statement was handled and `execute_evaluation` must return `Ok(())`.
pub type ExecStmtFn = fn(&mut Engine, &Evaluation, &mut Execution) -> Result<bool>;

/// One labelled fam_b/fam_c branch of `execute_evaluation`.
pub struct ExecStmtEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub call: ExecStmtFn,
}

/// One expression-evaluation hook (`eval_inner` pre/post `obj_eval` for
/// `Expr::Field | Expr::Index`).
pub type EvalExprFn = fn(&mut Engine, &Expr, &mut Execution) -> Result<Option<Value>>;

/// One labelled expression-evaluation hook in `eval_inner`.
pub struct EvalExprEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub call: EvalExprFn,
}

/// Bare-name predicate in `eval_inner`: returns `true` when `name` should be
/// evaluated as a zero-argument call.
pub type BareNameFn = fn(&str) -> bool;

/// One labelled bare-name predicate in `eval_inner`.
pub struct EvalBareEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub matches: BareNameFn,
}

/// Read-only `Engine -> Result<Value>` hook (`image_tiffobj::class_constants`).
pub type EngineValueFn = fn(&Engine) -> Result<Value>;

/// Result of a unary-operator hook in `eval_inner`.
pub enum UnaryOutcome {
    /// Hook did not match; continue to next check.
    Pass,
    /// Hook matched unary `+`: return the original value without cloning.
    Keep,
    /// Hook produced a new value.
    Return(Value),
}

/// Unary operator hook in `eval_inner`: `(engine, negative, value)`.
pub type UnaryFn = fn(&mut Engine, bool, &Value) -> Result<UnaryOutcome>;

/// One labelled unary-operator hook in `eval_inner`.
pub struct UnaryEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub call: UnaryFn,
}

/// Transpose operator hook in `eval_inner`: `(engine, conjugate, value)`.
pub type TransposeFn = fn(&mut Engine, bool, &Value) -> Result<Option<Value>>;

/// One labelled transpose hook in `eval_inner`.
pub struct TransposeEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub call: TransposeFn,
}

/// Container indexing hook in `eval_inner`: `(engine, array, args, out)`.
pub type IndexFn = fn(&mut Engine, &Array, &[Expr], &mut Execution) -> Result<Option<Value>>;

/// One labelled indexing hook in `eval_inner`.
pub struct IndexEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub call: IndexFn,
}

/// Predicate matching a `Value` for a binary arithmetic hook.
pub type ValueMatchesFn = fn(&Value) -> bool;

/// Binary arithmetic hook in `arith_value`: `(engine, op, a, b, out)`.
pub type BinaryFn = fn(&mut Engine, &Token, &Value, &Value, &mut Execution) -> Result<Value>;

/// One labelled binary-operator hook in `arith_value`.
pub struct BinaryEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub matches: ValueMatchesFn,
    pub call: BinaryFn,
}

/// Predicate matching a matrix literal's evaluated rows for concatenation.
pub type ConcatMatchesFn = fn(&Engine, &[Vec<Value>]) -> bool;

/// Matrix-literal concatenation hook in `finish_matrix_literal`.
pub type ConcatFn = fn(&mut Engine, Vec<Vec<Value>>, &mut Execution) -> Result<Value>;

/// One labelled concatenation hook in `finish_matrix_literal`.
pub struct ConcatEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub matches: ConcatMatchesFn,
    pub call: ConcatFn,
}

/// Object method/query pre-hook in `graphics_call_with_line_defaults`.
pub type ObjectCallFn = fn(&mut Engine, &str, &[Value], &mut Execution) -> Result<Option<Value>>;

/// One labelled object pre-hook in `graphics_call_with_line_defaults`.
pub struct ObjectCallEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub call: ObjectCallFn,
}

/// Class-name query on a struct-backed array (`control_lti::class`, `sysid::class`).
pub type ArrayClassFn = fn(&Array) -> Option<&'static str>;

/// Side-effect hook on `Engine` (`image_tiffobj::sweep`).
pub type EngineVoidFn = fn(&mut Engine);

/// Multi-output hook taking target count (`fl2_eval_outputs`, `rdx_eval_outputs`).
pub type EvalOutputsCountFn =
    fn(&mut Engine, &Expr, usize, &mut Execution) -> Result<Option<Vec<Value>>>;

/// No-output statement setter hook in `obj_statement` (`setEstimator`/`setindist`/`setoutdist`,
/// no-output `set(mpc, ...)` and `set(lti, ...)`). Returns `Ok(true)` when handled.
pub type ObjStmtSetterFn = fn(
    &mut Engine,
    &str,
    &[Expr],
    &[Value],
    Option<(String, Vec<PathStep>)>,
    bool,
    &mut Execution,
) -> Result<bool>;

/// Plain image buffer crossing the `engine` / `fam_c` boundary (`image_commands` <-> `image_basic`).
pub struct ImageBuffer {
    pub h: usize,
    pub w: usize,
    pub c: usize,
    pub class: ImageDataClass,
    pub data: Vec<f64>,
}

/// Multi-output builtin call hook (`image_roi::call`, `handles.rs` branches).
pub type HandleBuiltinCallFn =
    fn(&mut Engine, &str, &[Value], usize, &mut Execution) -> Result<Vec<Value>>;

/// `fam_c` (`image_roi*`, `volume*`, `image_basic`) hooks used by `graphics_handles` and `dialogs`.
pub struct GraphicsFamCHooks {
    pub roi_legacy_class_name_in: fn(Option<&Figure>, &GraphicsHandle) -> Option<&'static str>,
    pub roi_is_property: fn(RoiShape, &str) -> bool,
    pub roi_is_roi: fn(&Value) -> bool,
    pub roi_call: HandleBuiltinCallFn,
    pub roi_get_property: fn(&mut Engine, &GraphicsHandle, &[Value]) -> Result<Value>,
    pub roi_set_properties: fn(&mut Engine, &GraphicsHandle, &[Value]) -> Result<()>,
    pub slice_viewer_get: fn(&SliceViewerObject, &str, Value) -> Result<Value>,
    pub orthoslice_viewer_get: fn(&OrthosliceViewerObject, &str, Value) -> Result<Value>,
    pub viewer_set: fn(&mut Engine, &GraphicsHandle, u32, &[Value]) -> Result<()>,
    pub retire_axes_viewer: fn(&mut Figure, &ObjectIdentity) -> Result<()>,
    pub volume_get: fn(&Engine, &VolumeObject, &str, Value) -> Result<Value>,
    pub volume_set: fn(&mut Engine, &ObjectIdentity, Located, &[Value]) -> Result<()>,
    pub alphamap_call: fn(&mut Engine, &[Value], usize) -> Result<Value>,
    pub volume_surface_call: fn(&mut Engine, &str, &[Value], &mut Execution) -> Result<Value>,
    pub image_decode: fn(&Engine, &str, &Value) -> Result<ImageBuffer>,
    pub image_encode: fn(&Engine, ImageBuffer) -> Result<Value>,
    pub ipt_imshow_border_tight: fn(&Engine) -> bool,
    pub ipt_imshow_initial_magnification: fn(&Engine) -> Option<f64>,
    pub fl2_run: HandleBuiltinCallFn,
}

/// Callback used by `figure_pointer/roi.rs` to mutate an axes' ROI list via `image_roi::update_rois`.
pub type RoiUpdateFn = fn(
    &mut Engine,
    &GraphicsHandle,
    &mut dyn FnMut(&mut Vec<RoiObject>, usize) -> Result<()>,
) -> Result<()>;

/// ROI event callback hook (`image_roi::fire_event`).
pub type RoiFireEventFn = fn(
    &mut Engine,
    &GraphicsHandle,
    &str,
    &RoiObject,
    &RoiObject,
    Option<(&str, &str)>,
    &mut Execution,
) -> Result<()>;

/// `fam_c` (`image_color`, `image_roi_math`, `image_roi*`) hooks used by `figure_pointer*`.
pub struct FigurePointerFamCHooks {
    pub color_arity: fn(&str, &[Value], usize, usize) -> Result<()>,
    pub color_nums: fn(&str, &Value) -> Result<Vec<f64>>,
    pub color_world_pixel: fn(usize, [f64; 2], f64) -> f64,
    pub color_pixels: fn(&Engine, &[Value], usize) -> Result<Vec<Value>>,
    pub roipoly: fn(&Engine, &[Value], usize) -> Result<Vec<Value>>,
    pub roi_legacy_apply_drag:
        fn(&mut Engine, &GraphicsHandle, &RoiObject, &mut Execution) -> Result<()>,
    pub roi_update: RoiUpdateFn,
    pub roi_fire_event: RoiFireEventFn,
    pub roi_delete: fn(&mut Engine, &GraphicsHandle, &mut Execution) -> Result<()>,
}

/// LTI nested assignment hook (`control_lti::ctl_set`) used by `structs.rs`.
pub type CtlSetFn =
    fn(&mut Engine, &Array, &[PathStep], &Array, bool, &mut Execution) -> Result<Option<Array>>;

/// Multi-output `stats_more` hook (`statsx_outputs`) used by `handles.rs`.
pub type StatsOutputsFn = fn(&mut Engine, &str, &[Value], usize) -> Result<Vec<Value>>;

/// `fam_b`/`fam_c` struct display, eval, LTI field, and ROI method hooks used by `structs.rs`.
pub struct StructFamHooks {
    pub display_pre: fn(&Engine, &Array) -> Result<Option<String>>,
    pub roi_eval: EvalExprFn,
    pub lti_field_value: fn(&Engine, &Array, &str) -> Result<Option<Value>>,
    pub roi_legacy_is_method: BareNameFn,
    pub roi_is_method: BareNameFn,
    pub ctl_set: CtlSetFn,
}

/// One ordered builtin-handle branch in `handles.rs`.
pub struct HandleBuiltinEntry {
    #[allow(dead_code)]
    pub label: &'static str,
    pub handles: BareNameFn,
    pub call: HandleBuiltinCallFn,
}

/// Numeric struct tag -> class name hook for `lang_more::lng_tag`.
pub type FamTagClassFn = fn(f64) -> Option<&'static str>;

/// Family desktop app launcher hook in `env_files.rs`.
pub type OpenFamAppFn =
    fn(&mut Engine, &str, &[Value], usize, &mut Execution) -> Result<Option<Vec<Value>>>;

/// Spreadsheet cell-grid reader hook (`readers::rdx_read_sheet`).
pub type ReadSheetFn =
    fn(&Path, &SheetChoice, Option<CellRange>, usize, &AtomicBool) -> Result<CellGrid>;

/// Spreadsheet request predicate (`readers::rdx_sheet_request`).
pub type SheetRequestFn = fn(&str, &[Value]) -> bool;

/// Spreadsheet write error message (`readers::rdx_sheet_write_error`).
pub type SheetWriteErrorFn = fn() -> String;

/// Family value-equality hook for `value_equality::equal_arrays` (`&mut Engine`).
pub type FamEqualMutFn = fn(
    &mut Engine,
    &Array,
    &Array,
    fn(&mut Engine, &Array, &Array) -> Result<bool>,
) -> Result<Option<bool>>;

/// Family value-equality hook for `arrays_more::arx_equal` (`&Engine`, explicit depth).
pub type FamEqualRefFn = fn(
    &Engine,
    &Array,
    &Array,
    usize,
    fn(&Engine, &Array, &Array, usize) -> Result<bool>,
) -> Result<Option<bool>>;

/// `curve_fit::feval` hook used by `lang_extra.rs`.
pub type CurveFitFevalFn = fn(&mut Engine, &[Value], &mut Execution) -> Result<Option<Value>>;

/// Statement-tail side-effect hook (`image_display_query::refresh_display_ranges`).
pub type RefreshDisplayRangesFn = fn(&mut Engine, &mut Execution) -> Result<()>;

/// Indexed assignment hook for `Simulink.SimulationInput` (`blocksim_input::assign_sim_indexed`).
pub type AssignSimIndexedFn =
    fn(&mut Engine, &str, &[Expr], Value, bool, bool, &mut Execution) -> Result<bool>;

/// `clear(mw, ...)` hook for `Simulink.ModelWorkspace`.
pub type ModelWorkspaceClearFn = fn(&mut Engine, &Value, &[Expr], &mut Execution) -> Result<bool>;

/// `assignin`/`evalin` hook for `Simulink.ModelWorkspace`.
pub type ModelWorkspaceInWorkspaceFn =
    fn(&mut Engine, &[Value], bool, bool, &mut Execution) -> Result<Option<Value>>;

/// Static dispatch tables and family predicates provided by the facade crate.
pub struct FamilyHooks {
    pub prehooks_run_1: &'static [ChainEntry],
    pub claims_econ_run: &'static [ChainEntry],
    pub claims_fuzzy_run: ClaimRun,
    pub claims_mpc_nnet_run: &'static [ChainEntry],
    pub claims_run_1: ClaimRun,
    pub claims_run_2: ClaimRun,
    pub claims_run_3: ClaimRun,
    pub claims_run_4: ClaimRun,
    pub claims_run_5: ClaimRun,
    pub claims_run_6: ClaimRun,
    pub claims_run_7: ClaimRun,
    pub claims_run_8: ClaimRun,
    pub claims_run_9: ClaimRun,
    pub claims_run_10: ClaimRun,
    pub claims_run_11: ClaimRun,
    pub claims_run_12: ClaimRun,
    pub volume_display: VolumeDisplayFn,
    pub econ_vol_undefined_method: UndefinedMethodFn,
    pub families_run_1: &'static [FamilyEntry],
    pub families_run_2: &'static [FamilyEntry],
    pub families_run_3: &'static [FamilyEntry],
    pub families_run_4: &'static [FamilyEntry],
    pub families_run_5: &'static [FamilyEntry],
    pub families_run_6: &'static [FamilyEntry],
    pub families_args_run_1: &'static [FamilyArgsEntry],
    pub families_run_7: &'static [FamilyEntry],
    pub families_nd_run: &'static [FamilyEntry],
    pub families_run_8: &'static [FamilyEntry],
    pub families_run_9: &'static [FamilyEntry],
    pub families_run_10: &'static [FamilyEntry],
    pub families_run_11: &'static [FamilyEntry],
    pub families_run_12: &'static [FamilyEntry],
    pub families_args_run_2: &'static [FamilyArgsEntry],
    pub families_run_13: &'static [FamilyEntry],
    pub families_run_14: &'static [FamilyEntry],
    pub families_run_15: &'static [FamilyEntry],
    pub families_run_16: &'static [FamilyEntry],
    pub families_run_17: &'static [FamilyEntry],
    pub families_run_18: &'static [FamilyEntry],
    pub families_run_19: &'static [FamilyEntry],
    pub families_run_20: &'static [FamilyEntry],
    pub families_run_21: &'static [FamilyEntry],
    pub families_run_22: &'static [FamilyEntry],
    pub outputs_run_1: &'static [OutputsEntry],
    pub outputs_run_2: &'static [OutputsEntry],
    pub outputs_run_3: &'static [OutputsEntry],
    pub outputs_run_4: &'static [OutputsEntry],
    pub outputs_run_5: &'static [OutputsEntry],
    pub outputs_run_6: &'static [OutputsEntry],
    pub outputs_run_7: &'static [OutputsEntry],
    pub outputs_run_8: &'static [OutputsEntry],
    pub outputs_run_9: &'static [OutputsEntry],
    pub outputs_run_10: &'static [OutputsEntry],
    pub outputs_run_11: &'static [OutputsEntry],
    pub outputs_run_12: &'static [OutputsEntry],
    pub outputs_run_13: &'static [OutputsEntry],
    pub outputs_run_14: &'static [OutputsEntry],
    pub outputs_values_run_1: &'static [OutputsValuesEntry],
    pub outputs_io_shape: OutputsIoShapeFn,
    pub family_claims: ClaimsFn,
    pub exec_run_1: &'static [ExecStmtEntry],
    pub exec_run_2: &'static [ExecStmtEntry],
    pub exec_run_3: &'static [ExecStmtEntry],
    pub exec_run_4: &'static [ExecStmtEntry],
    pub exec_run_5: &'static [ExecStmtEntry],
    pub exec_run_6: &'static [ExecStmtEntry],
    pub exec_run_7: &'static [ExecStmtEntry],
    pub exec_run_8: &'static [ExecStmtEntry],
    pub exec_run_9: &'static [ExecStmtEntry],
    pub exec_run_10: &'static [ExecStmtEntry],
    pub exec_run_11: &'static [ExecStmtEntry],
    pub exec_run_12: &'static [ExecStmtEntry],
    pub exec_run_13: &'static [ExecStmtEntry],
    pub exec_run_14: &'static [ExecStmtEntry],
    pub eval_pre_obj_hooks: &'static [EvalExprEntry],
    pub eval_post_obj_hooks: &'static [EvalExprEntry],
    pub tiff_class_constants: EngineValueFn,
    pub eval_bare_hooks: &'static [EvalBareEntry],
    pub unary_hooks: &'static [UnaryEntry],
    pub transpose_hooks: &'static [TransposeEntry],
    pub index_hooks: &'static [IndexEntry],
    pub binary_hooks: &'static [BinaryEntry],
    pub concat_hooks: &'static [ConcatEntry],
    pub object_call_hooks_1: &'static [ObjectCallEntry],
    pub object_call_hooks_2: &'static [ObjectCallEntry],
    pub lti_class: ArrayClassFn,
    pub sysid_class: ArrayClassFn,
    pub sweep_tiff_objects: EngineVoidFn,
    pub fl2_eval_outputs: EvalOutputsCountFn,
    pub rdx_eval_outputs: EvalOutputsCountFn,
    pub obj_call_constructors: ObjectCallFn,
    pub obj_eval_hooks: &'static [EvalExprEntry],
    pub obj_stmt_setter: ObjStmtSetterFn,
    pub graphics_fam_c: GraphicsFamCHooks,
    pub figure_pointer_fam_c: FigurePointerFamCHooks,
    pub struct_fam: StructFamHooks,
    pub handle_builtin_hooks_1: &'static [HandleBuiltinEntry],
    pub handle_builtin_hooks_2: &'static [HandleBuiltinEntry],
    pub nd_fuzzy_mf: BareNameFn,
    pub nd_image_fam_c: BareNameFn,
    pub fam_tag_class: FamTagClassFn,
    pub fam_hidden_struct_field: BareNameFn,
    pub open_fam_app: OpenFamAppFn,
    pub rdx_read_sheet: ReadSheetFn,
    pub rdx_sheet_request: SheetRequestFn,
    pub rdx_sheet_write_error: SheetWriteErrorFn,
    pub fam_equal_mut: FamEqualMutFn,
    pub fam_equal_ref: FamEqualRefFn,
    pub lti_index: IndexFn,
    pub family_program_file: BareNameFn,
    pub curve_fit_methods: &'static [&'static str],
    pub curve_fit_feval: CurveFitFevalFn,
    pub refresh_display_ranges: RefreshDisplayRangesFn,
    pub init_ext_states: fn(&mut ExtStateMap),
    pub tiff_objects_bytes: fn(&Engine) -> usize,
    pub statsx_outputs: StatsOutputsFn,
    pub rdx_read_matrix_sheet: fn(&Engine, &str, &[Value]) -> Result<Value>,
    pub rdx_readcell: fn(&Engine, &[Value]) -> Result<Value>,
    pub rdx_write_sheet: fn(&mut Engine, &[Value]) -> Result<()>,
    pub rdx_writecell: fn(&Engine, &[Value]) -> Result<()>,
    pub is_sim_input_var: fn(&Engine, &str) -> bool,
    pub assign_sim_indexed: AssignSimIndexedFn,
    pub model_workspace_clear: ModelWorkspaceClearFn,
    pub model_workspace_run: &'static [ChainEntry],
    pub model_workspace_in_workspace: ModelWorkspaceInWorkspaceFn,
}

#[cfg(not(test))]
unsafe extern "Rust" {
    fn matrust_family_hooks() -> &'static FamilyHooks;
}

/// Returns the static [`FamilyHooks`] table exported by `src/family_registry.rs`.
#[cfg(not(test))]
#[inline]
pub(crate) fn hooks() -> &'static FamilyHooks {
    // SAFETY: `src/family_registry.rs` (facade) defines `matrust_family_hooks`
    // with the exact matching Rust signature and returns a `&'static FamilyHooks`.
    unsafe { matrust_family_hooks() }
}

/// Empty hook table used when running `matrust-engine`'s own unit tests without
/// linking the `matrust` facade crate.
#[cfg(test)]
#[inline]
pub(crate) fn hooks() -> &'static FamilyHooks {
    static ENGINE_TEST_HOOKS: FamilyHooks = test_stub::EMPTY_HOOKS;
    &ENGINE_TEST_HOOKS
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_stub {
    use super::*;
    use crate::engine::{
        builtin_claims, categorical_fns, comm, comm_wave, digital_filter, eig_more,
        filter_analysis, filter_extras, graphics_handles, graphics_ticks, iir, import_options,
        iter_solvers, linalg_more, linear_algebra2, nd, number_theory, plots_2d_more,
        plots_compose, quadrature, sci_more, set_operations, signal_spectral, signal_timedomain,
        sparse_fns, special_fns, spline_toolbox, sym, trig_more, ui_components, wavelet,
    };

    pub const EMPTY_CLAIM_RUN: ClaimRun = ClaimRun {
        mask: 0,
        entries: &[],
    };

    pub const fn entry(label: &'static str, call: FamilyFn) -> FamilyEntry {
        FamilyEntry { label, call }
    }

    pub const fn args_entry(label: &'static str, call: FamilyArgsFn) -> FamilyArgsEntry {
        FamilyArgsEntry { label, call }
    }

    pub const fn outputs_entry(label: &'static str, call: OutputsFn) -> OutputsEntry {
        OutputsEntry { label, call }
    }

    fn unavailable<T>() -> Result<T> {
        Err("family hook unavailable in matrust-engine unit tests".into())
    }

    pub fn engine_family_claims(name: &str) -> u128 {
        use builtin_claims::*;
        let mut bits = 0;
        if comm::handles(name) {
            bits |= COMM;
        }
        if comm_wave::handles(name) {
            bits |= COMM_WAVE;
        }
        if signal_spectral::handles(name) {
            bits |= SIGNAL_SPECTRAL;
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
        if wavelet::handles(name) {
            bits |= WAVELET;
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
        if graphics_ticks::is_tick_or_colororder(name) {
            bits |= GRAPHICS_TICKS_IS_TICK_OR_COLORORDER;
        }
        bits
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

    fn fam_nd(
        e: &mut Engine,
        name: &str,
        args: &[Value],
        _names: &[String],
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        nd::call(e, name, args, out)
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

    const FAMILIES_RUN_2: &[FamilyEntry] = &[
        entry("family:wavelet_method", fam_wavelet_method),
        entry("family:ui_components", fam_ui_components),
        entry("family:dialogs", fam_dialogs),
        entry("family:categorical_fns", fam_categorical_fns),
        entry("family:table_fns", fam_table_fns),
        entry("family:import_options", fam_import_options),
    ];
    const FAMILIES_RUN_6: &[FamilyEntry] = &[entry("family:datetime_fns", fam_datetime_fns)];
    const FAMILIES_ARGS_RUN_1: &[FamilyArgsEntry] = &[args_entry(
        "family:sparse_fns",
        crate::engine::fam_sparse_fns,
    )];
    const FAMILIES_RUN_7: &[FamilyEntry] = &[entry("family:string_class", fam_string_class)];
    const FAMILIES_ND_RUN: &[FamilyEntry] = &[entry("family:nd", fam_nd)];
    const FAMILIES_RUN_8: &[FamilyEntry] =
        &[entry("family:cplx_poly", crate::engine::fam_cplx_poly)];
    const FAMILIES_RUN_10: &[FamilyEntry] = &[entry("family:objects", fam_objects)];
    const FAMILIES_RUN_11: &[FamilyEntry] = &[
        entry("family:cplx_reduce", fam_cplx_reduce),
        entry("family:cell_ops", fam_cell_ops),
        entry("family:lang_extra", fam_lang_extra),
        entry("family:linalg_more", fam_linalg_more),
        entry("family:arrays_more", fam_arrays_more),
        entry("family:misc_more", fam_misc_more),
        entry("family:sci_more", fam_sci_more),
    ];
    const FAMILIES_RUN_12: &[FamilyEntry] = &[
        entry("family:lang_more", fam_lang_more),
        entry("family:host_io", fam_host_io),
    ];
    const FAMILIES_ARGS_RUN_2: &[FamilyArgsEntry] =
        &[args_entry("family:typed_functions", fam_typed_functions)];
    const FAMILIES_RUN_13: &[FamilyEntry] = &[entry("family:eig_more", fam_eig_more)];
    const FAMILIES_RUN_14: &[FamilyEntry] = &[
        entry("family:complex_math", fam_complex_math),
        entry("family:core_more", fam_core_more),
        entry("family:elementary", fam_elementary),
        entry("family:special_fns", fam_special_fns),
    ];
    const FAMILIES_RUN_15: &[FamilyEntry] = &[entry("family:poly_interp", fam_poly_interp)];
    const FAMILIES_RUN_16: &[FamilyEntry] = &[entry("family:set_operations", fam_set_operations)];
    const FAMILIES_RUN_17: &[FamilyEntry] = &[
        entry("family:handles", fam_handles),
        entry("family:shape_queries", fam_shape_queries),
        entry("family:logarithms", fam_logarithms),
        entry("family:trig_more", fam_trig_more),
        entry("family:env_files", fam_env_files),
        entry("family:file_io", fam_file_io),
        entry("family:strings2", fam_strings2),
        entry("family:lang_utils", fam_lang_utils),
    ];
    const FAMILIES_RUN_18: &[FamilyEntry] = &[
        entry("family:dates", fam_dates),
        entry("family:quadrature", fam_quadrature),
        entry("family:iter_solvers", fam_iter_solvers),
    ];
    const FAMILIES_RUN_19: &[FamilyEntry] = &[
        entry("family:graphics_handles", fam_graphics_handles),
        entry("family:container_values", fam_container_values),
        entry("family:structs", fam_structs),
        entry("family:errors", fam_errors),
    ];
    const FAMILIES_RUN_20: &[FamilyEntry] = &[
        entry("family:linear_algebra2", fam_linear_algebra2),
        entry("family:script_paths", fam_script_paths),
    ];
    const FAMILIES_RUN_21: &[FamilyEntry] = &[
        entry("family:matrix_build", fam_matrix_build),
        entry("family:complex_values", fam_complex_values),
        entry("family:logical_values", fam_logical_values),
    ];
    const FAMILIES_RUN_22: &[FamilyEntry] = &[entry("family:shape_arguments", fam_shape_arguments)];

    const OUTPUTS_RUN_1: &[OutputsEntry] = &[
        outputs_entry("sparse_fns", sparse_fns::eval_outputs_branch),
        outputs_entry("sym", sym::eval_outputs_branch),
    ];
    const OUTPUTS_RUN_2: &[OutputsEntry] = &[outputs_entry(
        "digital_filter",
        digital_filter::eval_outputs_branch,
    )];
    const OUTPUTS_RUN_4: &[OutputsEntry] = &[
        outputs_entry("graphics_handles", graphics_handles::eval_outputs_branch),
        outputs_entry("comm", comm::eval_outputs_branch),
        outputs_entry("comm_wave", comm_wave::eval_outputs_branch),
        outputs_entry("wavelet", wavelet::eval_outputs_branch),
    ];
    const OUTPUTS_RUN_5: &[OutputsEntry] = &[
        outputs_entry("plots_2d_more", plots_2d_more::eval_outputs_branch),
        outputs_entry("plots_compose", plots_compose::eval_outputs_branch),
        outputs_entry(
            "graphics_handles:2",
            graphics_handles::eval_outputs_branch_2,
        ),
    ];
    const OUTPUTS_RUN_6: &[OutputsEntry] =
        &[outputs_entry("eig_more", eig_more::eval_outputs_branch)];
    const OUTPUTS_RUN_7: &[OutputsEntry] = &[
        outputs_entry("linalg_more", linalg_more::eval_outputs_branch),
        outputs_entry("linear_algebra2", linear_algebra2::eval_outputs_branch),
        outputs_entry("quadrature", quadrature::eval_outputs_branch),
        outputs_entry("sci_more", sci_more::eval_outputs_branch),
        outputs_entry("iter_solvers", iter_solvers::eval_outputs_branch),
    ];
    const OUTPUTS_RUN_10: &[OutputsEntry] = &[outputs_entry(
        "signal_spectral",
        signal_spectral::eval_outputs_branch,
    )];
    const OUTPUTS_RUN_11: &[OutputsEntry] = &[
        outputs_entry("signal_timedomain", signal_timedomain::eval_outputs_branch),
        outputs_entry("iir", iir::eval_outputs_branch),
        outputs_entry("filter_analysis", filter_analysis::eval_outputs_branch),
        outputs_entry("filter_extras", filter_extras::eval_outputs_branch),
    ];
    const OUTPUTS_RUN_12: &[OutputsEntry] = &[
        outputs_entry("trig_more", trig_more::eval_outputs_branch),
        outputs_entry("spline_toolbox", spline_toolbox::eval_outputs_branch),
    ];
    const OUTPUTS_RUN_13: &[OutputsEntry] = &[
        outputs_entry("number_theory", number_theory::eval_outputs_branch),
        outputs_entry("special_fns", special_fns::eval_outputs_branch),
    ];
    const OUTPUTS_VALUES_RUN_1: &[OutputsValuesEntry] = &[OutputsValuesEntry {
        label: "cplx_poly",
        call: crate::engine::cplx_poly::eval_outputs_values,
    }];

    pub const EMPTY_HOOKS: FamilyHooks = FamilyHooks {
        prehooks_run_1: &[],
        claims_econ_run: &[],
        claims_fuzzy_run: EMPTY_CLAIM_RUN,
        claims_mpc_nnet_run: &[],
        claims_run_1: EMPTY_CLAIM_RUN,
        claims_run_2: EMPTY_CLAIM_RUN,
        claims_run_3: EMPTY_CLAIM_RUN,
        claims_run_4: EMPTY_CLAIM_RUN,
        claims_run_5: EMPTY_CLAIM_RUN,
        claims_run_6: EMPTY_CLAIM_RUN,
        claims_run_7: EMPTY_CLAIM_RUN,
        claims_run_8: EMPTY_CLAIM_RUN,
        claims_run_9: EMPTY_CLAIM_RUN,
        claims_run_10: EMPTY_CLAIM_RUN,
        claims_run_11: EMPTY_CLAIM_RUN,
        claims_run_12: EMPTY_CLAIM_RUN,
        volume_display: |_, _| None,
        econ_vol_undefined_method: |name| format!("Undefined method '{name}'."),
        families_run_1: &[],
        families_run_2: FAMILIES_RUN_2,
        families_run_3: &[],
        families_run_4: &[],
        families_run_5: &[],
        families_run_6: FAMILIES_RUN_6,
        families_args_run_1: FAMILIES_ARGS_RUN_1,
        families_run_7: FAMILIES_RUN_7,
        families_nd_run: FAMILIES_ND_RUN,
        families_run_8: FAMILIES_RUN_8,
        families_run_9: &[],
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
        outputs_run_3: &[],
        outputs_run_4: OUTPUTS_RUN_4,
        outputs_run_5: OUTPUTS_RUN_5,
        outputs_run_6: OUTPUTS_RUN_6,
        outputs_run_7: OUTPUTS_RUN_7,
        outputs_run_8: &[],
        outputs_run_9: &[],
        outputs_run_10: OUTPUTS_RUN_10,
        outputs_run_11: OUTPUTS_RUN_11,
        outputs_run_12: OUTPUTS_RUN_12,
        outputs_run_13: OUTPUTS_RUN_13,
        outputs_run_14: &[],
        outputs_values_run_1: OUTPUTS_VALUES_RUN_1,
        outputs_io_shape: |_| None,
        family_claims: engine_family_claims,
        exec_run_1: &[],
        exec_run_2: &[],
        exec_run_3: &[],
        exec_run_4: &[],
        exec_run_5: &[],
        exec_run_6: &[],
        exec_run_7: &[],
        exec_run_8: &[],
        exec_run_9: &[],
        exec_run_10: &[],
        exec_run_11: &[],
        exec_run_12: &[],
        exec_run_13: &[],
        exec_run_14: &[],
        eval_pre_obj_hooks: &[],
        eval_post_obj_hooks: &[],
        tiff_class_constants: |_| unavailable(),
        eval_bare_hooks: &[],
        unary_hooks: &[],
        transpose_hooks: &[],
        index_hooks: &[],
        binary_hooks: &[],
        concat_hooks: &[],
        object_call_hooks_1: &[],
        object_call_hooks_2: &[],
        lti_class: |_| None,
        sysid_class: |_| None,
        sweep_tiff_objects: |_| {},
        fl2_eval_outputs: |_, _, _, _| Ok(None),
        rdx_eval_outputs: |_, _, _, _| Ok(None),
        obj_call_constructors: |_, _, _, _| Ok(None),
        obj_eval_hooks: &[],
        obj_stmt_setter: |_, _, _, _, _, _, _| Ok(false),
        graphics_fam_c: GraphicsFamCHooks {
            roi_legacy_class_name_in: |_, _| None,
            roi_is_property: |_, _| false,
            roi_is_roi: |_| false,
            roi_call: |_, _, _, _, _| unavailable(),
            roi_get_property: |_, _, _| unavailable(),
            roi_set_properties: |_, _, _| unavailable(),
            slice_viewer_get: |_, _, _| unavailable(),
            orthoslice_viewer_get: |_, _, _| unavailable(),
            viewer_set: |_, _, _, _| unavailable(),
            retire_axes_viewer: |_, _| Ok(()),
            volume_get: |_, _, _, _| unavailable(),
            volume_set: |_, _, _, _| unavailable(),
            alphamap_call: |_, _, _| unavailable(),
            volume_surface_call: |_, _, _, _| unavailable(),
            image_decode: |_, _, _| unavailable(),
            image_encode: |_, _| unavailable(),
            ipt_imshow_border_tight: |_| false,
            ipt_imshow_initial_magnification: |_| None,
            fl2_run: |_, _, _, _, _| unavailable(),
        },
        figure_pointer_fam_c: FigurePointerFamCHooks {
            color_arity: |_, _, _, _| unavailable(),
            color_nums: |_, _| unavailable(),
            color_world_pixel: |_, _, x| x,
            color_pixels: |_, _, _| unavailable(),
            roipoly: |_, _, _| unavailable(),
            roi_legacy_apply_drag: |_, _, _, _| unavailable(),
            roi_update: |_, _, _| unavailable(),
            roi_fire_event: |_, _, _, _, _, _, _| unavailable(),
            roi_delete: |_, _, _| unavailable(),
        },
        struct_fam: StructFamHooks {
            display_pre: |_, _| Ok(None),
            roi_eval: |_, _, _| Ok(None),
            lti_field_value: |_, _, _| Ok(None),
            roi_legacy_is_method: |_| false,
            roi_is_method: |_| false,
            ctl_set: |_, _, _, _, _, _| Ok(None),
        },
        handle_builtin_hooks_1: &[],
        handle_builtin_hooks_2: &[],
        nd_fuzzy_mf: |_| false,
        nd_image_fam_c: |_| false,
        fam_tag_class: |_| None,
        fam_hidden_struct_field: |_| false,
        open_fam_app: |_, _, _, _, _| Ok(None),
        rdx_read_sheet: |_, _, _, _, _| unavailable(),
        rdx_sheet_request: |_, _| false,
        rdx_sheet_write_error: || "spreadsheet writing unavailable".into(),
        fam_equal_mut: |_, _, _, _| Ok(None),
        fam_equal_ref: |_, _, _, _, _| Ok(None),
        lti_index: |_, _, _, _| Ok(None),
        family_program_file: |_| false,
        curve_fit_methods: &[],
        curve_fit_feval: |_, _, _| Ok(None),
        refresh_display_ranges: |_, _| Ok(()),
        init_ext_states: |_| {},
        tiff_objects_bytes: |_| 0,
        statsx_outputs: |_, _, _, _| unavailable(),
        rdx_read_matrix_sheet: |_, _, _| unavailable(),
        rdx_readcell: |_, _| unavailable(),
        rdx_write_sheet: |_, _| unavailable(),
        rdx_writecell: |_, _| unavailable(),
        is_sim_input_var: |_, _| false,
        assign_sim_indexed: |_, _, _, _, _, _, _| Ok(false),
        model_workspace_clear: |_, _, _, _| Ok(false),
        model_workspace_run: &[],
        model_workspace_in_workspace: |_, _, _, _, _| Ok(None),
    };
}
