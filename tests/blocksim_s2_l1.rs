//! Block simulation stage 2, piece l1: the Lookup Tables library through the
//! MATLAB-level API. Expected values come from NumPy/SciPy
//! (tool/refs/blocksim/lookup_l1.py: numpy.interp, scipy interp1d and
//! RegularGridInterpolator) or closed forms named in each comment; behaviour
//! follows the public block reference pages.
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

/// Asserts that the last logged output row is `expected` within 1e-12.
fn last_row(e: &mut Engine, expected: &str) {
    holds(
        e,
        &format!("max(abs(out.yout(end,:) - {expected})) < 1e-12"),
    );
}

const FIXED: &str =
    "set_param('m','Solver','ode1','FixedStep','0.1','StopTime','0.2','SaveFormat','Array');";

/// A model with Constants `sources` (name, value) into block `L` at `path`
/// (dialog `set`), its outputs `outputs` to Out1, Out2, ...; returns the sim
/// code.
fn model(path: &str, set: &str, sources: &[(&str, &str)], outputs: usize) -> String {
    let mut code = format!("new_system('m'); add_block('{path}','m/L'{set});");
    for (i, (name, value)) in sources.iter().enumerate() {
        code += &format!(
            "add_block('simulink/Sources/Constant','m/{name}','Value','{value}'); add_line('m','{name}/1','L/{}');",
            i + 1
        );
    }
    for k in 1..=outputs {
        code +=
            &format!("add_block('simulink/Sinks/Out1','m/Y{k}'); add_line('m','L/{k}','Y{k}/1');");
    }
    code + FIXED
}

const LUT1: &str = "simulink/Lookup Tables/1-D Lookup Table";
const LUT2: &str = "simulink/Lookup Tables/2-D Lookup Table";
const LUTN: &str = "simulink/Lookup Tables/n-D Lookup Table";
const PRE: &str = "simulink/Lookup Tables/Prelookup";
const INTERP: &str = "simulink/Lookup Tables/Interpolation Using Prelookup";
const DIRECT: &str = "simulink/Lookup Tables/Direct Lookup Table (n-D)";
const DYNAMIC: &str = "simulink/Lookup Tables/1-D Lookup Table Dynamic";
const X1: &str = "[-6.5 -0.3 0.7 4.2 7]";

// Default table tanh(-5:5) on breakpoints -5:5, linear interpolation:
// scipy interp1d(fill_value='extrapolate') for Linear extrapolation,
// numpy.interp for Clip.
#[test]
fn one_d_lookup_table_linear_matches_scipy() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(LUT1, "", &[("X", X1)], 1) + "out = sim('m');"),
    );
    last_row(
        &mut e,
        "[-1.0007790610478873 -0.22847824678672946 0.5331159091690354 0.9994452806437726 1.0010690133096514]",
    );
    run(
        &mut e,
        "set_param('m/L','ExtrapMethod','Clip'); out = sim('m');",
    );
    last_row(
        &mut e,
        "[-0.9999092042625951 -0.22847824678672946 0.5331159091690354 0.9994452806437727 0.9999092042625951]",
    );
}

// Flat = scipy interp1d kind='previous', Nearest = kind='nearest' on the
// clipped inputs (both methods clip).
#[test]
fn one_d_lookup_table_flat_and_nearest_clip() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(LUT1, ",'InterpMethod','Flat'", &[("X", X1)], 1) + "out = sim('m');"),
    );
    last_row(
        &mut e,
        "[-0.9999092042625951 -0.7615941559557649 0 0.999329299739067 0.9999092042625951]",
    );
    run(
        &mut e,
        "set_param('m/L','InterpMethod','Nearest'); out = sim('m');",
    );
    last_row(
        &mut e,
        "[-0.9999092042625951 0 0.7615941559557649 0.999329299739067 0.9999092042625951]",
    );
}

// Edge: breakpoints that repeat, a table of the wrong length and the spline
// methods are refused by name.
#[test]
fn one_d_lookup_table_bad_dialog_values_are_errors() {
    let mut e = Engine::default();
    run(&mut e, &model(LUT1, "", &[("X", "0")], 1));
    let msg = error(
        &mut e,
        "set_param('m/L','BreakpointsForDimension1','[0 1 1 2 3 4 5 6 7 8 9]'); sim('m');",
    );
    assert!(msg.contains("strictly monotonically increasing"), "{msg}");
    let msg = error(
        &mut e,
        "set_param('m/L','BreakpointsForDimension1','[-5:5]','Table','[1 2 3]'); sim('m');",
    );
    assert!(msg.contains("3 elements along dimension 1"), "{msg}");
    let msg = error(
        &mut e,
        "set_param('m/L','Table','tanh([-5:5])','InterpMethod','Cubic spline'); sim('m');",
    );
    assert!(msg.contains("not supported yet"), "{msg}");
}

// Default table [4 5 6;16 19 20;10 18 23] on breakpoints 1:3 x 1:3:
// RegularGridInterpolator(method='linear', fill_value=None) gives
// [12.5 15.2 -7] at (1.5,2.5), (2.2,1.1), (0,4); Clip reads (1,3) = 6.
#[test]
fn two_d_lookup_table_bilinear_matches_regular_grid_interpolator() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(LUT2, "", &[("R", "[1.5 2.2 0]"), ("C", "[2.5 1.1 4]")], 1) + "out = sim('m');"),
    );
    last_row(&mut e, "[12.5 15.2 -7]");
    run(
        &mut e,
        "set_param('m/L','ExtrapMethod','Clip'); out = sim('m');",
    );
    last_row(&mut e, "[12.5 15.2 6]");
}

// Edge: a breakpoint list longer than the table is an error; even spacing
// from 1 by 1 gives the default breakpoints back (same value 12.5).
#[test]
fn two_d_lookup_table_size_mismatch_and_even_spacing() {
    let mut e = Engine::default();
    run(&mut e, &model(LUT2, "", &[("R", "1.5"), ("C", "2.5")], 1));
    let msg = error(
        &mut e,
        "set_param('m/L','BreakpointsForDimension2','[1 2 3 4]'); sim('m');",
    );
    assert!(msg.contains("3 elements along dimension 2"), "{msg}");
    run(
        &mut e,
        "set_param('m/L','BreakpointsSpecification','Even spacing'); out = sim('m');",
    );
    last_row(&mut e, "12.5");
}

// Table reshape((1:18).^2,[3 3 2]) on [10 20 30] x [400 6400 12000] x [0 10]:
// RegularGridInterpolator gives [61 91.01428571428572 11.5] (the last point
// extrapolates along dimension 1).
#[test]
fn n_d_lookup_table_trilinear_matches_regular_grid_interpolator() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(
            LUTN,
            ",'Table','reshape((1:18).^2,[3 3 2])'",
            &[
                ("A", "[15 25 35]"),
                ("B", "[1000 9000 400]"),
                ("C", "[5 2 0]"),
            ],
            1,
        ) + "out = sim('m');"),
    );
    last_row(&mut e, "[61 91.01428571428572 11.5]");
}

// Edge: NumberOfTableDimensions sets the input count (2 inputs: bilinear
// [1 2;3 4] at the cell centre = 2.5, closed form); 0 dimensions is refused.
#[test]
fn n_d_lookup_table_dimension_count_sets_the_inputs() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(
            LUTN,
            ",'NumberOfTableDimensions','2','Table','[1 2;3 4]','BreakpointsForDimension1','[0 1]','BreakpointsForDimension2','[0 1]'",
            &[("A", "0.5"), ("B", "0.5")],
            1,
        ) + "out = sim('m');"),
    );
    last_row(&mut e, "2.5");
    let msg = error(
        &mut e,
        "set_param('m/L','NumberOfTableDimensions','0'); sim('m');",
    );
    assert!(msg.contains("NumberOfTableDimensions"), "{msg}");
}

// Breakpoints 10:10:110: index from 0 and fraction (u - bp(k+1)) / 10,
// closed form; Linear extrapolation lets the fraction leave [0, 1].
#[test]
fn prelookup_index_and_fraction() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(PRE, "", &[("U", "[15 37 110 5 130]")], 2) + "out = sim('m');"),
    );
    last_row(&mut e, "[0 2 9 0 9 0.5 0.7 1 -0.5 3]");
    // Clip holds the fraction in [0, 1]; UseLastBreakpoint gives the last
    // index with fraction 0 at and above the last breakpoint.
    run(
        &mut e,
        "set_param('m/L','ExtrapMethod','Clip'); out = sim('m');",
    );
    last_row(&mut e, "[0 2 9 0 9 0.5 0.7 1 0 1]");
    run(
        &mut e,
        "set_param('m/L','UseLastBreakpoint','on'); out = sim('m');",
    );
    last_row(&mut e, "[0 2 10 0 10 0.5 0.7 0 0 0]");
}

// Edge: 'Index only' leaves one output port (index of 37 = 2); breakpoints
// out of order are refused.
#[test]
fn prelookup_index_only_and_bad_breakpoints() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(PRE, ",'OutputSelection','Index only'", &[("U", "37")], 1) + "out = sim('m');"),
    );
    last_row(&mut e, "2");
    let msg = error(&mut e, "add_line('m','L/2','Y1/1');");
    assert!(!msg.is_empty());
    let msg = error(
        &mut e,
        "set_param('m/L','BreakpointsData','[10 30 20]'); sim('m');",
    );
    assert!(msg.contains("strictly monotonically increasing"), "{msg}");
}

// Two Prelookups on 0:10 feed the default table sqrt((1:11)'*(1:11)) at
// (2.25, 5.5): RegularGridInterpolator gives 4.583266406740114.
#[test]
fn interpolation_using_prelookup_after_prelookup_matches_scipy() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m'); add_block('{INTERP}','m/L');
             add_block('{PRE}','m/P1','BreakpointsData','[0:10]');
             add_block('{PRE}','m/P2','BreakpointsData','[0:10]');
             add_block('simulink/Sources/Constant','m/A','Value','2.25');
             add_block('simulink/Sources/Constant','m/B','Value','5.5');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','A/1','P1/1'); add_line('m','B/1','P2/1');
             add_line('m','P1/1','L/1'); add_line('m','P1/2','L/2');
             add_line('m','P2/1','L/3'); add_line('m','P2/2','L/4');
             add_line('m','L/1','Y/1'); {FIXED} out = sim('m');"
        ),
    );
    last_row(&mut e, "4.583266406740114");
}

// Edge, closed forms on T(i,j) = sqrt(i*j): fraction 1.5 in the first cell
// extrapolates to 1 + 1.5*(sqrt(2) - 1) (Linear) or reads sqrt(2) (Clip); an
// index past the last interval (10) reads the last row, sqrt(11).
#[test]
fn interpolation_using_prelookup_extrapolation_and_index_past_end() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(
            INTERP,
            "",
            &[
                ("K1", "[0 10]"),
                ("F1", "[1.5 0]"),
                ("K2", "0"),
                ("F2", "0"),
            ],
            1,
        ) + "out = sim('m');"),
    );
    last_row(&mut e, "[1 + 1.5*(sqrt(2) - 1), sqrt(11)]");
    run(
        &mut e,
        "set_param('m/L','ExtrapMethod','Clip'); out = sim('m');",
    );
    last_row(&mut e, "[sqrt(2), sqrt(11)]");
}

// Default table [4 5 6;16 19 20;10 18 23], zero-based indices: (1,2) reads
// 20, element-wise vectors (0,0) and (2,1) read [4 18]; 'Column' with index 2
// reads the third column [6 20 23].
#[test]
fn direct_lookup_table_element_and_column() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(DIRECT, "", &[("R", "[1 0 2]"), ("C", "[2 0 1]")], 1) + "out = sim('m');"),
    );
    last_row(&mut e, "[20 4 18]");
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(
            DIRECT,
            ",'InputsSelectThisObjectFromTable','Column'",
            &[("C", "2")],
            1,
        ) + "out = sim('m');"),
    );
    last_row(&mut e, "[6 20 23]");
}

// Edge: indices out of range are clipped to the table ((5,-1) reads T(3,1) =
// 10); selecting a whole 2-D matrix of a 2-D table leaves no input.
#[test]
fn direct_lookup_table_out_of_range_clips_and_bad_selection() {
    let mut e = Engine::default();
    run(
        &mut e,
        &(model(DIRECT, "", &[("R", "5"), ("C", "-1")], 1) + "out = sim('m');"),
    );
    last_row(&mut e, "10");
    let msg = error(
        &mut e,
        "set_param('m/L','InputsSelectThisObjectFromTable','2-D Matrix'); sim('m');",
    );
    assert!(msg.contains("2-D Matrix"), "{msg}");
}

// xdat [0 1 2 4], ydat [0 1 4 16], x [3.1 5 -1 2.9]; closed forms per
// LookUpMeth: linear 4 + 12*(x-2)/2 inside, extrapolated from the end cells.
#[test]
fn one_d_lookup_table_dynamic_methods() {
    let mut e = Engine::default();
    let src = [
        ("X", "[3.1 5 -1 2.9]"),
        ("XD", "[0 1 2 4]"),
        ("YD", "[0 1 4 16]"),
    ];
    run(&mut e, &(model(DYNAMIC, "", &src, 1) + "out = sim('m');"));
    last_row(&mut e, "[10.6 22 -1 9.4]");
    for (method, expected) in [
        ("Interpolation-Use End Values", "[10.6 16 0 9.4]"),
        ("Use Input Nearest", "[16 16 0 4]"),
        ("Use Input Below", "[4 16 0 4]"),
        ("Use Input Above", "[16 16 0 16]"),
    ] {
        run(
            &mut e,
            &format!("set_param('m/L','LookUpMeth','{method}'); out = sim('m');"),
        );
        last_row(&mut e, expected);
    }
}

// Edge: xdat and ydat of different widths, and xdat out of order, are
// errors; an unknown LookUpMeth is refused by name.
#[test]
fn one_d_lookup_table_dynamic_bad_inputs_are_errors() {
    let mut e = Engine::default();
    let src = [("X", "1"), ("XD", "[0 1 2 4]"), ("YD", "[0 1 4]")];
    run(&mut e, &model(DYNAMIC, "", &src, 1));
    let msg = error(&mut e, "sim('m');");
    assert!(msg.contains("same number of elements"), "{msg}");
    let msg = error(
        &mut e,
        "set_param('m/YD','Value','[0 1 4 16]'); set_param('m/XD','Value','[0 2 1 4]'); sim('m');",
    );
    assert!(msg.contains("strictly monotonically increasing"), "{msg}");
    let msg = error(
        &mut e,
        "set_param('m/XD','Value','[0 1 2 4]'); set_param('m/L','LookUpMeth','Spline'); sim('m');",
    );
    assert!(msg.contains("LookUpMeth"), "{msg}");
}
