//! Block simulation stage 2, piece q1: Sum/Product of Elements 'Specified
//! dimension', Reshape 'Derive from reference input', Signal Specification
//! data type / range / SignalType, Sine Wave 'Sample based' and Discrete
//! Filter, through new_system / add_block / set_param / add_line / sim.
//! Behaviour from the public block reference pages; each test names the
//! source of its expected values.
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

fn holds(e: &mut Engine, condition: &str) {
    run(
        e,
        &format!("c__ = {condition}; ok__ = double(all(c__(:)));"),
    );
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{text}' does not contain '{part}'");
}

/// Constants (2-D values) -> `m/B` -> To Workspace `y` (Array), fixed step
/// 0.1 to t = 0.2.
fn model(e: &mut Engine, path: &str, args: &str, values: &[&str]) {
    let mut code = format!("bdclose('all'); new_system('m'); add_block('{path}','m/B'{args});");
    for (k, v) in values.iter().enumerate() {
        code += &format!(
            "add_block('simulink/Sources/Constant','m/C{k}','Value','{v}','VectorParams1D','off'); add_line('m','C{k}/1','B/{}');",
            k + 1
        );
    }
    code += "add_block('simulink/Sinks/To Workspace','m/Y','VariableName','y','SaveFormat','Array'); add_line('m','B/1','Y/1');";
    code +=
        "set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.1','StopTime','0.2');";
    run(e, &code);
}

/// The first sample of `y` (matrix signals log as r-by-c-by-T).
fn first(e: &mut Engine, expected: &str) {
    run(
        e,
        &format!(
            "a = sim('m'); v__ = double(a.y); if ndims(v__) == 3, v__ = v__(:,:,1); else, v__ = v__(1,:); end; ref__ = {expected};"
        ),
    );
    holds(
        e,
        "isequal(size(v__), size(ref__)) && all(abs(v__(:) - ref__(:)) <= 1e-12)",
    );
}

fn sim_error(e: &mut Engine) -> String {
    error(e, "a = sim('m');")
}

// Sum of Elements page: 'Specified dimension' 1 sums down each column
// (analytic: sum([1 2;3 4],1) = [4 6]).
#[test]
fn sum_of_elements_specified_dimension_sums_columns() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Sum of Elements",
        ",'CollapseMode','Specified dimension','CollapseDim','1'",
        &["[1 2;3 4]"],
    );
    first(&mut e, "[4 6]");
}

#[test]
fn sum_of_elements_bad_collapse_dim_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Sum of Elements",
        ",'CollapseMode','Specified dimension','CollapseDim','3'",
        &["[1 2;3 4]"],
    );
    contains(&sim_error(&mut e), "'CollapseDim' must be 1 or 2");
}

// Product of Elements page: dimension 2 multiplies along each row
// (analytic: prod([1 2;3 4],2) = [2;12]).
#[test]
fn product_of_elements_specified_dimension_multiplies_rows() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Product of Elements",
        ",'CollapseMode','Specified dimension','CollapseDim','2'",
        &["[1 2;3 4]"],
    );
    first(&mut e, "[2;12]");
}

#[test]
fn product_of_elements_bad_collapse_dim_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Product of Elements",
        ",'CollapseMode','Specified dimension','CollapseDim','0'",
        &["[1 2;3 4]"],
    );
    contains(&sim_error(&mut e), "'CollapseDim' must be 1 or 2");
}

// Reshape page: the output takes the reference input's dimensions,
// column-major (analytic: reshape(1:6,2,3)).
#[test]
fn reshape_derive_from_reference_input_takes_its_dimensions() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Reshape",
        ",'OutputDimensionality','Derive from reference input'",
        &["[1 2 3 4 5 6]", "zeros(2,3)"],
    );
    first(&mut e, "[1 3 5;2 4 6]");
}

#[test]
fn reshape_derive_from_reference_input_count_mismatch_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Math Operations/Reshape",
        ",'OutputDimensionality','Derive from reference input'",
        &["[1 2 3 4 5 6]", "zeros(2,2)"],
    );
    contains(&sim_error(&mut e), "cannot give an input of 6 elements");
}

// Signal Specification page: a matching double inside [OutMin, OutMax]
// passes through unchanged (analytic).
#[test]
fn signal_specification_checks_type_and_range() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Signal Attributes/Signal Specification",
        ",'OutDataTypeStr','double','OutMin','0','OutMax','10','SignalType','real'",
        &["5"],
    );
    first(&mut e, "5");
}

#[test]
fn signal_specification_type_range_and_complex_errors() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Signal Attributes/Signal Specification",
        ",'OutDataTypeStr','int8'",
        &["5"],
    );
    contains(
        &sim_error(&mut e),
        "does not match the specified data type 'int8'",
    );
    // Range checking defaults to 'none' in the reference: out of range passes.
    model(
        &mut e,
        "simulink/Signal Attributes/Signal Specification",
        ",'OutMax','4'",
        &["5"],
    );
    first(&mut e, "5");
    model(
        &mut e,
        "simulink/Signal Attributes/Signal Specification",
        ",'SignalType','complex'",
        &["5"],
    );
    contains(
        &sim_error(&mut e),
        "SignalType 'complex' is not supported yet",
    );
}

// Sine Wave page, sample based: y = A sin(2 pi (k + o) / p) + b; A = 2,
// p = 4, o = 1, b = 1 gives 3, 1, -1 at k = 0, 1, 2 (analytic).
#[test]
fn sine_wave_sample_based_follows_the_sample_formula() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m'); add_block('simulink/Sources/Sine Wave','m/B','SineType','Sample based','Amplitude','2','Bias','1','Samples','4','Offset','1','SampleTime','0.1'); add_block('simulink/Sinks/To Workspace','m/Y','VariableName','y','SaveFormat','Array'); add_line('m','B/1','Y/1'); set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.1','StopTime','0.2'); a = sim('m');",
    );
    holds(
        &mut e,
        "isequal(size(a.y), [3 1]) && all(abs(a.y(:) - [3;1;-1]) <= 1e-12)",
    );
}

#[test]
fn sine_wave_sample_based_needs_discrete_sample_time_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Sources/Sine Wave",
        ",'SineType','Sample based','SampleTime','0'",
        &[],
    );
    contains(&sim_error(&mut e), "positive discrete 'SampleTime'");
}

// Discrete Filter page, coefficients in z^-1; expected values from
// scipy.signal.lfilter([1, 0.5], [1, -0.3], [1, 1, 1]) = [1, 1.8, 2.04].
#[test]
fn discrete_filter_matches_lfilter() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Discrete/Discrete Filter",
        ",'Numerator','[1 0.5]','Denominator','[1 -0.3]','SampleTime','0.1'",
        &["1"],
    );
    run(&mut e, "a = sim('m');");
    holds(&mut e, "all(abs(a.y(:) - [1;1.8;2.04]) <= 1e-12)");
}

#[test]
fn discrete_filter_zero_leading_denominator_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        "simulink/Discrete/Discrete Filter",
        ",'Denominator','[0 1]'",
        &["1"],
    );
    contains(&sim_error(&mut e), "nonzero first coefficient");
}
