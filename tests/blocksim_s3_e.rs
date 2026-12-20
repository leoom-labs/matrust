//! Block simulation stage 3 piece e (engine half): minimal XY Graph sink
//! block (`simulink/Sinks/XY Graph`, block_type `XYGraph`) that validates its
//! axis limits and sample time and feeds two Live traces (X on port 1, Y on
//! port 2). Expected values come from closed-form analytic signals (cos/sin)
//! and headless `sim`.
use matrust::BlocksimExt;
use matrust::Engine;

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("{code}: {err}");
    }
}

#[test]
fn xy_graph_records_x_and_y_live_traces_matching_analytic_circle() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('xy');
         add_block('simulink/Sources/Sine Wave','xy/Cos','Amplitude','1','Frequency','1','Phase','pi/2');
         add_block('simulink/Sources/Sine Wave','xy/Sin','Amplitude','1','Frequency','1','Phase','0');
         add_block('simulink/Sinks/XY Graph','xy/XY');
         add_line('xy','Cos/1','XY/1');
         add_line('xy','Sin/1','XY/2');
         set_param('xy','Solver','ode4','FixedStep','0.1','StopTime','1');",
    );
    let live = e.blocksim_live("xy").unwrap();
    run(&mut e, "set_param('xy','SimulationCommand','start');");

    let snap = live.snapshot();
    let tx = snap
        .iter()
        .find(|t| t.name == "xy/XY" && t.kind == "XY Graph")
        .expect("X trace missing");
    let ty = snap
        .iter()
        .find(|t| t.name == "xy/XY:2" && t.kind == "XY Graph")
        .expect("Y trace missing");
    assert_eq!(tx.width, 1);
    assert_eq!(ty.width, 1);
    assert_eq!(tx.t.len(), 11);
    assert_eq!(ty.t.len(), 11);
    for (k, (&t, (&x, &y))) in
        tx.t.iter()
            .zip(tx.values.iter().zip(ty.values.iter()))
            .enumerate()
    {
        assert!(
            (x - t.cos()).abs() < 1e-12,
            "sample {k} at t={t}: x={x} vs cos(t)={}",
            t.cos()
        );
        assert!(
            (y - t.sin()).abs() < 1e-12,
            "sample {k} at t={t}: y={y} vs sin(t)={}",
            t.sin()
        );
    }
}

#[test]
fn xy_graph_rejects_bad_limits_and_non_scalar_inputs() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('badlim');
         add_block('simulink/Sources/Clock','badlim/C');
         add_block('simulink/Sinks/XY Graph','badlim/XY','xmin','2','xmax','1');
         add_line('badlim','C/1','XY/1');
         add_line('badlim','C/1','XY/2');",
    );
    let err = e.execute("sim('badlim');").unwrap_err();
    assert!(err.contains("xmin < xmax"), "unexpected error: {err}");

    run(
        &mut e,
        "set_param('badlim/XY','xmin','-1','xmax','1','ymin','5','ymax','5');",
    );
    let err = e.execute("sim('badlim');").unwrap_err();
    assert!(err.contains("ymin < ymax"), "unexpected error: {err}");

    run(
        &mut e,
        "bdclose('all'); new_system('badvec');
         add_block('simulink/Sources/Constant','badvec/V','Value','[1 2]');
         add_block('simulink/Sources/Constant','badvec/S','Value','1');
         add_block('simulink/Sinks/XY Graph','badvec/XY');
         add_line('badvec','V/1','XY/1');
         add_line('badvec','S/1','XY/2');",
    );
    let err = e.execute("sim('badvec');").unwrap_err();
    assert!(err.contains("scalar"), "unexpected error: {err}");
}
