//! LimitOutput and AntiWindupMode of the PID blocks through `sim`, and the
//! signals at the borders of subsystems (faults 306, 297, 310).
//! The controller values come from tool/refs/blocksim/pid_limits.py: SciPy
//! solve_ivp pieces between the events, and a plain recursion in discrete
//! time with bisection for the implicit forms.
use matrust::{Array, Engine};

fn run(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(out) => out.output.join("\n"),
        Err(err) => panic!("{code}: {err}"),
    }
}

fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}

fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    run(e, &format!("value__ = double({expression});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        other => panic!("{expression} is not numeric ({other:?})"),
    }
}

fn close(got: &[f64], want: &[f64], tolerance: f64, what: &str) {
    assert_eq!(got.len(), want.len(), "{what}");
    for (g, w) in got.iter().zip(want) {
        assert!(
            (g - w).abs() <= tolerance,
            "{what}: {got:?} is not {want:?}"
        );
    }
}

/// The control loop of the reference: step, error, PI controller, motor.
/// `controller` is the library path and `set` its parameters.
fn control_loop(e: &mut Engine, two_dof: bool, wish: &str, set: &str) {
    let (path, wiring) = if two_dof {
        (
            "simulink/Continuous/PID Controller (2DOF)",
            "add_line('m','Wish/1','C/1'); add_line('m','Motor/1','C/2');",
        )
    } else {
        (
            "simulink/Continuous/PID Controller",
            "add_block('simulink/Math Operations/Sum','m/Error','Inputs','+-');
             add_line('m','Wish/1','Error/1'); add_line('m','Motor/1','Error/2');
             add_line('m','Error/1','C/1');",
        )
    };
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Step','m/Wish','Time','0','After','{wish}');
             add_block('{path}','m/C','Controller','PI',{set});
             add_block('simulink/Continuous/Transfer Fcn','m/Motor','Numerator','[0.0522]','Denominator','[0.197 1]');
             add_block('simulink/Sinks/Out1','m/v'); add_block('simulink/Sinks/Out1','m/u');
             {wiring}
             add_line('m','C/1','Motor/1'); add_line('m','Motor/1','v/1'); add_line('m','C/1','u/1');
             set_param('m','StopTime','1.5','SaveFormat','Array','RelTol','1e-7','AbsTol','1e-9','MaxStep','0.002');"
        ),
    );
}

const AT: &str = "[0.02 0.05 0.1 0.2 0.4 0.8 1.5]";

/// The speed and the voltage at the reference times.
fn speed_and_voltage(e: &mut Engine) -> (Vec<f64>, Vec<f64>) {
    run(e, "o = sim('m'); [t, k] = unique(o.tout); y = o.yout(k,:);");
    (
        values(e, &format!("interp1(t, y(:,1), {AT}, 'pchip')")),
        values(e, &format!("interp1(t, y(:,2), {AT})")),
    )
}

const NONE_V: [f64; 7] = [
    0.1209446334,
    0.2808258411,
    0.4987021667,
    0.7988859337,
    1.0883380112,
    1.2312101646,
    1.2521818826,
];
const BACK_V: [f64; 7] = [
    0.1209446334,
    0.2808258411,
    0.4987021667,
    0.7984980722,
    1.0625684641,
    1.1816000780,
    1.1994203336,
];
const CLAMP_V: [f64; 7] = [
    0.1209446334,
    0.2808258411,
    0.4987021667,
    0.7930666419,
    1.0555244581,
    1.1803344855,
    1.1993793323,
];
const CLAMP_U: [f64; 7] = [
    24.,
    24.,
    24.,
    23.38810298,
    22.98298845,
    22.97891586,
    22.98817261,
];

#[test]
fn pid_output_limits_and_anti_windup_match_the_reference_loop() {
    const LIMITS: &str = "'P','40','I','200','LimitOutput','on','UpperSaturationLimit','24','LowerSaturationLimit','-24'";
    for two_dof in [false, true] {
        for (mode, want) in [
            ("'AntiWindupMode','none'", NONE_V),
            ("'AntiWindupMode','back-calculation','Kb','20'", BACK_V),
            ("'AntiWindupMode','clamping'", CLAMP_V),
        ] {
            let mut e = Engine::default();
            control_loop(&mut e, two_dof, "1.2", &format!("{LIMITS},{mode}"));
            let (v, u) = speed_and_voltage(&mut e);
            close(&v, &want, 2e-6, mode);
            assert!(u.iter().all(|u| *u <= 24.), "{mode}: {u:?}");
            if mode.contains("clamping") {
                close(&u, &CLAMP_U, 2e-3, mode);
            }
        }
    }
}

/// Fault 332: a limit at Inf, an open side, stopped the run at time 0.
#[test]
fn a_block_with_one_limit_at_infinity_runs() {
    // The lower limit is never reached, so -Inf gives the same curve as -24.
    for two_dof in [false, true] {
        let mut e = Engine::default();
        control_loop(
            &mut e,
            two_dof,
            "1.2",
            "'P','40','I','200','LimitOutput','on','UpperSaturationLimit','24','LowerSaturationLimit','-inf','AntiWindupMode','clamping'",
        );
        close(&speed_and_voltage(&mut e).0, &CLAMP_V, 2e-6, "open below");
    }
    // LimitOutput with the limits of a new block, -Inf and Inf, limits nothing.
    let mut curves = Vec::new();
    for limit in ["off", "on"] {
        let mut e = Engine::default();
        control_loop(
            &mut e,
            false,
            "1.2",
            &format!("'P','40','I','200','LimitOutput','{limit}','AntiWindupMode','clamping'"),
        );
        curves.push(speed_and_voltage(&mut e).0);
    }
    close(&curves[1], &curves[0], 1e-9, "no limits");
    // sin(t) over 10 s: the open side follows the wave.
    for (block, set, top, bottom) in [
        (
            "Discontinuities/Saturation",
            "'UpperLimit','0.5','LowerLimit','-inf'",
            0.5,
            -1.,
        ),
        (
            "Discontinuities/Saturation",
            "'UpperLimit','inf','LowerLimit','-0.25'",
            1.,
            -0.25,
        ),
        (
            "Discontinuities/Dead Zone",
            "'UpperValue','0.5','LowerValue','-inf'",
            0.5,
            0.,
        ),
    ] {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "new_system('m'); add_block('simulink/Sources/Sine Wave','m/W','SampleTime','0');
                 add_block('simulink/{block}','m/B',{set}); add_block('simulink/Sinks/Out1','m/y');
                 add_line('m','W/1','B/1'); add_line('m','B/1','y/1');
                 set_param('m','StopTime','10','SaveFormat','Array','MaxStep','0.01'); o = sim('m');"
            ),
        );
        close(
            &values(&mut e, "[max(o.yout), min(o.yout)]"),
            &[top, bottom],
            2e-5,
            block,
        );
    }
}

/// The integrator pushes the sum out of the limits while the falling error
/// pulls it back: the output stays at the limit (within the band of 0.1 %).
#[test]
fn pid_clamping_that_slides_along_the_limit_ends_and_is_exact() {
    let mut e = Engine::default();
    control_loop(
        &mut e,
        false,
        "1",
        "'P','5','I','200','LimitOutput','on','UpperSaturationLimit','24','LowerSaturationLimit','-24','AntiWindupMode','clamping'",
    );
    let (v, u) = speed_and_voltage(&mut e);
    close(
        &v,
        &[
            0.0349267427,
            0.1145132025,
            0.2969555468,
            0.6707559724,
            1.0396226746,
            1.0138424747,
            1.0046265072,
        ],
        1e-3,
        "speed",
    );
    close(
        &u,
        &[
            8.76097451,
            13.92920074,
            20.99902451,
            24.,
            23.56740841,
            18.12584971,
            19.24208303,
        ],
        0.05,
        "voltage",
    );
    // Fixed steps decide at each step.
    run(
        &mut e,
        "set_param('m','Solver','ode4','FixedStep','0.0005');",
    );
    let (v, _) = speed_and_voltage(&mut e);
    close(
        &v,
        &[
            0.0349267427,
            0.1145132025,
            0.2969555468,
            0.6707559724,
            1.0396226746,
            1.0138424747,
            1.0046265072,
        ],
        1e-3,
        "speed with fixed steps",
    );
}

#[test]
fn discrete_pid_output_limits_and_anti_windup_match_the_recursion() {
    for (mode, method, want) in [
        (
            "none",
            "Forward Euler",
            [0.5, 1.1, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.3, 0.7, 0.1],
        ),
        (
            "none",
            "Backward Euler",
            [1.1, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.3, 0.7, 0.1, -0.5],
        ),
        (
            "none",
            "Trapezoidal",
            [0.8, 1.4, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1.5, 1., 0.4, -0.2],
        ),
        (
            "back-calculation",
            "Forward Euler",
            [
                0.5, 1.1, 1.5, 1.5, 1.5, 1.5, 1.5, 1.098912, 0.498912, -0.101088, -0.701088,
                -1.301088,
            ],
        ),
        (
            "back-calculation",
            "Backward Euler",
            [
                1.1,
                1.5,
                1.5,
                1.5,
                1.5,
                1.5,
                1.04672457904,
                0.446724579044,
                -0.153275420956,
                -0.753275420956,
                -1.35327542096,
                -1.5,
            ],
        ),
        (
            "back-calculation",
            "Trapezoidal",
            [
                0.8,
                1.4,
                1.5,
                1.5,
                1.5,
                1.5,
                1.44320987654,
                0.843209876543,
                0.243209876543,
                -0.356790123457,
                -0.956790123457,
                -1.5,
            ],
        ),
        (
            "clamping",
            "Forward Euler",
            [
                0.5, 1.1, 1.5, 1.5, 1.5, 1.5, 0.7, 0.1, -0.5, -1.1, -1.5, -1.5,
            ],
        ),
        (
            "clamping",
            "Backward Euler",
            [
                1.1, 1.5, 1.5, 1.5, 1.5, 1.5, -0.5, -1.1, -1.5, -1.5, -1.5, -1.5,
            ],
        ),
        (
            "clamping",
            "Trapezoidal",
            [
                0.8, 1.4, 1.5, 1.5, 1.5, 1.5, 0.4, -0.2, -0.8, -1.4, -1.5, -1.5,
            ],
        ),
    ] {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "new_system('m');
                 add_block('simulink/Sources/Step','m/S','Time','0.55','Before','1','After','-1');
                 add_block('simulink/Discrete/Discrete PID Controller','m/C','Controller','PI','SampleTime','0.1','P','0.5','I','6','IntegratorMethod','{method}','LimitOutput','on','UpperSaturationLimit','1.5','LowerSaturationLimit','-1.5','AntiWindupMode','{mode}','Kb','4');
                 add_block('simulink/Sinks/Out1','m/u'); add_line('m','S/1','C/1'); add_line('m','C/1','u/1');
                 set_param('m','Solver','FixedStepDiscrete','FixedStep','0.1','StopTime','1.1','SaveFormat','Array'); o = sim('m');"
            ),
        );
        let got = values(&mut e, "o.yout");
        close(&got, &want, 1e-11, &format!("{mode}, {method}"));
    }
}

#[test]
fn pid_limits_are_checked_and_ignored_while_they_are_off() {
    let mut e = Engine::default();
    control_loop(
        &mut e,
        false,
        "1",
        "'LimitOutput','on','UpperSaturationLimit','-1','LowerSaturationLimit','1'",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/C") && err.contains("lower saturation limit"),
        "{err}"
    );
    run(
        &mut e,
        "set_param('m/C','UpperSaturationLimit','1','LowerSaturationLimit','-1','AntiWindupMode','back-calculation','Kb','-1');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("'Kb'"), "{err}");
    // The limits of the dialog do nothing until Limit output is ticked.
    run(
        &mut e,
        "set_param('m/C','LimitOutput','off','P','40','I','200'); o = sim('m');",
    );
    assert!(values(&mut e, "max(o.yout(:,2))")[0] > 30.);
}

/// Step -> Motor (In1 -> Volts -> Speed -> Out1) -> Scope.
fn motor(e: &mut Engine) {
    run(
        e,
        "new_system('m'); add_block('simulink/Sources/Step','m/S');
         add_block('simulink/Ports & Subsystems/Subsystem','m/Motor');
         delete_line('m/Motor','In1/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/Motor/G','Gain','3');
         add_line('m/Motor','In1/1','G/1'); add_line('m/Motor','G/1','Out1/1');
         add_block('simulink/Sinks/Scope','m/Sc');
         add_line('m','S/1','Motor/1'); add_line('m','Motor/1','Sc/1');
         set_param('m','StopTime','3');",
    );
}

/// Fault 297: no logsout at all, though DataLogging was 'on'.
#[test]
fn signals_at_the_border_of_a_subsystem_are_logged() {
    let mut e = Engine::default();
    motor(&mut e);
    run(
        &mut e,
        "ph = get_param('m/Motor','PortHandles'); set_param(ph.Outport(1),'DataLogging','on','Name','speed');
         ph = get_param('m/Motor/In1','PortHandles'); set_param(ph.Outport(1),'DataLogging','on');
         o = sim('m'); s = o.logsout.getElement('speed'); n = o.logsout.numElements;
         b = s.BlockPath; d = s.Values.Data; other = '';
         for k = 1:n, x = o.logsout{k}; if ~strcmp(x.Name,'speed'), other = x.BlockPath; in = x.Values.Data; end, end",
    );
    assert_eq!(values(&mut e, "n"), [2.]);
    assert_eq!(
        values(&mut e, "strcmp(b,'m/Motor') & strcmp(other,'m/Motor/In1')"),
        [1.]
    );
    assert_eq!(
        values(&mut e, "[d(1) d(end) in(1) in(end)]"),
        [0., 3., 0., 1.]
    );
    // The same with an enabled subsystem, whose Outport the run keeps.
    run(
        &mut e,
        "new_system('n'); add_block('simulink/Sources/Constant','n/C','Value','5'); add_block('simulink/Sources/Constant','n/On');
         add_block('simulink/Ports & Subsystems/Enabled Subsystem','n/E'); add_line('n','C/1','E/1');
         ph = get_param('n/E','PortHandles'); add_line('n',getfield(get_param('n/On','PortHandles'),'Outport'),ph.Enable);
         add_block('simulink/Sinks/Terminator','n/T'); add_line('n','E/1','T/1');
         set_param(ph.Outport(1),'DataLogging','on'); set_param('n','StopTime','1'); o = sim('n'); x = o.logsout{1};",
    );
    assert_eq!(values(&mut e, "x.Values.Data(end)"), [5.]);
    // SignalLogging 'off' logs nothing.
    run(
        &mut e,
        "set_param('m','SignalLogging','off'); o = sim('m');",
    );
    assert_eq!(values(&mut e, "any(strcmp(who(o),'logsout'))"), [0.]);
}

/// Fault 310: the warnings named m/Sc and m/A, whose lines are there.
#[test]
fn an_open_port_inside_a_subsystem_is_reported_where_it_is_open() {
    let mut e = Engine::default();
    motor(&mut e);
    let text = run(
        &mut e,
        "delete_line('m/Motor','G/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/A'); add_line('m','Motor/1','A/1');
         add_block('simulink/Sinks/Terminator','m/T'); add_line('m','A/1','T/1'); sim('m');",
    );
    assert_eq!(text.matches("is not connected").count(), 1, "{text}");
    assert!(
        text.contains("Input port 1 of 'm/Motor/Out1' is not connected; it reads 0."),
        "{text}"
    );
    // The border seen from inside: nothing feeds the subsystem.
    let text = run(
        &mut e,
        "add_line('m/Motor','G/1','Out1/1'); delete_line('m','S/1','Motor/1'); sim('m');",
    );
    assert_eq!(text.matches("is not connected").count(), 1, "{text}");
    assert!(
        text.contains("Input port 1 of 'm/Motor' is not connected; it reads 0."),
        "{text}"
    );
}
