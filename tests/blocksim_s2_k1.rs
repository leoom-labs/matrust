//! Block simulation stage 2, piece k1: Logic and Bit Operations, through the
//! model API (new_system, add_block, set_param, add_line, sim). Behaviour
//! from the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/<block>.html); expected
//! values are worked out analytically in each comment (truth tables, two's
//! complement bit patterns as Octave's bitand/bitxor/bitshift give them).
use matrust::{Array, Engine};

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

/// Asserts that a MATLAB condition holds.
fn holds(e: &mut Engine, condition: &str) {
    run(e, &format!("ok__ = double(all({condition}));"));
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

/// Asserts that `sim('m')` fails with a message containing `part`.
fn fails(e: &mut Engine, part: &str) {
    let err = error(e, "a = sim('m');");
    assert!(err.contains(part), "expected '{part}' in: {err}");
}

const FIXED: &str = "set_param('m','Solver','FixedStepDiscrete','FixedStep','0.1','StopTime','0.2','SaveFormat','Array');";

/// Constants with `values` drive inputs 1.. of block `path` (dialog
/// settings `set`), whose output goes to Out1. Three samples (t = 0, 0.1,
/// 0.2).
fn model(e: &mut Engine, path: &str, set: &str, values: &[&str]) {
    let mut code = format!("new_system('m'); add_block('{path}','m/B'{set});");
    for (k, v) in values.iter().enumerate() {
        code += &format!(
            "add_block('simulink/Sources/Constant','m/C{k}','Value','{v}'); add_line('m','C{k}/1','B/{}');",
            k + 1
        );
    }
    code += "add_block('simulink/Sinks/Out1','m/Y'); add_line('m','B/1','Y/1');";
    code += FIXED;
    run(e, &code);
}

/// A Repeating Sequence Stair gives `values` (one per 0.1 s step) to block
/// `path`; Out1 logs one sample per value.
fn sequence(e: &mut Engine, path: &str, set: &str, values: &str) {
    let n = values.split_whitespace().count();
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Repeating Sequence Stair','m/S','OutValues','[{values}].''','tsamp','-1');
             add_block('{path}','m/B'{set});
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','S/1','B/1'); add_line('m','B/1','Y/1');
             set_param('m','Solver','FixedStepDiscrete','FixedStep','0.1','StopTime','{}','SaveFormat','Array');",
            (n - 1) as f64 * 0.1
        ),
    );
}

/// The logged output equals `rows` in every sample (3 samples).
fn every_sample(e: &mut Engine, rows: &str) {
    holds(e, &format!("isequal(a.yout, repmat({rows}, 3, 1))"));
}

const LOGIC: &str = "simulink/Logic and Bit Operations";

// ---- Relational Operator ----

// Relational Operator page: u1 op u2 element by element with scalar
// expansion, boolean output. [1 2 3] < 2 = [1 0 0]; [1 2 3] >= 2 = [0 1 1].
#[test]
fn relational_operator_compares_two_signals() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Relational Operator");
    model(&mut e, &path, ",'Operator','<'", &["[1 2 3]", "2"]);
    run(&mut e, "a = sim('m');");
    holds(&mut e, "islogical(a.yout)");
    every_sample(&mut e, "[1 0 0]");
    run(&mut e, "set_param('m/B','Operator','>='); a = sim('m');");
    every_sample(&mut e, "[0 1 1]");
    // The library default is '<=': [1 2 3] <= 2 = [1 1 0].
    run(&mut e, "set_param('m/B','Operator','<='); a = sim('m');");
    every_sample(&mut e, "[1 1 0]");
}

// Relational Operator page: isInf, isNaN and isFinite take one input.
// The engine stops a run on any Inf/NaN signal (stage 2 e1), so the input
// is finite: [-1e300 0 1] gives isInf [0 0 0], isNaN [0 0 0], isFinite
// [1 1 1].
#[test]
fn relational_operator_one_input_tests() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Relational Operator");
    for (op, want) in [
        ("isInf", "[0 0 0]"),
        ("isNaN", "[0 0 0]"),
        ("isFinite", "[1 1 1]"),
    ] {
        model(
            &mut e,
            &path,
            &format!(",'Operator','{op}'"),
            &["[-1e300 0 1]"],
        );
        run(&mut e, "a = sim('m');");
        every_sample(&mut e, want);
        run(&mut e, "close_system('m', 0);");
    }
}

// Edge: an operator the page does not list is refused by name.
#[test]
fn relational_operator_rejects_an_unknown_operator() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Relational Operator");
    model(&mut e, &path, ",'Operator','lt'", &["1", "2"]);
    fails(&mut e, "invalid setting 'lt' for parameter 'Operator'");
}

// Zero crossing (page: ZeroCross on): sin(t) > 0.5 changes at
// t = asin(0.5) = pi/6 = 0.523598775598299; a variable-step run with the
// crossing located ends a step there (to the solver's 1e-10 tolerance
// band), and the output is true right after it.
#[test]
fn relational_operator_zero_crossing_is_located() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Sine Wave','m/S');
             add_block('simulink/Sources/Constant','m/C','Value','0.5');
             add_block('{LOGIC}/Relational Operator','m/B','Operator','>');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','S/1','B/1'); add_line('m','C/1','B/2'); add_line('m','B/1','Y/1');
             set_param('m','Solver','ode45','StopTime','1','MaxStep','0.3','SaveFormat','Array');
             a = sim('m');"
        ),
    );
    holds(&mut e, "any(abs(a.tout - pi/6) < 1e-6)");
    holds(&mut e, "all(a.yout(a.tout > pi/6 + 1e-6) == 1)");
    holds(&mut e, "all(a.yout(a.tout < pi/6 - 1e-6) == 0)");
}

// ---- Logical Operator ----

// Logical Operator page: three inputs element by element (scalar 1
// expands). Operands per element: [1 1 1], [0 1 1], [1 0 1], [0 0 1] ->
// AND [1 0 0 0], XOR (odd count) [1 0 0 1], NOR [0 0 0 0], NAND [0 1 1 1].
#[test]
fn logical_operator_combines_inputs() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Logical Operator");
    model(
        &mut e,
        &path,
        ",'Inputs','3'",
        &["[1 0 1 0]", "[1 1 0 0]", "1"],
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "islogical(a.yout)");
    every_sample(&mut e, "[1 0 0 0]");
    for (op, want) in [
        ("XOR", "[1 0 0 1]"),
        ("NOR", "[0 0 0 0]"),
        ("NAND", "[0 1 1 1]"),
        ("OR", "[1 1 1 1]"),
    ] {
        run(
            &mut e,
            &format!("set_param('m/B','Operator','{op}'); a = sim('m');"),
        );
        every_sample(&mut e, want);
    }
}

// Logical Operator page: NOT has one input ([0 2] -> [1 0]); one input
// with another operator combines its elements: AND [1 0 1] = 0, OR = 1,
// NXOR (even count of true: 2) = 1.
#[test]
fn logical_operator_not_and_one_input_reduction() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Logical Operator");
    model(&mut e, &path, ",'Operator','NOT'", &["[0 2]"]);
    run(&mut e, "a = sim('m');");
    every_sample(&mut e, "[1 0]");
    run(&mut e, "close_system('m', 0);");
    model(&mut e, &path, ",'Inputs','1'", &["[1 0 1]"]);
    run(&mut e, "a = sim('m');");
    holds(&mut e, "isequal(a.yout, [0; 0; 0])");
    for (op, want) in [("OR", "1"), ("NXOR", "1"), ("XOR", "0")] {
        run(
            &mut e,
            &format!("set_param('m/B','Operator','{op}'); a = sim('m');"),
        );
        holds(&mut e, &format!("isequal(a.yout, repmat({want}, 3, 1))"));
    }
}

// Edge: zero input ports and an unknown operator are refused.
#[test]
fn logical_operator_rejects_bad_dialog_values() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Logical Operator");
    let err = error(
        &mut e,
        &format!("new_system('m'); add_block('{path}','m/B','Inputs','0');"),
    );
    assert!(err.contains("parameter 'Inputs'"), "{err}");
    run(&mut e, "close_system('m', 0);");
    model(&mut e, &path, ",'Operator','IMPLIES'", &["1", "0"]);
    fails(&mut e, "invalid setting 'IMPLIES' for parameter 'Operator'");
}

// ---- Compare To Constant ----

// Compare To Constant page: u relop const, boolean. Default '<=' 3.0:
// [1 3 5] -> [1 1 0]; '>=' 3 -> [0 1 1]; '~=' [1 3 5] (vector) -> 0s.
#[test]
fn compare_to_constant_values() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Compare To Constant");
    model(&mut e, &path, "", &["[1 3 5]"]);
    run(&mut e, "a = sim('m');");
    holds(&mut e, "islogical(a.yout)");
    every_sample(&mut e, "[1 1 0]");
    run(&mut e, "set_param('m/B','relop','>='); a = sim('m');");
    every_sample(&mut e, "[0 1 1]");
    run(
        &mut e,
        "set_param('m/B','relop','~=','const','[1 3 5]'); a = sim('m');",
    );
    every_sample(&mut e, "[0 0 0]");
}

// Edge: a NaN constant, an unknown operator and a constant whose size does
// not match the input are refused.
#[test]
fn compare_to_constant_rejects_bad_dialog_values() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Compare To Constant");
    model(&mut e, &path, ",'const','NaN'", &["1"]);
    fails(&mut e, "must not be NaN");
    run(&mut e, "set_param('m/B','const','3','relop','=<');");
    fails(&mut e, "invalid setting '=<' for parameter 'relop'");
    run(
        &mut e,
        "set_param('m/B','relop','<','const','[1 2]'); set_param('m/C0','Value','[1 2 3]');",
    );
    fails(&mut e, "do not match");
}

// ---- Compare To Zero ----

// Compare To Zero page: u relop 0. [-1 0 2] '<=' -> [1 1 0], '~=' ->
// [1 0 1], '>' -> [0 0 1].
#[test]
fn compare_to_zero_values() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Compare To Zero");
    model(&mut e, &path, "", &["[-1 0 2]"]);
    run(&mut e, "a = sim('m');");
    every_sample(&mut e, "[1 1 0]");
    for (op, want) in [("~=", "[1 0 1]"), (">", "[0 0 1]"), ("==", "[0 1 0]")] {
        run(
            &mut e,
            &format!("set_param('m/B','relop','{op}'); a = sim('m');"),
        );
        every_sample(&mut e, want);
    }
}

// Edge: 'Output data type' uint8 gives a uint8 signal (page lists boolean
// and uint8); an unknown operator is refused.
#[test]
fn compare_to_zero_output_type_and_bad_operator() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Compare To Zero");
    model(&mut e, &path, ",'OutDataTypeStr','uint8'", &["[-1 0 2]"]);
    run(&mut e, "a = sim('m');");
    holds(
        &mut e,
        "strcmp(class(a.yout), 'uint8') && isequal(a.yout, repmat(uint8([1 1 0]), 3, 1))",
    );
    run(&mut e, "set_param('m/B','relop','<>');");
    fails(&mut e, "invalid setting '<>' for parameter 'relop'");
}

// ---- Interval Test / Interval Test Dynamic ----

// Interval Test page: defaults [-0.5, 0.5], both ends closed. u = [-0.5 0
// 0.5 0.6] -> [1 1 1 0]; both ends open -> [0 1 0 0].
#[test]
fn interval_test_closed_and_open_ends() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Interval Test");
    model(&mut e, &path, "", &["[-0.5 0 0.5 0.6]"]);
    run(&mut e, "a = sim('m');");
    holds(&mut e, "islogical(a.yout)");
    every_sample(&mut e, "[1 1 1 0]");
    run(
        &mut e,
        "set_param('m/B','IntervalClosedLeft','off','IntervalClosedRight','off'); a = sim('m');",
    );
    every_sample(&mut e, "[0 1 0 0]");
}

// Interval Test Dynamic page: inputs up, u, lo. up = 2, u = [1 2 3],
// lo = 0 -> [1 1 0]; right end open -> [1 0 0].
#[test]
fn interval_test_dynamic_limits_from_inputs() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Interval Test Dynamic");
    model(&mut e, &path, "", &["2", "[1 2 3]", "0"]);
    run(&mut e, "a = sim('m');");
    every_sample(&mut e, "[1 1 0]");
    run(
        &mut e,
        "set_param('m/B','IntervalClosedRight','off'); a = sim('m');",
    );
    every_sample(&mut e, "[1 0 0]");
}

// Edge: a flag that is not on/off, and dynamic limits whose widths do not
// match the input, are refused.
#[test]
fn interval_test_rejects_bad_flags_and_widths() {
    let mut e = Engine::default();
    model(
        &mut e,
        &format!("{LOGIC}/Interval Test"),
        ",'IntervalClosedLeft','maybe'",
        &["0"],
    );
    fails(&mut e, "must be 'on' or 'off'");
    run(&mut e, "close_system('m', 0);");
    model(
        &mut e,
        &format!("{LOGIC}/Interval Test Dynamic"),
        "",
        &["[1 2]", "[1 2 3]", "0"],
    );
    fails(&mut e, "do not match");
}

// ---- Detect Change ----

// Detect Change page: true when u differs from its previous value (vinit
// before the first step). u = 0 0 1 1 2 2 0 -> 0 0 1 0 1 0 1.
#[test]
fn detect_change_marks_each_change() {
    let mut e = Engine::default();
    sequence(
        &mut e,
        &format!("{LOGIC}/Detect Change"),
        "",
        "0 0 1 1 2 2 0",
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "islogical(a.yout)");
    holds(&mut e, "isequal(a.yout, [0 0 1 0 1 0 1]')");
}

// Edge: vinit is the value before the first step (vinit 5, u = 0 0 1 ->
// 1 0 1); an infinite vinit is refused.
#[test]
fn detect_change_initial_condition() {
    let mut e = Engine::default();
    sequence(
        &mut e,
        &format!("{LOGIC}/Detect Change"),
        ",'vinit','5'",
        "0 0 1",
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "isequal(a.yout, [1 0 1]')");
    run(&mut e, "set_param('m/B','vinit','inf');");
    fails(&mut e, "parameter 'vinit' must be finite");
}

// ---- Detect Increase / Decrease ----

// Detect Increase / Decrease pages: u > (<) its previous value, vinit 0.0
// before the first step. u = 1 3 3 2 5 -> increase 1 1 0 0 1, decrease
// 0 0 0 1 0.
#[test]
fn detect_increase_decrease_values() {
    let mut e = Engine::default();
    sequence(&mut e, &format!("{LOGIC}/Detect Increase"), "", "1 3 3 2 5");
    run(&mut e, "a = sim('m');");
    holds(&mut e, "islogical(a.yout) && isequal(a.yout, [1 1 0 0 1]')");
    run(&mut e, "close_system('m', 0);");
    sequence(&mut e, &format!("{LOGIC}/Detect Decrease"), "", "1 3 3 2 5");
    run(&mut e, "a = sim('m');");
    holds(&mut e, "isequal(a.yout, [0 0 0 1 0]')");
}

// Edge: vinit 10 above the first value: increase 0 1 0 0 1, decrease
// 1 0 0 1 0; an empty vinit is refused.
#[test]
fn detect_increase_decrease_initial_condition() {
    let mut e = Engine::default();
    sequence(
        &mut e,
        &format!("{LOGIC}/Detect Increase"),
        ",'vinit','10'",
        "1 3 3 2 5",
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "isequal(a.yout, [0 1 0 0 1]')");
    run(&mut e, "close_system('m', 0);");
    sequence(
        &mut e,
        &format!("{LOGIC}/Detect Decrease"),
        ",'vinit','10'",
        "1 3 3 2 5",
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "isequal(a.yout, [1 0 0 1 0]')");
    run(&mut e, "set_param('m/B','vinit','[]');");
    fails(&mut e, "parameter 'vinit' must not be empty");
}

// ---- Detect Rise / Fall ----

// Detect Rise Positive / Rise Nonnegative / Fall Negative / Fall
// Nonpositive pages: true when the condition (u > 0, u >= 0, u < 0,
// u <= 0) holds now and did not at the previous step (vinit 0: not before
// the first). u = -1 0 2 2 -1 0 -3:
//   u > 0:  0 0 1 1 0 0 0 -> 0 0 1 0 0 0 0
//   u >= 0: 0 1 1 1 0 1 0 -> 0 1 0 0 0 1 0
//   u < 0:  1 0 0 0 1 0 1 -> 1 0 0 0 1 0 1
//   u <= 0: 1 1 0 0 1 1 1 -> 1 0 0 0 1 0 0
#[test]
fn detect_rise_fall_values() {
    let mut e = Engine::default();
    for (block, want) in [
        ("Detect Rise Positive", "[0 0 1 0 0 0 0]"),
        ("Detect Rise Nonnegative", "[0 1 0 0 0 1 0]"),
        ("Detect Fall Negative", "[1 0 0 0 1 0 1]"),
        ("Detect Fall Nonpositive", "[1 0 0 0 1 0 0]"),
    ] {
        sequence(&mut e, &format!("{LOGIC}/{block}"), "", "-1 0 2 2 -1 0 -3");
        run(&mut e, "a = sim('m');");
        holds(
            &mut e,
            &format!("islogical(a.yout) && isequal(a.yout, {want}')"),
        );
        run(&mut e, "close_system('m', 0);");
    }
}

// Edge: vinit is the condition before the first step. Rise Positive with
// u = 2 2 -1 3: vinit 0 -> 1 0 0 1, vinit 1 -> 0 0 0 1.
#[test]
fn detect_rise_positive_initial_condition() {
    let mut e = Engine::default();
    sequence(
        &mut e,
        &format!("{LOGIC}/Detect Rise Positive"),
        "",
        "2 2 -1 3",
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "isequal(a.yout, [1 0 0 1]')");
    run(&mut e, "set_param('m/B','vinit','1'); a = sim('m');");
    holds(&mut e, "isequal(a.yout, [0 0 0 1]')");
}

// ---- Combinatorial Logic ----

// Combinatorial Logic page: the input [u1 u2 u3] (u1 the most significant
// bit) selects row 1 + 4 u1 + 2 u2 + u3 of the truth table. The default
// table is a full adder ([carry sum]): [1 0 1] -> row 6 = [1 0];
// [1 1 1] -> row 8 = [1 1]; [0 1 0] -> row 3 = [0 1].
#[test]
fn combinatorial_logic_full_adder_table() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Combinatorial Logic");
    model(&mut e, &path, "", &["[1 0 1]"]);
    run(&mut e, "a = sim('m');");
    every_sample(&mut e, "[1 0]");
    for (u, want) in [
        ("[1 1 1]", "[1 1]"),
        ("[0 1 0]", "[0 1]"),
        ("[0 0 0]", "[0 0]"),
    ] {
        run(
            &mut e,
            &format!("set_param('m/C0','Value','{u}'); a = sim('m');"),
        );
        every_sample(&mut e, want);
    }
    // Nonzero counts as true: [2 0 -1] reads as [1 0 1].
    run(
        &mut e,
        "set_param('m/C0','Value','[2 0 -1]'); a = sim('m');",
    );
    every_sample(&mut e, "[1 0]");
}

// Edge: a table whose row count is not a power of two, and an input width
// that does not fit the table (8 rows need 3 elements), are refused.
#[test]
fn combinatorial_logic_rejects_bad_tables_and_widths() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Combinatorial Logic");
    model(&mut e, &path, ",'TruthTable','[0;1;1]'", &["1"]);
    fails(&mut e, "2^m rows");
    run(
        &mut e,
        "set_param('m/B','TruthTable','[0 0;0 1;0 1;1 0;0 1;1 0;1 0;1 1]'); set_param('m/C0','Value','[1 0]');",
    );
    fails(&mut e, "needs an input of 3 elements");
}

// ---- Bitwise Operator ----

// Bitwise Operator page: the default AND with bit mask bin2dec('11011001')
// = 217. uint8 170 = 10101010 AND 11011001 = 10001000 = 136 (Octave:
// bitand(uint8(170), 217) = 136); NAND = ~136 = 01110111 = 119; OR =
// 11111011 = 251; XOR = 01110011 = 115.
#[test]
fn bitwise_operator_with_mask() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Bitwise Operator");
    model(&mut e, &path, "", &["uint8(170)"]);
    run(&mut e, "a = sim('m');");
    holds(
        &mut e,
        "strcmp(class(a.yout), 'uint8') && all(a.yout == 136)",
    );
    for (op, want) in [("NAND", "119"), ("OR", "251"), ("XOR", "115"), ("NOR", "4")] {
        run(
            &mut e,
            &format!("set_param('m/B','logicop','{op}'); a = sim('m');"),
        );
        holds(&mut e, &format!("all(a.yout == {want})"));
    }
}

// Bitwise Operator page: without the mask, inputs combine bit by bit in
// two's complement: int8 -1 (11111111) XOR int8 1 = 11111110 = -2; NOT
// uint8 5 = 250; NOT int8 5 = -6.
#[test]
fn bitwise_operator_two_inputs_and_not() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Bitwise Operator");
    model(
        &mut e,
        &path,
        ",'logicop','XOR','UseBitMask','off','NumInputPorts','2'",
        &["int8(-1)", "int8(1)"],
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "strcmp(class(a.yout), 'int8') && all(a.yout == -2)");
    run(&mut e, "close_system('m', 0);");
    model(&mut e, &path, ",'logicop','NOT'", &["uint8(5)"]);
    run(&mut e, "a = sim('m');");
    holds(&mut e, "all(a.yout == 250)");
    run(&mut e, "set_param('m/C0','Value','int8(5)'); a = sim('m');");
    holds(&mut e, "strcmp(class(a.yout), 'int8') && all(a.yout == -6)");
}

// Edge: the page supports integer (and fixed-point) inputs only: a double
// input is refused, as are two different integer classes.
#[test]
fn bitwise_operator_rejects_double_and_mixed_inputs() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Bitwise Operator");
    model(&mut e, &path, "", &["170"]);
    fails(&mut e, "needs an integer input");
    run(&mut e, "close_system('m', 0);");
    model(
        &mut e,
        &path,
        ",'logicop','OR','UseBitMask','off','NumInputPorts','2'",
        &["int8(1)", "uint8(2)"],
    );
    fails(&mut e, "must have one data type");
}

// ---- Shift Arithmetic ----

// Shift Arithmetic page: default right shift by 8 bits; a right shift of
// a signed value is arithmetic (floor): int32 1000 >> 8 = 3, int16 -1001
// >> 3 = floor(-125.125) = -126 (Octave: bitshift on the two's complement
// pattern); a left shift drops the high bits: uint8 200 << 1 = 400 - 256
// = 144.
#[test]
fn shift_arithmetic_left_and_right() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Shift Arithmetic");
    model(&mut e, &path, "", &["int32(1000)"]);
    run(&mut e, "a = sim('m');");
    holds(&mut e, "strcmp(class(a.yout), 'int32') && all(a.yout == 3)");
    run(
        &mut e,
        "set_param('m/B','BitShiftNumber','3'); set_param('m/C0','Value','int16(-1001)'); a = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(a.yout), 'int16') && all(a.yout == -126)",
    );
    run(
        &mut e,
        "set_param('m/B','BitShiftDirection','Left','BitShiftNumber','1'); set_param('m/C0','Value','uint8(200)'); a = sim('m');",
    );
    holds(&mut e, "all(a.yout == 144)");
    // Bidirectional: -2 shifts right: int8 -8 -> -2.
    run(
        &mut e,
        "set_param('m/B','BitShiftDirection','Bidirectional','BitShiftNumber','-2'); set_param('m/C0','Value','int8(-8)'); a = sim('m');",
    );
    holds(&mut e, "all(a.yout == -2)");
}

// Shift Arithmetic page: the count from input 2 (int8 3 << 2 = 12); a
// double input is scaled by 2^n (5 << 2 = 20).
#[test]
fn shift_arithmetic_count_from_port_and_double_input() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Shift Arithmetic");
    model(
        &mut e,
        &path,
        ",'BitShiftNumberSource','Input port','BitShiftDirection','Left'",
        &["int8(3)", "2"],
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "strcmp(class(a.yout), 'int8') && all(a.yout == 12)");
    run(&mut e, "set_param('m/C0','Value','5'); a = sim('m');");
    holds(
        &mut e,
        "strcmp(class(a.yout), 'double') && all(a.yout == 20)",
    );
}

// Edge: a negative count with a fixed direction, and a binary-point shift
// (a fixed-point output type), are refused.
#[test]
fn shift_arithmetic_rejects_bad_counts() {
    let mut e = Engine::default();
    let path = format!("{LOGIC}/Shift Arithmetic");
    model(&mut e, &path, ",'BitShiftNumber','-1'", &["int8(4)"]);
    fails(&mut e, "whole number >= 0");
    run(
        &mut e,
        "set_param('m/B','BitShiftNumber','1','BinPtShiftNumber','2');",
    );
    fails(&mut e, "not supported yet");
}
