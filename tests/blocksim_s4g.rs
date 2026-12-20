//! Block simulation stage 4, piece `s4g`: `Enumerated Constant` (Sources)
//! block and integer-backed `classdef` enumerations (`Simulink.IntEnumType`
//! and `int8`..`uint32` superclasses).
//!
//! Behaviour follows the public Simulink reference pages:
//! - https://www.mathworks.com/help/simulink/slref/enumeratedconstant.html
//! - https://www.mathworks.com/help/simulink/slref/simulink.intenumtype.html
//!
//! Expected values are exact integer member definitions, closed-form branch
//! selections (`10` vs `20`), and exact scaling (`2 * 3.5 = 7.0`).
use matrust::{Array, Engine};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const TRAFFIC_LIGHT: &str = "classdef TrafficLight < Simulink.IntEnumType
  enumeration
    Red (0)
    Yellow (1)
    Green (2)
  end
end
";

const OP_MODE: &str = "classdef OpMode < int8
  enumeration
    Idle (-1)
    Ready (0)
    Run (2)
  end
end
";

const OTHER_ENUM: &str = "classdef OtherEnum < Simulink.IntEnumType
  enumeration
    A (10)
    B (20)
  end
end
";

const CUSTOM_DEFAULT: &str = "classdef CustomDefault < Simulink.IntEnumType
  enumeration
    Off (0)
    On (1)
  end
  methods (Static)
    function d = getDefaultValue()
      d = CustomDefault.On;
    end
  end
end
";

const BAD_RANGE: &str = "classdef BadRange < int8
  enumeration
    TooBig (200)
  end
end
";

fn setup(files: &[(&str, &str)]) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let mut e = Engine::default();
    e.set_function_directory(dir.path()).unwrap();
    e.set_file_directory(dir.path()).unwrap();
    (dir, e)
}

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("{code}: {err}");
    }
}

fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}

fn holds(e: &mut Engine, condition: &str) {
    run(e, &format!("ok__ = double(all({condition}));"));
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn quoted(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

fn assert_opc_valid(path: &Path) {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tool/slx-opc-check.py");
    assert!(
        script.is_file(),
        "missing validator at {}",
        script.display()
    );
    let python = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(python)
        .arg(&script)
        .arg(path)
        .output()
        .unwrap_or_else(|e| panic!("failed to invoke {python} {}: {e}", script.display()));
    assert!(
        out.status.success(),
        "slx-opc-check failed on {}:\nstdout:\n{}\nstderr:\n{}",
        path.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

// Reference: public Simulink.IntEnumType doc page.
// TrafficLight < Simulink.IntEnumType has int32 underlying values Red=0,
// Yellow=1, Green=2, default value Red (first member unless overridden).
#[test]
fn blocksim_s4g_int_enum_type_classdef_basics() {
    let (_dir, mut e) = setup(&[
        ("TrafficLight.m", TRAFFIC_LIGHT),
        ("CustomDefault.m", CUSTOM_DEFAULT),
        ("BadRange.m", BAD_RANGE),
    ]);
    holds(
        &mut e,
        "strcmp(class(TrafficLight.Green), 'TrafficLight') && isa(TrafficLight.Green, 'Simulink.IntEnumType') && isa(TrafficLight.Green, 'int32')",
    );
    holds(
        &mut e,
        "strcmp(class(int32(TrafficLight.Green)), 'int32') && int32(TrafficLight.Green) == 2",
    );
    holds(
        &mut e,
        "strcmp(class(double(TrafficLight.Yellow)), 'double') && double(TrafficLight.Yellow) == 1",
    );
    holds(
        &mut e,
        "TrafficLight.getDefaultValue() == TrafficLight.Red && CustomDefault.getDefaultValue() == CustomDefault.On",
    );
    holds(
        &mut e,
        "TrafficLight.Green == TrafficLight.Green && TrafficLight.Green ~= TrafficLight.Red",
    );
    holds(
        &mut e,
        "TrafficLight.Green == 2 && 2 == TrafficLight.Green && TrafficLight.Green == 'Green' && TrafficLight.Red < TrafficLight.Green && TrafficLight.Green > 1",
    );
    run(&mut e, "[m, names] = enumeration('TrafficLight');");
    holds(
        &mut e,
        "numel(m) == 3 && m{1} == TrafficLight.Red && m{2} == TrafficLight.Yellow && m{3} == TrafficLight.Green",
    );
    holds(
        &mut e,
        "strcmp(names{1}, 'Red') && strcmp(names{2}, 'Yellow') && strcmp(names{3}, 'Green')",
    );
    let listing = e
        .execute("enumeration('TrafficLight')")
        .unwrap()
        .output
        .join("\n");
    assert!(
        listing.contains("Red") && listing.contains("Yellow") && listing.contains("Green"),
        "{listing}"
    );
    // Out-of-range int8 member literal is rejected cleanly.
    let err = error(&mut e, "BadRange.TooBig");
    assert!(err.contains("int8") || err.contains("TooBig"), "{err}");
}

// Reference: public Enumerated Constant doc page.
// Scalar Enumerated Constant outputs int32(2) at every time step for
// TrafficLight.Green (both constant SampleTime='inf' and explicit discrete).
#[test]
fn blocksim_s4g_enumerated_constant_scalar_into_outport() {
    let (_dir, mut e) = setup(&[("TrafficLight.m", TRAFFIC_LIGHT)]);
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Enumerated Constant', 'm/EC', ...
             'OutDataTypeStr', 'Enum: TrafficLight', 'Value', 'TrafficLight.Green');
         add_block('simulink/Sinks/Out1', 'm/Y');
         add_line('m', 'EC/1', 'Y/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.1', 'StopTime', '0.3', 'SaveFormat', 'Array');
         out = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(out.yout), 'int32') && numel(out.yout) == 4 && all(out.yout == int32(2))",
    );

    // Explicit discrete sample time also works.
    run(
        &mut e,
        "set_param('m/EC', 'SampleTime', '0.1', 'Value', 'TrafficLight.Yellow');
         out2 = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(out2.yout), 'int32') && all(out2.yout == int32(1))",
    );
}

// Reference: Enumerated Constant feeding Relational Operator (==) -> Switch.
// Equal pair (Green == Green -> 1) selects top branch (10); unequal pair
// (Green == Red -> 0) selects bottom branch (20).
#[test]
fn blocksim_s4g_enumerated_constant_drives_relational_and_switch() {
    let (_dir, mut e) = setup(&[("TrafficLight.m", TRAFFIC_LIGHT)]);
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Enumerated Constant', 'm/A', ...
             'OutDataTypeStr', 'Enum: TrafficLight', 'Value', 'TrafficLight.Green');
         add_block('simulink/Sources/Enumerated Constant', 'm/B', ...
             'OutDataTypeStr', 'Enum: TrafficLight', 'Value', 'TrafficLight.Green');
         add_block('simulink/Logic and Bit Operations/Relational Operator', 'm/Eq', 'Operator', '==');
         add_block('simulink/Sources/Constant', 'm/T', 'Value', '10');
         add_block('simulink/Sources/Constant', 'm/F', 'Value', '20');
         add_block('simulink/Signal Routing/Switch', 'm/Sw', 'Criteria', 'u2 ~= 0');
         add_block('simulink/Sinks/Out1', 'm/Y');
         add_line('m', 'A/1', 'Eq/1');
         add_line('m', 'B/1', 'Eq/2');
         add_line('m', 'T/1', 'Sw/1');
         add_line('m', 'Eq/1', 'Sw/2');
         add_line('m', 'F/1', 'Sw/3');
         add_line('m', 'Sw/1', 'Y/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.1', 'StopTime', '0.2', 'SaveFormat', 'Array');
         out_eq = sim('m');",
    );
    holds(&mut e, "all(out_eq.yout == 10)");

    run(
        &mut e,
        "set_param('m/B', 'Value', 'TrafficLight.Red');
         out_ne = sim('m');",
    );
    holds(&mut e, "all(out_ne.yout == 20)");
}

// Reference: integer-subclass enumeration (`classdef OpMode < int8`) and
// vector concatenation `[OpMode.Idle, OpMode.Run]` -> 2-element int8 vector
// with exact underlying values [-1, 2].
#[test]
fn blocksim_s4g_enumerated_constant_vector_and_int8_subclass() {
    let (_dir, mut e) = setup(&[("OpMode.m", OP_MODE)]);
    holds(
        &mut e,
        "strcmp(class(int8(OpMode.Idle)), 'int8') && int8(OpMode.Idle) == int8(-1)",
    );
    holds(
        &mut e,
        "isequal(int8([OpMode.Idle, OpMode.Run]), int8([-1, 2])) && all([OpMode.Idle, OpMode.Run] == [-1, 2])",
    );
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Enumerated Constant', 'm/EC', ...
             'OutDataTypeStr', 'Enum: OpMode', 'Value', '[OpMode.Idle, OpMode.Run]');
         add_block('simulink/Sinks/Out1', 'm/Y');
         add_line('m', 'EC/1', 'Y/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.1', 'StopTime', '0.2', 'SaveFormat', 'Array');
         out = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(out.yout), 'int8') && isequal(size(out.yout), [3, 2])",
    );
    holds(
        &mut e,
        "all(out.yout(:, 1) == int8(-1)) && all(out.yout(:, 2) == int8(2))",
    );
}

// Reference: Enumerated Constant Value referencing a workspace variable or
// Simulink.Parameter wrapping an enumeration member evaluates to its
// underlying integer (TrafficLight.Yellow -> int32(1)).
#[test]
fn blocksim_s4g_enumerated_constant_workspace_var_and_simulink_parameter() {
    let (_dir, mut e) = setup(&[("TrafficLight.m", TRAFFIC_LIGHT)]);
    run(
        &mut e,
        "sig_var = TrafficLight.Yellow;
         p_var = Simulink.Parameter(TrafficLight.Yellow);
         new_system('m');
         add_block('simulink/Sources/Enumerated Constant', 'm/EC', ...
             'OutDataTypeStr', 'Enum: TrafficLight', 'Value', 'sig_var');
         add_block('simulink/Sinks/Out1', 'm/Y');
         add_line('m', 'EC/1', 'Y/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.1', 'StopTime', '0.2', 'SaveFormat', 'Array');
         out_var = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(out_var.yout), 'int32') && all(out_var.yout == int32(1))",
    );

    run(
        &mut e,
        "set_param('m/EC', 'Value', 'p_var');
         out_param_var = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(out_param_var.yout), 'int32') && all(out_param_var.yout == int32(1))",
    );

    run(
        &mut e,
        "set_param('m/EC', 'Value', 'Simulink.Parameter(TrafficLight.Yellow)');
         out_param_inline = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(out_param_inline.yout), 'int32') && all(out_param_inline.yout == int32(1))",
    );
}

// Reference: public Enumerated Constant doc rule: Value must be an enumerated
// value of the class declared by OutDataTypeStr; raw numeric literals ('2')
// and members of a different enum class ('OtherEnum.A') are both rejected.
#[test]
fn blocksim_s4g_rejects_raw_numeric_literal_and_wrong_enum_class() {
    let (_dir, mut e) = setup(&[
        ("TrafficLight.m", TRAFFIC_LIGHT),
        ("OtherEnum.m", OTHER_ENUM),
    ]);
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Enumerated Constant', 'm/EC', ...
             'OutDataTypeStr', 'Enum: TrafficLight', 'Value', '2');
         add_block('simulink/Sinks/Out1', 'm/Y');
         add_line('m', 'EC/1', 'Y/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.1', 'StopTime', '0.1');",
    );
    let err_num = error(&mut e, "sim('m')");
    assert!(
        err_num.contains("m/EC")
            && err_num.contains("Enum: TrafficLight")
            && err_num.contains("double"),
        "{err_num}"
    );

    run(&mut e, "set_param('m/EC', 'Value', 'OtherEnum.A');");
    let err_wrong = error(&mut e, "sim('m')");
    assert!(
        err_wrong.contains("m/EC")
            && err_wrong.contains("OtherEnum")
            && err_wrong.contains("Enum: TrafficLight"),
        "{err_wrong}"
    );
}

// Reference: invalid OutDataTypeStr ('int32', 'Enum: NoSuchEnum', unconfigured
// 'Enum: Simulink.IntEnumType') and unknown member ('TrafficLight.Purple')
// produce explicit errors.
#[test]
fn blocksim_s4g_rejects_bad_out_data_type_and_unknown_member() {
    let (_dir, mut e) = setup(&[("TrafficLight.m", TRAFFIC_LIGHT)]);
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Enumerated Constant', 'm/EC', ...
             'OutDataTypeStr', 'int32', 'Value', 'TrafficLight.Red');
         add_block('simulink/Sinks/Out1', 'm/Y');
         add_line('m', 'EC/1', 'Y/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.1', 'StopTime', '0.1');",
    );
    let err_dt = error(&mut e, "sim('m')");
    assert!(
        err_dt.contains("m/EC") && err_dt.contains("Enum:"),
        "{err_dt}"
    );

    run(
        &mut e,
        "set_param('m/EC', 'OutDataTypeStr', 'Enum: NoSuchEnum');",
    );
    let err_missing = error(&mut e, "sim('m')");
    assert!(
        err_missing.contains("NoSuchEnum") && err_missing.contains("m/EC"),
        "{err_missing}"
    );

    run(
        &mut e,
        "set_param('m/EC', 'OutDataTypeStr', 'Enum: TrafficLight', 'Value', 'TrafficLight.Purple');",
    );
    let err_member = error(&mut e, "sim('m')");
    assert!(
        err_member.contains("Purple") && err_member.contains("m/EC"),
        "{err_member}"
    );
}

// Reference: SLX roundtrip for Enumerated Constant -> Data Type Conversion
// (double) -> Gain (3.5) -> Outport. Green (2) * 3.5 = 7.0 before and after
// save_system (.slx) -> tool/slx-opc-check.py -> close_system -> load_system.
#[test]
fn blocksim_s4g_slx_roundtrip_enumerated_constant() {
    let (dir, mut e) = setup(&[("TrafficLight.m", TRAFFIC_LIGHT)]);
    let slx_path = dir.path().join("enum_rt.slx");
    let slx_q = quoted(&slx_path);
    run(
        &mut e,
        &format!(
            "new_system('enum_rt');
             add_block('simulink/Sources/Enumerated Constant', 'enum_rt/EC', ...
                 'OutDataTypeStr', 'Enum: TrafficLight', 'Value', 'TrafficLight.Green');
             add_block('simulink/Signal Attributes/Data Type Conversion', 'enum_rt/Cast', ...
                 'OutDataTypeStr', 'double');
             add_block('simulink/Math Operations/Gain', 'enum_rt/G', 'Gain', '3.5');
             add_block('simulink/Sinks/Out1', 'enum_rt/Y');
             add_line('enum_rt', 'EC/1', 'Cast/1');
             add_line('enum_rt', 'Cast/1', 'G/1');
             add_line('enum_rt', 'G/1', 'Y/1');
             set_param('enum_rt', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.1', 'StopTime', '0.3', 'SaveFormat', 'Array');
             out1 = sim('enum_rt');
             save_system('enum_rt', '{slx_q}');
             close_system('enum_rt', 0);"
        ),
    );
    holds(
        &mut e,
        "strcmp(class(out1.yout), 'double') && max(abs(out1.yout - 7.0)) <= 1e-12",
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{slx_q}');
             dt = get_param('enum_rt/EC', 'OutDataTypeStr');
             val = get_param('enum_rt/EC', 'Value');
             out2 = sim('enum_rt');"
        ),
    );
    holds(
        &mut e,
        "strcmp(dt, 'Enum: TrafficLight') && strcmp(val, 'TrafficLight.Green')",
    );
    holds(
        &mut e,
        "strcmp(class(out2.yout), 'double') && isequal(out1.yout, out2.yout) && max(abs(out2.yout - 7.0)) <= 1e-12",
    );
}
