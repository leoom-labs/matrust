//! Block simulation stage 2, piece m2: the vector Math Operations blocks
//! (Dot Product, Product of Elements, Sum of Elements, Matrix / Vector
//! Concatenate, Reshape, Permute Dimensions, Find Nonzero Elements, Complex
//! to Real-Imag / Real-Imag to Complex, Complex to Magnitude-Angle /
//! Magnitude-Angle to Complex) through new_system / add_block / set_param /
//! add_line / sim. Behaviour follows the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/<block>.html); each test
//! names the source of its expected values.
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

/// Constant(s) -> block `m/B` (from `path`, with extra add_block arguments)
/// -> one To Workspace `y<k>` (Array) per output, fixed step 0.1 to t = 0.2.
/// `one_d` is the Constants' "Interpret vector parameters as 1-D" setting.
fn model(e: &mut Engine, path: &str, args: &str, values: &[&str], outputs: usize, one_d: bool) {
    let mut code = format!("bdclose('all'); new_system('m'); add_block('{path}','m/B'{args});");
    let flag = if one_d { "on" } else { "off" };
    for (k, v) in values.iter().enumerate() {
        code += &format!(
            "add_block('simulink/Sources/Constant','m/C{k}','Value','{v}','VectorParams1D','{flag}'); add_line('m','C{k}/1','B/{}');",
            k + 1
        );
    }
    for k in 1..=outputs {
        code += &format!(
            "add_block('simulink/Sinks/To Workspace','m/Y{k}','VariableName','y{k}','SaveFormat','Array'); add_line('m','B/{k}','Y{k}/1');"
        );
    }
    code +=
        "set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.1','StopTime','0.2');";
    run(e, &code);
}

/// Runs the model; the first sample of `y<k>` (a row for a 1-D signal, the
/// matrix for a matrix signal) equals `expected` in size and value.
fn first(e: &mut Engine, checks: &[(usize, &str)]) {
    run(e, "a = sim('m');");
    for (k, expected) in checks {
        run(
            e,
            &format!(
                "v__ = double(a.y{k}); if ndims(v__) == 3 || size(v__, 1) ~= 3, v__ = v__(:,:,1); else, v__ = v__(1,:); end; ref__ = {expected};"
            ),
        );
        holds(
            e,
            "isequal(size(v__), size(ref__)) && all(abs(v__(:) - ref__(:)) <= 1e-14 * max(1, abs(ref__(:))))",
        );
    }
}

/// The error text of a run.
fn sim_error(e: &mut Engine) -> String {
    error(e, "sim('m');")
}

const DOT: &str = "simulink/Math Operations/Dot Product";

// Dot Product page: y = sum(conj(u1).*u2). NumPy np.dot([1,2,3],[4,-5,6]) =
// 12; for matrices MATLAB sum works down the columns:
// sum([1 2;3 4].*[5 6;7 8]) = [26 44]; a scalar expands (2*(1+2+3) = 12).
#[test]
fn dot_product_of_vectors_and_matrices() {
    let mut e = Engine::default();
    model(&mut e, DOT, "", &["[1 2 3]", "[4 -5 6]"], 1, true);
    first(&mut e, &[(1, "12")]);
    model(&mut e, DOT, "", &["[1 2;3 4]", "[5 6;7 8]"], 1, true);
    first(&mut e, &[(1, "[26 44]")]);
    model(&mut e, DOT, "", &["2", "[1 2 3]"], 1, true);
    first(&mut e, &[(1, "12")]);
}

// Dot Product page: the inputs must have the same size; a width mismatch
// names both widths.
#[test]
fn dot_product_mismatched_widths_error() {
    let mut e = Engine::default();
    model(&mut e, DOT, "", &["[1 2 3]", "[1 2]"], 1, true);
    let err = sim_error(&mut e);
    contains(&err, "the Dot Product inputs must have the same dimensions");
    contains(&err, "input 1 is [3], input 2 is [2]");
}

const PRODUCT_OF_ELEMENTS: &str = "simulink/Math Operations/Product of Elements";

// Product of Elements page (Product block, one input '*'): u1*u2*...*uN;
// '/' gives ((1/u1)/u2)/.../uN. Analytic: 2*3*4 = 24, 1*3*2*4 = 24,
// 1/2/4 = 0.125.
#[test]
fn product_of_elements_multiplies_the_elements() {
    let mut e = Engine::default();
    model(&mut e, PRODUCT_OF_ELEMENTS, "", &["[2 3 4]"], 1, true);
    holds(&mut e, "strcmp(get_param('m/B','Inputs'), '*')");
    holds(&mut e, "strcmp(get_param('m/B','BlockType'), 'Product')");
    first(&mut e, &[(1, "24")]);
    model(&mut e, PRODUCT_OF_ELEMENTS, "", &["[1 2;3 4]"], 1, true);
    first(&mut e, &[(1, "24")]);
    model(
        &mut e,
        PRODUCT_OF_ELEMENTS,
        ",'Inputs','/'",
        &["[2 4]"],
        1,
        true,
    );
    first(&mut e, &[(1, "0.125")]);
}

// Product of Elements page: 'Specified dimension' takes CollapseDim 1 or 2
// (stage 2 q1; values in tests/blocksim_s2_q1.rs).
#[test]
fn product_of_elements_specified_dimension_is_refused() {
    let mut e = Engine::default();
    model(
        &mut e,
        PRODUCT_OF_ELEMENTS,
        ",'CollapseMode','Specified dimension','CollapseDim','5'",
        &["[1 2;3 4]"],
        1,
        true,
    );
    let err = sim_error(&mut e);
    contains(&err, "'CollapseDim' must be 1 or 2");
}

const SUM_OF_ELEMENTS: &str = "simulink/Math Operations/Sum of Elements";

// Sum of Elements page (Sum block, one input '+'): the sum of all elements;
// '-' negates it. Analytic: 1 + 2 + 3.5 = 6.5, sum([1 2;3 4]) over all = 10.
#[test]
fn sum_of_elements_adds_the_elements() {
    let mut e = Engine::default();
    model(&mut e, SUM_OF_ELEMENTS, "", &["[1 2 3.5]"], 1, true);
    holds(
        &mut e,
        "strcmp(get_param('m/B','Inputs'), '+') && strcmp(get_param('m/B','IconShape'), 'rectangular')",
    );
    first(&mut e, &[(1, "6.5")]);
    model(
        &mut e,
        SUM_OF_ELEMENTS,
        ",'Inputs','-'",
        &["[1 2 3.5]"],
        1,
        true,
    );
    first(&mut e, &[(1, "-6.5")]);
    model(&mut e, SUM_OF_ELEMENTS, "", &["[1 2;3 4]"], 1, true);
    first(&mut e, &[(1, "10")]);
}

// Sum of Elements page: a bad Inputs text is an error when set; 'Specified
// dimension' is refused by name at the run.
#[test]
fn sum_of_elements_bad_settings_error() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m'); add_block('simulink/Math Operations/Sum of Elements','m/B');",
    );
    let err = error(&mut e, "set_param('m/B','Inputs','+x')");
    contains(&err, "Invalid setting '+x' for parameter 'Inputs'");
    model(
        &mut e,
        SUM_OF_ELEMENTS,
        ",'CollapseMode','Specified dimension','CollapseDim','3'",
        &["[1 2;3 4]"],
        1,
        true,
    );
    contains(&sim_error(&mut e), "'CollapseDim' must be 1 or 2");
}

const MATRIX_CONCATENATE: &str = "simulink/Math Operations/Matrix Concatenate";

// Matrix Concatenate page: 'Multidimensional array' mode, default dimension
// 2. Expected values are MATLAB [A B] and [A; B] (analytic).
#[test]
fn matrix_concatenate_joins_columns_and_rows() {
    let mut e = Engine::default();
    model(
        &mut e,
        MATRIX_CONCATENATE,
        "",
        &["[1 2;3 4]", "[5;6]"],
        1,
        false,
    );
    first(&mut e, &[(1, "[1 2 5;3 4 6]")]);
    model(
        &mut e,
        MATRIX_CONCATENATE,
        ",'ConcatenateDimension','1','NumInputs','3'",
        &["[1 2;3 4]", "[5 6]", "[7 8]"],
        1,
        false,
    );
    first(&mut e, &[(1, "[1 2;3 4;5 6;7 8]")]);
}

// Matrix Concatenate page: the inputs must agree in every dimension but the
// concatenated one; a mismatch names the inputs.
#[test]
fn matrix_concatenate_mismatched_dimensions_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        MATRIX_CONCATENATE,
        "",
        &["[1 2;3 4]", "[5 6 7]"],
        1,
        false,
    );
    let err = sim_error(&mut e);
    contains(
        &err,
        "Matrix Concatenate along dimension 2 needs the same number of rows: input 1 is [2x2], input 2 is [1x3]",
    );
    model(
        &mut e,
        MATRIX_CONCATENATE,
        ",'ConcatenateDimension','3'",
        &["1", "2"],
        1,
        false,
    );
    contains(
        &sim_error(&mut e),
        "ConcatenateDimension 3 is not supported yet",
    );
}

const VECTOR_CONCATENATE: &str = "simulink/Math Operations/Vector Concatenate";

// Vector Concatenate page: 'Vector' mode joins vectors in port order; 1-D
// inputs give a 1-D output, column inputs a column. Analytic.
#[test]
fn vector_concatenate_joins_vectors() {
    let mut e = Engine::default();
    model(
        &mut e,
        VECTOR_CONCATENATE,
        ",'NumInputs','3'",
        &["[1 2]", "3", "[4 5 6]"],
        1,
        true,
    );
    holds(&mut e, "strcmp(get_param('m/B','Mode'), 'Vector')");
    first(&mut e, &[(1, "[1 2 3 4 5 6]")]);
    model(
        &mut e,
        VECTOR_CONCATENATE,
        "",
        &["[1;2]", "[3;4]"],
        1,
        false,
    );
    first(&mut e, &[(1, "[1;2;3;4]")]);
}

// Vector Concatenate page: inputs must be vectors of one orientation.
#[test]
fn vector_concatenate_rejects_matrices_and_mixed_orientation() {
    let mut e = Engine::default();
    model(
        &mut e,
        VECTOR_CONCATENATE,
        "",
        &["[1 2;3 4]", "[5 6]"],
        1,
        false,
    );
    contains(
        &sim_error(&mut e),
        "Vector Concatenate inputs must be vectors: input 1 is [2x2]",
    );
    model(
        &mut e,
        VECTOR_CONCATENATE,
        "",
        &["[1 2]", "[3;4]"],
        1,
        false,
    );
    contains(
        &sim_error(&mut e),
        "cannot join row vectors and column vectors",
    );
    let err = error(&mut e, "set_param('m/B','NumInputs','0')");
    contains(&err, "Invalid setting '0' for parameter 'NumInputs'");
}

const RESHAPE: &str = "simulink/Math Operations/Reshape";

// Reshape page: the elements keep their column-major order. Expected values
// are MATLAB reshape(1:6, 2, 3) = [1 3 5;2 4 6] and [1 2;3 4](:)' (analytic).
#[test]
fn reshape_to_custom_column_and_1d() {
    let mut e = Engine::default();
    model(
        &mut e,
        RESHAPE,
        ",'OutputDimensionality','Customize','OutputDimensions','[2,3]'",
        &["[1 2 3 4 5 6]"],
        1,
        true,
    );
    first(&mut e, &[(1, "[1 3 5;2 4 6]")]);
    model(
        &mut e,
        RESHAPE,
        ",'OutputDimensionality','Column vector (2-D)'",
        &["[1 2 3]"],
        1,
        true,
    );
    first(&mut e, &[(1, "[1;2;3]")]);
    model(&mut e, RESHAPE, "", &["[1 2;3 4]"], 1, true);
    first(&mut e, &[(1, "[1 3 2 4]")]);
}

// Reshape page: the output must have as many elements as the input.
#[test]
fn reshape_element_count_mismatch_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        RESHAPE,
        ",'OutputDimensionality','Customize','OutputDimensions','[4,2]'",
        &["[1 2 3 4 5 6]"],
        1,
        true,
    );
    contains(
        &sim_error(&mut e),
        "Reshape cannot give an input of 6 elements ([6]) the dimensions [4x2]",
    );
}

const PERMUTE: &str = "simulink/Math Operations/Permute Dimensions";

// Permute Dimensions page: Order [2,1] (default) is MATLAB permute(u,[2 1])
// = u.'; [1,2] keeps u. Analytic.
#[test]
fn permute_dimensions_transposes() {
    let mut e = Engine::default();
    model(&mut e, PERMUTE, "", &["[1 2 3;4 5 6]"], 1, true);
    first(&mut e, &[(1, "[1 4;2 5;3 6]")]);
    model(
        &mut e,
        PERMUTE,
        ",'Order','[1,2]'",
        &["[1 2 3;4 5 6]"],
        1,
        true,
    );
    first(&mut e, &[(1, "[1 2 3;4 5 6]")]);
    // A 1-D vector counts as a column: its permutation is a row.
    model(&mut e, PERMUTE, "", &["[7 8 9]"], 1, true);
    first(&mut e, &[(1, "[7 8 9]")]);
    run(&mut e, "a = sim('m');");
    holds(&mut e, "isequal(size(a.y1), [1 3 3])");
}

// Permute Dimensions page: Order must be a permutation of 1:n; moving a
// third dimension needs N-D signals (refused by name).
#[test]
fn permute_dimensions_bad_order_error() {
    let mut e = Engine::default();
    model(&mut e, PERMUTE, ",'Order','[1,1]'", &["[1 2;3 4]"], 1, true);
    contains(
        &sim_error(&mut e),
        "parameter 'Order' must be a permutation of 1:2",
    );
    model(
        &mut e,
        PERMUTE,
        ",'Order','[3,1,2]'",
        &["[1 2;3 4]"],
        1,
        true,
    );
    contains(&sim_error(&mut e), "not supported yet");
}

const FIND: &str = "simulink/Math Operations/Find Nonzero Elements";

// Find Nonzero Elements page: linear indices of the nonzero elements
// (int32 under the internal rule), zero-based by default (IndexMode), values
// on request. Expected:
// NumPy np.flatnonzero([0,3,0,-2,5]) = [1,3,4] (zero-based); the
// upper-bound padding (0 / -1, value 0) is this engine's fixed-size output.
#[test]
fn find_nonzero_elements_linear_indices_and_values() {
    let mut e = Engine::default();
    model(
        &mut e,
        FIND,
        ",'ShowOutputPortForNonzeroInputValues','on','IndexMode','One-based'",
        &["[0 3 0 -2 5]"],
        2,
        true,
    );
    first(&mut e, &[(1, "[2 4 5 0 0]"), (2, "[3 -2 5 0 0]")]);
    holds(&mut e, "isa(a.y1, 'int32') && isa(a.y2, 'double')");
    model(&mut e, FIND, "", &["[0 3 0 -2 5]"], 1, true);
    first(&mut e, &[(1, "[1 3 4 -1 -1]")]);
}

// Find Nonzero Elements page: 'Subscripts' gives one output per input
// dimension. [0 2;3 0] holds 3 at (2,1) and 2 at (1,2) (MATLAB find,
// column-major); NumberOfInputDimensions must match the input.
#[test]
fn find_nonzero_elements_subscripts_and_dimension_error() {
    let mut e = Engine::default();
    model(
        &mut e,
        FIND,
        ",'IndexOutputFormat','Subscripts','NumberOfInputDimensions','2','IndexMode','One-based'",
        &["[0 2;3 0]"],
        2,
        true,
    );
    first(&mut e, &[(1, "[2;1;0;0]"), (2, "[1;2;0;0]")]);
    model(
        &mut e,
        FIND,
        ",'IndexOutputFormat','Subscripts'",
        &["[0 2;3 0]"],
        1,
        true,
    );
    contains(
        &sim_error(&mut e),
        "NumberOfInputDimensions is 1 but the input [2x2] has 2",
    );
}

const TO_RE_IM: &str = "simulink/Math Operations/Complex to Real-Imag";

// Complex to Real-Imag page: Re and Im outputs ('Real and imag'), or one of
// them. A real input has real part u and imaginary part 0 (analytic).
#[test]
fn complex_to_real_imag_of_a_real_signal() {
    let mut e = Engine::default();
    model(&mut e, TO_RE_IM, "", &["[3 -1.5]"], 2, true);
    first(&mut e, &[(1, "[3 -1.5]"), (2, "[0 0]")]);
    model(&mut e, TO_RE_IM, ",'Output','Imag'", &["[3 -1.5]"], 1, true);
    first(&mut e, &[(1, "[0 0]")]);
}

// Complex to Real-Imag page: Output is one of three settings; the inverse
// block (Real-Imag to Complex) outputs the complex signal 1 + 2i (stage 2
// q4 replaced the refusal).
#[test]
fn complex_to_real_imag_bad_output_and_inverse_refused() {
    let mut e = Engine::default();
    model(&mut e, TO_RE_IM, ",'Output','Real'", &["1"], 1, true);
    run(&mut e, "set_param('m/B','Output','Phase');");
    contains(
        &sim_error(&mut e),
        "invalid setting 'Phase' for parameter 'Output'",
    );
    model(
        &mut e,
        "simulink/Math Operations/Real-Imag to Complex",
        "",
        &["1", "2"],
        1,
        true,
    );
    first(&mut e, &[(1, "1+2i")]);
}

const TO_MAG_ANGLE: &str = "simulink/Math Operations/Complex to Magnitude-Angle";

// Complex to Magnitude-Angle page: |u| and angle(u). NumPy
// np.abs([3,-2,0]) = [3,2,0], np.angle([3,-2,0]) = [0,pi,0].
#[test]
fn complex_to_magnitude_angle_of_a_real_signal() {
    let mut e = Engine::default();
    model(&mut e, TO_MAG_ANGLE, "", &["[3 -2 0]"], 2, true);
    first(&mut e, &[(1, "[3 2 0]"), (2, "[0 pi 0]")]);
    model(
        &mut e,
        TO_MAG_ANGLE,
        ",'Output','Angle'",
        &["[-4 4]"],
        1,
        true,
    );
    first(&mut e, &[(1, "[pi 0]")]);
}

// Magnitude-Angle to Complex page: u1 (cos u2 + j sin u2); with Input
// 'Magnitude' one inport and the angle ConstantPart (0). Stage 2 q4 replaced
// the refusal: 1*(cos 0.5 + j sin 0.5), and 1*(cos 0 + j sin 0) = 1.
#[test]
fn magnitude_angle_to_complex_is_refused() {
    let mut e = Engine::default();
    let path = "simulink/Math Operations/Magnitude-Angle to Complex";
    model(&mut e, path, "", &["1", "0.5"], 1, true);
    first(&mut e, &[(1, "cos(0.5) + 1i*sin(0.5)")]);
    model(&mut e, path, ",'Input','Magnitude'", &["1"], 1, true);
    run(&mut e, "ph = get_param('m/B','PortHandles');");
    holds(&mut e, "numel(ph.Inport) == 1");
    first(&mut e, &[(1, "complex(1, 0)")]);
}

// Dialog defaults of the reference pages (dotproduct, productofelements, sum,
// findnonzeroelements, complextomagnitudeangle, permutedimensions).
#[test]
fn dialog_defaults_follow_the_reference_pages() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Math Operations/Dot Product','m/D');
         add_block('simulink/Math Operations/Product of Elements','m/P');
         add_block('simulink/Math Operations/Sum of Elements','m/S');
         add_block('simulink/Math Operations/Find Nonzero Elements','m/F');
         add_block('simulink/Math Operations/Complex to Magnitude-Angle','m/C');
         add_block('simulink/Math Operations/Permute Dimensions','m/R');",
    );
    let rule = "'Inherit: Inherit via internal rule'";
    for (block, name, value) in [
        ("D", "RndMeth", "'Floor'"),
        ("P", "RndMeth", "'Floor'"),
        ("P", "OutDataTypeStr", rule),
        ("S", "OutDataTypeStr", rule),
        ("F", "IndexMode", "'Zero-based'"),
        ("F", "OutDataTypeStr", rule),
        ("C", "ApproximationMethod", "'None'"),
        ("C", "NumberOfIterations", "'11'"),
        ("C", "ScaleReciprocalGainFactor", "'on'"),
        ("R", "Order", "'[2 1]'"),
    ] {
        holds(
            &mut e,
            &format!("strcmp(get_param('m/{block}','{name}'), {value})"),
        );
    }
}
