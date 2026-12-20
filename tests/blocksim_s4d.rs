//! Block simulation stage 4, piece `s4d`: `.slx` import and full round-trip of
//! hierarchical subsystems (virtual, atomic, enabled, triggered, enabled+triggered,
//! If Action, Switch Case Action, For Iterator, While Iterator, Function-Call),
//! user masks (`<Mask>` and flat `Mask*`), masked library blocks, `MATLAB Function`
//! (`Reference` and `SFBlockType`), `Goto`/`From`/`GotoTagVisibility`, virtual buses,
//! external split `simulink/systems/system_*.xml`, Demo 6, and cycle/depth guards.
//!
//! Expected values come from closed-form analytic solutions (cited above each test)
//! and exact pre-save vs post-reload `sim` comparisons; every saved `.slx` is also
//! validated independently by `tool/slx-opc-check.py`.
use matrust::blocksim::diagram::Handles;
use matrust::blocksim::slx::{self, opc};
use matrust::{Array, Engine};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("{code}: {err}");
    }
}

fn holds(e: &mut Engine, condition: &str) {
    run(
        e,
        &format!("ok__ = {condition}; ok__ = double(all(ok__(:)));"),
    );
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    run(e, &format!("value__ = double({expression});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        other => panic!("{expression} is not numeric ({other:?})"),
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

fn read_slx_part_text(path: &Path, part: &str) -> String {
    let bytes = std::fs::read(path).unwrap();
    let cancel = AtomicBool::new(false);
    let mut pkg = opc::Package::new(&bytes, &cancel).unwrap();
    String::from_utf8(pkg.part(part).unwrap()).unwrap()
}

fn index_of(t: &[f64], time: f64) -> usize {
    t.iter()
        .position(|x| (x - time).abs() <= 1e-12)
        .unwrap_or_else(|| panic!("t = {time} is not an output time"))
}

const DEMO6: &str = "
m = 'demo6_enabled_subsystem';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);
add_block('simulink/Sources/Constant', [m '/Rate'], 'Value', '2');
add_block('simulink/Sources/Pulse Generator', [m '/Enable'], 'Period', '2', ...
    'PulseWidth', '50', 'PhaseDelay', '0.5');
add_block('simulink/Ports & Subsystems/Enabled Subsystem', [m '/Sub']);
delete_line([m '/Sub'], 'In1/1', 'Out1/1');
add_block('simulink/Continuous/Integrator', [m '/Sub/Integrator'], ...
    'InitialCondition', '1');
add_line([m '/Sub'], 'In1/1', 'Integrator/1');
add_line([m '/Sub'], 'Integrator/1', 'Out1/1');
set_param([m '/Sub/Enable'], 'StatesWhenEnabling', variant);
set_param([m '/Sub/Out1'], 'OutputWhenDisabled', variant, 'InitialOutput', '-1');
add_block('simulink/Sinks/Out1', [m '/y']);
add_block('simulink/Sinks/Out1', [m '/enable']);
add_line(m, 'Rate/1', 'Sub/1');
add_line(m, 'Enable/1', 'Sub/Enable');
add_line(m, 'Sub/1', 'y/1');
add_line(m, 'Enable/1', 'enable/1');
set_param(m, 'Solver', 'ode45', 'StopTime', '6', 'SaveFormat', 'Array');
out = sim(m);
";

const DEMO6_ON: [(f64, f64); 3] = [(0.5, 1.5), (2.5, 3.5), (4.5, 5.5)];

fn demo6_ramp(t: f64, j: usize, reset: bool) -> f64 {
    let from = if reset { 1. } else { 1. + 2. * j as f64 };
    from + 2. * (t - DEMO6_ON[j].0)
}

fn minimal_ct_xml() -> &'static [u8] {
    br#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/simulink/blockdiagram.xml" ContentType="application/vnd.mathworks.simulink.blockDiagram+xml"/>
  <Override PartName="/simulink/configSetInfo.xml" ContentType="application/vnd.mathworks.simulink.configSetInfo+xml"/>
  <Override PartName="/simulink/configSet0.xml" ContentType="application/vnd.mathworks.simulink.configSet+xml"/>
</Types>"#
}

fn minimal_rels_xml() -> &'static [u8] {
    br#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="blockDiagram" Target="simulink/blockdiagram.xml" Type="http://schemas.mathworks.com/simulink/2010/relationships/blockDiagram"/>
  <Relationship Id="configSetInfo" Target="simulink/configSetInfo.xml" Type="http://schemas.mathworks.com/simulink/2014/relationships/configSetInfo"/>
</Relationships>"#
}

fn minimal_csi_xml() -> &'static [u8] {
    br#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSetInfo>
  <ConfigSet PartName="/simulink/configSet0.xml" Active="true">Configuration</ConfigSet>
</ConfigSetInfo>"#
}

fn fixed_cs0_xml(stop: &str, step: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSet>
  <P Name="StartTime">0.0</P>
  <P Name="StopTime">{stop}</P>
  <P Name="Solver">FixedStepDiscrete</P>
  <P Name="SolverType">Fixed-step</P>
  <P Name="FixedStep">{step}</P>
  <P Name="SaveFormat">Array</P>
</ConfigSet>"#
    )
    .into_bytes()
}

// 1. Demo 6 (Pulse-enabled Integrator of a Constant under ode45, both held and
// reset variants): save to .slx -> OPC check -> reopen -> sim matches analytic
// piecewise ramps (y = 1 + 2*(integrated enabled time) or 1 + 2*(t - t_on)) and
// pre-save run identically.
// # closed form: DEMO6_ON intervals [0.5,1.5), [2.5,3.5), [4.5,5.5) with slope 2
// from IC=1, InitialOutput=-1 (matching tests/blocksim_demos.rs).
#[test]
fn blocksim_s4d_roundtrip_demo6_enabled_subsystem_held_and_reset() {
    let dir = tempfile::tempdir().unwrap();
    for variant in ["held", "reset"] {
        let slx_path = dir.path().join(format!("demo6_{variant}.slx"));
        let mut e = Engine::default();
        run(&mut e, &format!("variant = '{variant}';"));
        run(&mut e, DEMO6);
        run(
            &mut e,
            &format!(
                "before_out = out;
                 before_blocks = numel(find_system(m, 'Type', 'block'));
                 save_system(m, '{}');
                 bdclose('all');",
                quoted(&slx_path),
            ),
        );
        assert_opc_valid(&slx_path);

        let raw_bd = read_slx_part_text(&slx_path, "simulink/blockdiagram.xml");
        assert!(
            raw_bd.contains("#enable:1"),
            "demo6 ({variant}): expected #enable:1 endpoint in blockdiagram.xml"
        );

        let reloaded = format!("demo6_{variant}");
        run(
            &mut e,
            &format!(
                "load_system('{}');
                 after_blocks = numel(find_system('{reloaded}', 'Type', 'block'));
                 after_out = sim('{reloaded}');",
                quoted(&slx_path),
            ),
        );
        holds(&mut e, "after_blocks == before_blocks");
        holds(
            &mut e,
            &format!(
                "strcmp(get_param('{reloaded}/Sub/Enable', 'StatesWhenEnabling'), '{variant}')"
            ),
        );
        holds(
            &mut e,
            &format!("strcmp(get_param('{reloaded}/Sub/Out1', 'OutputWhenDisabled'), '{variant}')"),
        );
        holds(&mut e, "isequal(after_out.tout, before_out.tout)");
        holds(&mut e, "isequal(after_out.yout, before_out.yout)");

        // Verify every sample of the reloaded run against the closed-form ramps.
        let reset = variant == "reset";
        let t = values(&mut e, "after_out.tout");
        let y = values(&mut e, "after_out.yout(:,1)");
        assert_eq!(t.last().copied(), Some(6.));
        for edge in DEMO6_ON.iter().flat_map(|&(a, b)| [a, b]) {
            index_of(&t, edge);
        }
        let mut last_on: Option<(f64, usize)> = None;
        for (i, (&time, &got)) in t.iter().zip(&y).enumerate() {
            let on = DEMO6_ON
                .iter()
                .position(|&(a, b)| time >= a - 1e-12 && time < b - 1e-12);
            let want = match on {
                Some(j) => demo6_ramp(time, j, reset),
                None if time < DEMO6_ON[0].0 || reset => -1.,
                None => {
                    let (before, j) = last_on.expect("an enabled sample before");
                    demo6_ramp(before, j, false)
                }
            };
            assert!(
                (got - want).abs() <= 1e-6,
                "demo6 ({variant}) sample {i} at t={time}: got {got}, want {want}"
            );
            if let Some(j) = on {
                last_on = Some((time, j));
            }
        }
    }
}

// 2. 3-level nested virtual + atomic subsystems with block Priority, '/' in a
// subsystem name, and an empty 0-port subsystem round-trip through .slx with
// exact sim match.
// # analytic: 2 * 3 * 5 * 7 = 210 at every step.
#[test]
fn blocksim_s4d_nested_virtual_and_atomic_subsystems_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("nested_subs.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "m = 'nested_subs';
             new_system(m);
             add_block('simulink/Sources/Constant', [m '/Src'], 'Value', '2');
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/Sub//A']);
             delete_line([m '/Sub//A'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/Sub//A/G1'], 'Gain', '3', 'Priority', '2');
             add_block('simulink/Ports & Subsystems/Atomic Subsystem', [m '/Sub//A/MidAtomic'], 'Priority', '1');
             add_line([m '/Sub//A'], 'In1/1', 'G1/1');
             add_line([m '/Sub//A'], 'G1/1', 'MidAtomic/1');
             add_line([m '/Sub//A'], 'MidAtomic/1', 'Out1/1');

             delete_line([m '/Sub//A/MidAtomic'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/Sub//A/MidAtomic/G2'], 'Gain', '5');
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/Sub//A/MidAtomic/Leaf//Sub']);
             add_line([m '/Sub//A/MidAtomic'], 'In1/1', 'G2/1');
             add_line([m '/Sub//A/MidAtomic'], 'G2/1', 'Leaf//Sub/1');
             add_line([m '/Sub//A/MidAtomic'], 'Leaf//Sub/1', 'Out1/1');

             delete_line([m '/Sub//A/MidAtomic/Leaf//Sub'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/Sub//A/MidAtomic/Leaf//Sub/G3'], 'Gain', '7');
             add_line([m '/Sub//A/MidAtomic/Leaf//Sub'], 'In1/1', 'G3/1');
             add_line([m '/Sub//A/MidAtomic/Leaf//Sub'], 'G3/1', 'Out1/1');

             % Empty subsystem (0 Inports, 0 Outports) to verify port sync.
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/EmptySub']);
             delete_line([m '/EmptySub'], 'In1/1', 'Out1/1');
             delete_block([m '/EmptySub/In1']);
             delete_block([m '/EmptySub/Out1']);

             add_block('simulink/Sinks/Out1', [m '/Out1']);
             add_line(m, 'Src/1', 'Sub//A/1');
             add_line(m, 'Sub//A/1', 'Out1/1');
             set_param(m, 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
             before_out = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_out = sim('nested_subs');
             ph_empty = get_param('nested_subs/EmptySub', 'PortHandles');",
            quoted(&slx_path),
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('nested_subs/Sub//A/MidAtomic', 'TreatAsAtomicUnit'), 'on')",
    );
    holds(
        &mut e,
        "strcmp(get_param('nested_subs/Sub//A/MidAtomic', 'Priority'), '1')",
    );
    holds(
        &mut e,
        "strcmp(get_param('nested_subs/Sub//A/G1', 'Priority'), '2')",
    );
    holds(
        &mut e,
        "strcmp(get_param('nested_subs/Sub//A/MidAtomic/Leaf//Sub/G3', 'Gain'), '7')",
    );
    holds(
        &mut e,
        "isempty(ph_empty.Inport) && isempty(ph_empty.Outport)",
    );
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");
    holds(&mut e, "all(abs(after_out.yout - 210) < 1e-12)");
}

// 3. Triggered Subsystem (#trigger:1) and Enabled+Triggered Subsystem
// (#enable:1 + #trigger:1) round-trip through .slx + OPC check with exact sim match.
// # analytic:
// - Triggered (rising edges of period-2 pulse at t = 2, 4 on 10*t):
//   y1(1) = 0, y1(3) = 20, y1(4.5) = 40.
// - Enabled+Triggered (enabled by Step at t = 3, rising edges at t = 2, 4):
//   only t = 4 fires -> y2(3) = 0, y2(5) = 40.
#[test]
fn blocksim_s4d_triggered_and_enabled_triggered_subsystems_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("trig_entrig.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "m = 'trig_entrig';
             new_system(m);
             add_block('simulink/Sources/Clock', [m '/Clk']);
             add_block('simulink/Sources/Pulse Generator', [m '/TrigP'], 'Period', '2', 'PulseWidth', '50');
             add_block('simulink/Sources/Step', [m '/EnStep'], 'Time', '3');

             add_block('simulink/Ports & Subsystems/Triggered Subsystem', [m '/TrSub']);
             delete_line([m '/TrSub'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/TrSub/G'], 'Gain', '10');
             add_line([m '/TrSub'], 'In1/1', 'G/1');
             add_line([m '/TrSub'], 'G/1', 'Out1/1');

             add_block('simulink/Ports & Subsystems/Enabled and Triggered Subsystem', [m '/EnTrSub']);
             delete_line([m '/EnTrSub'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/EnTrSub/G'], 'Gain', '10');
             add_line([m '/EnTrSub'], 'In1/1', 'G/1');
             add_line([m '/EnTrSub'], 'G/1', 'Out1/1');

             add_block('simulink/Sinks/Out1', [m '/OutTr']);
             add_block('simulink/Sinks/Out1', [m '/OutEnTr']);
             add_line(m, 'Clk/1', 'TrSub/1');
             add_line(m, 'TrigP/1', 'TrSub/Trigger');
             add_line(m, 'TrSub/1', 'OutTr/1');
             add_line(m, 'Clk/1', 'EnTrSub/1');
             add_line(m, 'EnStep/1', 'EnTrSub/Enable');
             add_line(m, 'TrigP/1', 'EnTrSub/Trigger');
             add_line(m, 'EnTrSub/1', 'OutEnTr/1');

             set_param(m, 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '5', 'SaveFormat', 'Array');
             before_out = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    let raw_bd = read_slx_part_text(&slx_path, "simulink/blockdiagram.xml");
    assert!(raw_bd.contains("#enable:1"), "expected #enable:1 in XML");
    assert!(raw_bd.contains("#trigger:1"), "expected #trigger:1 in XML");

    run(
        &mut e,
        &format!(
            "load_system('{}');
             ph_tr = get_param('trig_entrig/TrSub', 'PortHandles');
             ph_et = get_param('trig_entrig/EnTrSub', 'PortHandles');
             after_out = sim('trig_entrig');
             t = after_out.tout; y1 = after_out.yout(:,1); y2 = after_out.yout(:,2);",
            quoted(&slx_path),
        ),
    );
    holds(
        &mut e,
        "numel(ph_tr.Inport) == 1 && numel(ph_tr.Trigger) == 1",
    );
    holds(
        &mut e,
        "numel(ph_et.Inport) == 1 && numel(ph_et.Enable) == 1 && numel(ph_et.Trigger) == 1",
    );
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");
    holds(&mut e, "abs(y1(abs(t - 1) < 1e-9) - 0) < 1e-12");
    holds(&mut e, "abs(y1(abs(t - 3) < 1e-9) - 20) < 1e-12");
    holds(&mut e, "abs(y1(abs(t - 4.5) < 1e-9) - 40) < 1e-12");
    holds(&mut e, "abs(y2(abs(t - 3) < 1e-9) - 0) < 1e-12");
    holds(&mut e, "abs(y2(abs(t - 5) < 1e-9) - 40) < 1e-12");
}

// 4. If + If Action Subsystem (#ifaction:1), Switch Case + Switch Case Action
// Subsystem (#ifaction:1), For Iterator Subsystem, While Iterator Subsystem,
// and Function-Call Generator + Function-Call Subsystem (#trigger:1) round-trip
// through .slx + OPC check with exact sim match.
// # analytic:
// - If (u1 > 1): A = 2*t for t > 1 -> [0 0 0 3 4 5 6]; B = -t for t <= 1, held -1 -> [0 -0.5 -1 -1 -1 -1 -1].
// - Switch Case ({1, [2 3]}): case 2 ([2 3]) -> 10*t from t >= 2 -> [0 0 0 0 20 25 30].
// - For Iterator (N=5, reset): 2 * (1+2+3+4+5) = 30 every step.
// - While Iterator (do-while, k^2 < 10): runs ceil(sqrt(10)) = 4 iterations, outputs 4 every step.
// - Function-Call (sample_time=1, counter): [1 1 2 2 3 3 4] on t = 0:0.5:3.
#[test]
fn blocksim_s4d_if_action_switch_case_and_iterator_subsystems_roundtrip() {
    let dir = tempfile::tempdir().unwrap();

    // 4a. If + If Action Subsystem + Switch Case + Switch Case Action Subsystem.
    let slx_act = dir.path().join("action_subs.slx");
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "m = 'action_subs';
             new_system(m);
             add_block('simulink/Sources/Clock', [m '/T']);
             add_block('simulink/Ports & Subsystems/If', [m '/IfBlk'], 'IfExpression', 'u1 > 1');
             add_block('simulink/Ports & Subsystems/If Action Subsystem', [m '/ActA']);
             delete_line([m '/ActA'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/ActA/K'], 'Gain', '2');
             add_line([m '/ActA'], 'In1/1', 'K/1');
             add_line([m '/ActA'], 'K/1', 'Out1/1');
             add_block('simulink/Ports & Subsystems/Action Port', [m '/ActA/A']);

             add_block('simulink/Ports & Subsystems/If Action Subsystem', [m '/ActB']);
             delete_line([m '/ActB'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/ActB/K'], 'Gain', '-1');
             add_line([m '/ActB'], 'In1/1', 'K/1');
             add_line([m '/ActB'], 'K/1', 'Out1/1');
             add_block('simulink/Ports & Subsystems/Action Port', [m '/ActB/A']);

             add_block('simulink/Ports & Subsystems/Switch Case', [m '/SC'], 'CaseConditions', '{{1, [2 3]}}');
             add_block('simulink/Ports & Subsystems/Switch Case Action Subsystem', [m '/ScAct']);
             delete_line([m '/ScAct'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/ScAct/K'], 'Gain', '10');
             add_line([m '/ScAct'], 'In1/1', 'K/1');
             add_line([m '/ScAct'], 'K/1', 'Out1/1');
             add_block('simulink/Ports & Subsystems/Action Port', [m '/ScAct/A']);

             add_block('simulink/Sinks/Out1', [m '/OutA']);
             add_block('simulink/Sinks/Out1', [m '/OutB']);
             add_block('simulink/Sinks/Out1', [m '/OutSC']);
             add_line(m, 'T/1', 'IfBlk/1');
             add_line(m, 'T/1', 'ActA/1');
             add_line(m, 'T/1', 'ActB/1');
             add_line(m, 'IfBlk/1', 'ActA/2');
             add_line(m, 'IfBlk/2', 'ActB/2');
             add_line(m, 'ActA/1', 'OutA/1');
             add_line(m, 'ActB/1', 'OutB/1');

             add_line(m, 'T/1', 'SC/1');
             add_line(m, 'T/1', 'ScAct/1');
             add_line(m, 'SC/2', 'ScAct/2');
             add_line(m, 'ScAct/1', 'OutSC/1');

             set_param(m, 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '3', 'SaveFormat', 'Array');
             before_act = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_act),
        ),
    );
    assert_opc_valid(&slx_act);
    let raw_act = read_slx_part_text(&slx_act, "simulink/blockdiagram.xml");
    assert!(
        raw_act.contains("#ifaction:1"),
        "expected #ifaction:1 endpoint in action_subs.slx"
    );

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_act = sim('action_subs');",
            quoted(&slx_act),
        ),
    );
    holds(&mut e, "isequal(after_act.tout, before_act.tout)");
    holds(&mut e, "isequal(after_act.yout, before_act.yout)");
    holds(
        &mut e,
        "abs(after_act.yout(:,1)' - [0 0 0 3 4 5 6]) < 1e-12",
    );
    holds(
        &mut e,
        "abs(after_act.yout(:,2)' - [0 -0.5 -1 -1 -1 -1 -1]) < 1e-12",
    );
    holds(
        &mut e,
        "abs(after_act.yout(:,3)' - [0 0 0 0 20 25 30]) < 1e-12",
    );

    // 4b. For Iterator + While Iterator + Function-Call Generator + Function-Call Subsystem.
    let slx_it = dir.path().join("iter_fcall.slx");
    run(
        &mut e,
        &format!(
            "bdclose('all');
             m = 'iter_fcall';
             new_system(m);
             add_block('simulink/Sources/Constant', [m '/C2'], 'Value', '2', 'SampleTime', '0.5');
             add_block('simulink/Sources/Constant', [m '/C1'], 'Value', '1');

             % For Iterator Subsystem: sum(2 * (1..5)) = 30.
             add_block('simulink/Ports & Subsystems/For Iterator Subsystem', [m '/ForSub']);
             delete_line([m '/ForSub'], 'In1/1', 'Out1/1');
             add_block('simulink/Ports & Subsystems/For Iterator', [m '/ForSub/It'], ...
                 'IterationLimit', '5', 'ResetStates', 'reset');
             add_block('simulink/Math Operations/Product', [m '/ForSub/P']);
             add_block('simulink/Math Operations/Sum', [m '/ForSub/S'], 'Inputs', '++');
             add_block('simulink/Discrete/Unit Delay', [m '/ForSub/D']);
             add_line([m '/ForSub'], 'In1/1', 'P/1');
             add_line([m '/ForSub'], 'It/1', 'P/2');
             add_line([m '/ForSub'], 'P/1', 'S/1');
             add_line([m '/ForSub'], 'D/1', 'S/2');
             add_line([m '/ForSub'], 'S/1', 'D/1');
             add_line([m '/ForSub'], 'S/1', 'Out1/1');

             % While Iterator Subsystem: do-while (k^2 < 10) outputs ceil(sqrt(10)) = 4.
             add_block('simulink/Sources/Constant', [m '/C10'], 'Value', '10');
             add_block('simulink/Ports & Subsystems/While Iterator Subsystem', [m '/WhileSub']);
             delete_line([m '/WhileSub'], 'In1/1', 'Out1/1');
             add_block('simulink/Ports & Subsystems/While Iterator', [m '/WhileSub/W'], ...
                 'WhileBlockType', 'do-while', 'MaxIters', '10', 'ResetStates', 'reset', ...
                 'ShowIterationPort', 'on');
             add_block('simulink/Math Operations/Product', [m '/WhileSub/P']);
             add_block('simulink/Math Operations/Sum', [m '/WhileSub/S'], 'Inputs', '+-');
             add_block('simulink/Discontinuities/Saturation', [m '/WhileSub/Sat'], ...
                 'UpperLimit', '1', 'LowerLimit', '0');
             add_line([m '/WhileSub'], 'W/1', 'P/1');
             add_line([m '/WhileSub'], 'W/1', 'P/2');
             add_line([m '/WhileSub'], 'In1/1', 'S/1');
             add_line([m '/WhileSub'], 'P/1', 'S/2');
             add_line([m '/WhileSub'], 'S/1', 'Sat/1');
             add_line([m '/WhileSub'], 'Sat/1', 'W/1');
             add_line([m '/WhileSub'], 'W/1', 'Out1/1');

             % Function-Call Generator + Function-Call Subsystem counter.
             add_block('simulink/Ports & Subsystems/Function-Call Generator', [m '/FCG'], ...
                 'sample_time', '1');
             add_block('simulink/Ports & Subsystems/Function-Call Subsystem', [m '/FCSub']);
             delete_line([m '/FCSub'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Sum', [m '/FCSub/S'], 'Inputs', '++');
             add_block('simulink/Discrete/Unit Delay', [m '/FCSub/D']);
             add_block('simulink/Ports & Subsystems/Trigger', [m '/FCSub/T'], ...
                 'TriggerType', 'function-call');
             add_line([m '/FCSub'], 'In1/1', 'S/1');
             add_line([m '/FCSub'], 'D/1', 'S/2');
             add_line([m '/FCSub'], 'S/1', 'D/1');
             add_line([m '/FCSub'], 'S/1', 'Out1/1');

             add_block('simulink/Sinks/Out1', [m '/OutFor']);
             add_block('simulink/Sinks/Out1', [m '/OutWhile']);
             add_block('simulink/Sinks/Out1', [m '/OutFC']);
             add_line(m, 'C2/1', 'ForSub/1');
             add_line(m, 'ForSub/1', 'OutFor/1');
             add_line(m, 'C10/1', 'WhileSub/1');
             add_line(m, 'WhileSub/1', 'OutWhile/1');
             add_line(m, 'C1/1', 'FCSub/1');
             add_line(m, 'FCG/1', 'FCSub/Trigger');
             add_line(m, 'FCSub/1', 'OutFC/1');

             set_param(m, 'Solver', 'ode1', 'FixedStep', '0.5', 'StopTime', '3', 'SaveFormat', 'Array');
             before_it = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_it),
        ),
    );
    assert_opc_valid(&slx_it);
    let raw_it = read_slx_part_text(&slx_it, "simulink/blockdiagram.xml");
    assert!(
        raw_it.contains("#trigger:1"),
        "expected #trigger:1 endpoint for Function-Call Subsystem"
    );

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_it = sim('iter_fcall');",
            quoted(&slx_it),
        ),
    );
    holds(&mut e, "isequal(after_it.tout, before_it.tout)");
    holds(&mut e, "isequal(after_it.yout, before_it.yout)");
    holds(&mut e, "all(abs(after_it.yout(:,1) - 30) < 1e-12)");
    holds(&mut e, "all(abs(after_it.yout(:,2) - 4) < 1e-12)");
    holds(&mut e, "abs(after_it.yout(:,3)' - [1 1 2 2 3 3 4]) < 1e-12");
}

// 5. User masks with multiple MaskVariables (both @k and &k / Evaluate="off"),
// MaskValueString, MaskPromptString (including empty <Prompt></Prompt> and empty
// <Mask/>), MaskInitialization containing <, >, &, ;, newlines, AND flat
// <P Name="Mask">on</P> XML round-trip and evaluate identically in sim.
// # analytic:
// - MaskedSub: k=4, mode='fast' (Evaluate=off literal text, not workspace var),
//   k2 = 2*k+1 = 9, bonus = (k>0 && k<10) = 1, scale = 10,
//   bias = 10 * strcmp(mode, 'fast') = 10 -> y1 = 2 * 10 + 10 = 30.
// - NoPromptSub: m=3 -> y2 = 2 * 3 = 6.
// - Flat-mask hand-built SLX: g=7, g2 = g + 2 = 9 -> y = 2 * 9 = 18.
#[test]
fn blocksim_s4d_user_mask_parameters_and_init_code_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("user_masks.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "m = 'user_masks';
             new_system(m);
             clear fast;
             k = 999; k2 = -50; scale = -1;
             add_block('simulink/Sources/Constant', [m '/U'], 'Value', '2');

             % Full user mask with @1, &2 (Evaluate=off literal text), prompts, and multi-line init with <, >, &, ;.
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/MaskedSub']);
             delete_line([m '/MaskedSub'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/MaskedSub/G'], 'Gain', 'scale');
             add_block('simulink/Math Operations/Bias', [m '/MaskedSub/B'], 'Bias', 'bias');
             add_line([m '/MaskedSub'], 'In1/1', 'G/1');
             add_line([m '/MaskedSub'], 'G/1', 'B/1');
             add_line([m '/MaskedSub'], 'B/1', 'Out1/1');
             init_code = sprintf('k2 = 2*k + 1;\\nbonus = (k > 0) && (k < 10);\\nscale = k2 + bonus;\\nbias = 10 * strcmp(mode, ''fast'');');
             set_param([m '/MaskedSub'], ...
                 'Mask', 'on', ...
                 'MaskType', 'AffineGain', ...
                 'MaskVariables', 'k=@1;mode=&2;', ...
                 'MaskValueString', '4|fast', ...
                 'MaskPromptString', 'Gain k|Mode', ...
                 'MaskInitialization', init_code);

             % Masked subsystem with empty MaskPromptString (writes <Prompt></Prompt>).
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/NoPromptSub']);
             delete_line([m '/NoPromptSub'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/NoPromptSub/G'], 'Gain', 'm_gain');
             add_line([m '/NoPromptSub'], 'In1/1', 'G/1');
             add_line([m '/NoPromptSub'], 'G/1', 'Out1/1');
             set_param([m '/NoPromptSub'], ...
                 'Mask', 'on', ...
                 'MaskVariables', 'm_gain=@1;', ...
                 'MaskValueString', '3', ...
                 'MaskPromptString', '');

             % Empty mask (writes <Mask/>).
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/EmptyMaskSub']);
             set_param([m '/EmptyMaskSub'], 'Mask', 'on');

             add_block('simulink/Sinks/Out1', [m '/Out1']);
             add_block('simulink/Sinks/Out1', [m '/Out2']);
             add_block('simulink/Sinks/Out1', [m '/Out3']);
             add_line(m, 'U/1', 'MaskedSub/1');
             add_line(m, 'MaskedSub/1', 'Out1/1');
             add_line(m, 'U/1', 'NoPromptSub/1');
             add_line(m, 'NoPromptSub/1', 'Out2/1');
             add_line(m, 'U/1', 'EmptyMaskSub/1');
             add_line(m, 'EmptyMaskSub/1', 'Out3/1');

             set_param(m, 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
             before_out = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    let raw_bd = read_slx_part_text(&slx_path, "simulink/blockdiagram.xml");
    assert!(raw_bd.contains("<Mask>"), "expected <Mask> element in XML");
    assert!(
        raw_bd.contains("<Type>AffineGain</Type>"),
        "expected <Type> in <Mask>"
    );
    assert!(
        raw_bd.contains("Evaluate=\"off\""),
        "expected Evaluate=\"off\" for &2 parameter"
    );
    assert!(
        raw_bd.contains("&amp;&amp;") && raw_bd.contains("&lt;") && raw_bd.contains("&gt;"),
        "expected escaped <, >, & in <Initialization>"
    );
    assert!(
        raw_bd.contains("<Prompt></Prompt>"),
        "expected empty <Prompt></Prompt> in XML"
    );
    assert!(
        raw_bd.contains("<Mask/>"),
        "expected empty <Mask/> for EmptyMaskSub"
    );

    // Verify Mask and MaskType directly on the reloaded Diagram record (engine
    // get_param currently shadows user-subsystem 'Mask'/'MaskType' via BLOCK_OBJECT).
    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);
    let reloaded_d = slx::load_file(&slx_path, &mut h, &cancel).unwrap();
    let masked_b = &reloaded_d.blocks[reloaded_d.block_index("MaskedSub").unwrap()];
    assert_eq!(masked_b.param("Mask"), Some("on"));
    assert_eq!(masked_b.param("MaskType"), Some("AffineGain"));
    assert_eq!(masked_b.param("MaskVariables"), Some("k=@1;mode=&2;"));
    assert_eq!(masked_b.param("MaskValueString"), Some("4|fast"));
    assert_eq!(masked_b.param("MaskPromptString"), Some("Gain k|Mode"));
    let noprompt_b = &reloaded_d.blocks[reloaded_d.block_index("NoPromptSub").unwrap()];
    assert_eq!(noprompt_b.param("Mask"), Some("on"));
    assert_eq!(noprompt_b.param("MaskVariables"), Some("m_gain=@1;"));
    assert_eq!(noprompt_b.param("MaskValueString"), Some("3"));
    assert_eq!(noprompt_b.param("MaskPromptString"), Some(""));
    let empty_b = &reloaded_d.blocks[reloaded_d.block_index("EmptyMaskSub").unwrap()];
    assert_eq!(empty_b.param("Mask"), Some("on"));
    assert_eq!(empty_b.param("MaskVariables"), Some(""));

    run(
        &mut e,
        &format!(
            "fast = 999;
             load_system('{}');
             after_out = sim('user_masks');",
            quoted(&slx_path),
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('user_masks/MaskedSub', 'MaskVariables'), 'k=@1;mode=&2;')",
    );
    holds(
        &mut e,
        "strcmp(get_param('user_masks/MaskedSub', 'MaskValueString'), '4|fast')",
    );
    holds(
        &mut e,
        "strcmp(get_param('user_masks/MaskedSub', 'MaskPromptString'), 'Gain k|Mode')",
    );
    holds(
        &mut e,
        "strcmp(get_param('user_masks/MaskedSub', 'MaskInitialization'), init_code)",
    );
    holds(
        &mut e,
        "strcmp(get_param('user_masks/NoPromptSub', 'MaskPromptString'), '')",
    );
    holds(
        &mut e,
        "strcmp(get_param('user_masks/EmptyMaskSub', 'MaskVariables'), '')",
    );
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");
    holds(&mut e, "all(abs(after_out.yout(:,1) - 30) < 1e-12)");
    holds(&mut e, "all(abs(after_out.yout(:,2) - 6) < 1e-12)");
    holds(&mut e, "all(abs(after_out.yout(:,3) - 2) < 1e-12)");

    // Also verify flat <P Name="Mask">on</P> + Mask* parameters (without <Mask> element).
    let flat_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Constant" Name="C" SID="1">
        <P Name="Value">2</P>
      </Block>
      <Block BlockType="SubSystem" Name="FlatSub" SID="2">
        <P Name="Mask">on</P>
        <P Name="MaskType">FlatMask</P>
        <P Name="MaskVariables">g=@1;</P>
        <P Name="MaskValueString">7</P>
        <P Name="MaskPromptString">Gain g</P>
        <P Name="MaskInitialization">g2 = g + 2;</P>
        <System>
          <Block BlockType="Inport" Name="In1" SID="3">
            <P Name="Port">1</P>
          </Block>
          <Block BlockType="Gain" Name="G" SID="4">
            <P Name="Gain">g2</P>
          </Block>
          <Block BlockType="Outport" Name="Out1" SID="5">
            <P Name="Port">1</P>
          </Block>
          <Line><P Name="Src">3#out:1</P><P Name="Dst">4#in:1</P></Line>
          <Line><P Name="Src">4#out:1</P><P Name="Dst">5#in:1</P></Line>
        </System>
      </Block>
      <Block BlockType="Outport" Name="Out1" SID="6">
        <P Name="Port">1</P>
      </Block>
      <Line><P Name="Src">1#out:1</P><P Name="Dst">2#in:1</P></Line>
      <Line><P Name="Src">2#out:1</P><P Name="Dst">6#in:1</P></Line>
    </System>
  </Model>
</ModelInformation>"#;
    let cs0 = fixed_cs0_xml("1", "0.5");
    let flat_path = dir.path().join("flat_mask.slx");
    let bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", minimal_ct_xml()),
        ("_rels/.rels", minimal_rels_xml()),
        ("simulink/blockdiagram.xml", flat_bd),
        ("simulink/configSetInfo.xml", minimal_csi_xml()),
        ("simulink/configSet0.xml", &cs0),
    ])
    .unwrap();
    std::fs::write(&flat_path, bytes).unwrap();
    assert_opc_valid(&flat_path);

    let flat_d = slx::load_file(&flat_path, &mut h, &cancel).unwrap();
    let flat_b = &flat_d.blocks[flat_d.block_index("FlatSub").unwrap()];
    assert_eq!(flat_b.param("Mask"), Some("on"));
    assert_eq!(flat_b.param("MaskType"), Some("FlatMask"));

    let mut e2 = Engine::default();
    run(
        &mut e2,
        &format!(
            "load_system('{}');
             out = sim('flat_mask');",
            quoted(&flat_path),
        ),
    );
    holds(
        &mut e2,
        "strcmp(get_param('flat_mask/FlatSub', 'MaskVariables'), 'g=@1;')",
    );
    holds(&mut e2, "all(abs(out.yout - 18) < 1e-12)");
}

// 6. Hand-built .slx archive using split simulink/systems/system_root.xml +
// simulink/systems/system_12.xml (<System Ref="system_12"/> via blockdiagram.xml.rels
// with both colon-qualified "12:1" and local "2" SID line endpoints) +
// simulink/systems/system_15.xml (local-only SIDs "1".."4" colliding with root
// SID "1", plus out-of-order Inport Port="2" before omitted default Port="1") +
// <Mask><MaskParameter .../></Mask> (both Value attr and <Value> child) +
// <Block BlockType="SubSystem"> masked library block (PID 1dof, ignoring internal
// library <System> XML).
// # analytic:
// - Out1: Constant(2) -> GainSub (k=4, k2=k+1=5) -> PID (Controller='P', P=3) -> 30.
// - Out2: SubLocal(10, 3) = In1 - In2 = 10 - 3 = 7 (would be -7 if Port numbers swapped).
#[test]
fn blocksim_s4d_handbuilt_external_system_ref_and_mask_xml() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("split_ext_mask.slx");

    let bd_rels = br#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="system_root" Target="systems/system_root.xml" Type="http://schemas.mathworks.com/simulink/2018/relationships/system"/>
  <Relationship Id="system_12" Target="systems/system_12.xml" Type="http://schemas.mathworks.com/simulink/2018/relationships/system"/>
  <Relationship Id="system_15" Target="systems/system_15.xml" Type="http://schemas.mathworks.com/simulink/2018/relationships/system"/>
</Relationships>"#;

    let bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System Ref="system_root"/>
  </Model>
</ModelInformation>"#;

    let system_root = br#"<?xml version="1.0" encoding="utf-8"?>
<System>
  <Block BlockType="Constant" Name="Src" SID="1">
    <P Name="Value">2</P>
  </Block>
  <Block BlockType="Constant" Name="Ten" SID="10">
    <P Name="Value">10</P>
  </Block>
  <Block BlockType="Constant" Name="Three" SID="11">
    <P Name="Value">3</P>
  </Block>
  <Block BlockType="SubSystem" Name="GainSub" SID="12">
    <Mask>
      <Type>ExtMask</Type>
      <Initialization>k2 = k + 1;</Initialization>
      <MaskParameter Name="k" Evaluate="on">
        <Value>4</Value>
        <Prompt>Scale Factor</Prompt>
      </MaskParameter>
    </Mask>
    <System Ref="system_12"/>
  </Block>
  <Block BlockType="SubSystem" Name="PID" SID="13">
    <Mask>
      <Type>PID 1dof</Type>
      <MaskParameter Name="Controller" Value="P"/>
      <MaskParameter Name="P">
        <Value>3</Value>
      </MaskParameter>
    </Mask>
    <System>
      <Block BlockType="UnsupportedInternalLibraryBlock" Name="Ignored" SID="999"/>
    </System>
  </Block>
  <Block BlockType="Outport" Name="Out1" SID="14">
    <P Name="Port">1</P>
  </Block>
  <Block BlockType="SubSystem" Name="SubLocal" SID="15">
    <System Ref="system_15"/>
  </Block>
  <Block BlockType="Outport" Name="Out2" SID="16">
    <P Name="Port">2</P>
  </Block>
  <Line><P Name="Src">1#out:1</P><P Name="Dst">12#in:1</P></Line>
  <Line><P Name="Src">12#out:1</P><P Name="Dst">13#in:1</P></Line>
  <Line><P Name="Src">13#out:1</P><P Name="Dst">14#in:1</P></Line>
  <Line><P Name="Src">10#out:1</P><P Name="Dst">15#in:1</P></Line>
  <Line><P Name="Src">11#out:1</P><P Name="Dst">15#in:2</P></Line>
  <Line><P Name="Src">15#out:1</P><P Name="Dst">16#in:1</P></Line>
</System>"#;

    // Inside system_12.xml: blocks have colon-qualified SIDs "12:1", "12:2", "12:3";
    // Line 1 uses colon-qualified endpoints ("12:1", "12:2"), Line 2 uses local
    // endpoints ("2", "3") to verify both forms resolve cleanly in split XML.
    let system_12 = br#"<?xml version="1.0" encoding="utf-8"?>
<System>
  <Block BlockType="Inport" Name="In1" SID="12:1"/>
  <Block BlockType="Gain" Name="G" SID="12:2">
    <P Name="Gain">k2</P>
  </Block>
  <Block BlockType="Outport" Name="Out1" SID="12:3">
    <P Name="Port">1</P>
  </Block>
  <Line><P Name="Src">12:1#out:1</P><P Name="Dst">12:2#in:1</P></Line>
  <Line><P Name="Src">2#out:1</P><P Name="Dst">3#in:1</P></Line>
</System>"#;

    // Inside system_15.xml: blocks use local SIDs "1".."4" (same numeric string as
    // root SID="1") and In2 (Port="2") precedes In1 (omitted default Port="1");
    // Line 1 uses colon-qualified endpoint "15:2" referencing local SID "2".
    let system_15 = br#"<?xml version="1.0" encoding="utf-8"?>
<System>
  <Block BlockType="Inport" Name="In2" SID="1"><P Name="Port">2</P></Block>
  <Block BlockType="Inport" Name="In1" SID="2"/>
  <Block BlockType="Sum" Name="Diff" SID="3"><P Name="Inputs">+-</P></Block>
  <Block BlockType="Outport" Name="Out1" SID="4"><P Name="Port">1</P></Block>
  <Line><P Name="Src">15:2#out:1</P><P Name="Dst">3#in:1</P></Line>
  <Line><P Name="Src">1#out:1</P><P Name="Dst">3#in:2</P></Line>
  <Line><P Name="Src">3#out:1</P><P Name="Dst">4#in:1</P></Line>
</System>"#;

    let cs0 = fixed_cs0_xml("1", "0.5");
    let bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", minimal_ct_xml()),
        ("_rels/.rels", minimal_rels_xml()),
        ("simulink/_rels/blockdiagram.xml.rels", bd_rels),
        ("simulink/blockdiagram.xml", bd),
        ("simulink/systems/system_root.xml", system_root),
        ("simulink/systems/system_12.xml", system_12),
        ("simulink/systems/system_15.xml", system_15),
        ("simulink/configSetInfo.xml", minimal_csi_xml()),
        ("simulink/configSet0.xml", &cs0),
    ])
    .unwrap();
    std::fs::write(&slx_path, bytes).unwrap();

    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);
    let split_d = slx::load_file(&slx_path, &mut h, &cancel).unwrap();
    let gs_b = &split_d.blocks[split_d.block_index("GainSub").unwrap()];
    assert_eq!(gs_b.param("Mask"), Some("on"));
    assert_eq!(gs_b.param("MaskType"), Some("ExtMask"));

    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "load_system('{}');
             out = sim('split_ext_mask');",
            quoted(&slx_path),
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('split_ext_mask/GainSub', 'MaskVariables'), 'k=@1;')",
    );
    holds(
        &mut e,
        "strcmp(get_param('split_ext_mask/GainSub', 'MaskValueString'), '4')",
    );
    holds(
        &mut e,
        "strcmp(get_param('split_ext_mask/GainSub', 'MaskPromptString'), 'Scale Factor')",
    );
    holds(
        &mut e,
        "strcmp(get_param('split_ext_mask/PID', 'P'), '3') && strcmp(get_param('split_ext_mask/PID', 'Controller'), 'P')",
    );
    holds(
        &mut e,
        "strcmp(get_param('split_ext_mask/SubLocal/In1', 'Port'), '1') && strcmp(get_param('split_ext_mask/SubLocal/In2', 'Port'), '2')",
    );
    holds(
        &mut e,
        "all(abs(out.yout - repmat([30 7], size(out.yout, 1), 1)) < 1e-12)",
    );
}

// 7. Local, scoped (GotoTagVisibility), and global Goto/From pairs across nested
// subsystems round-trip through .slx + OPC check and simulate identically.
// # analytic: local=3, scoped=5, global=7 -> yout = [3 5 7] every step.
#[test]
fn blocksim_s4d_goto_from_and_scoped_tag_visibility_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("goto_vis.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "m = 'goto_vis';
             new_system(m);

             % 1. Local Goto/From inside LocalSub.
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/LocalSub']);
             delete_line([m '/LocalSub'], 'In1/1', 'Out1/1');
             delete_block([m '/LocalSub/In1']);
             add_block('simulink/Sources/Constant', [m '/LocalSub/C'], 'Value', '3');
             add_block('simulink/Signal Routing/Goto', [m '/LocalSub/Go'], ...
                 'GotoTag', 'loc_sig', 'TagVisibility', 'local');
             add_block('simulink/Signal Routing/From', [m '/LocalSub/Fr'], 'GotoTag', 'loc_sig');
             add_line([m '/LocalSub'], 'C/1', 'Go/1');
             add_line([m '/LocalSub'], 'Fr/1', 'Out1/1');

             % 2. Scoped Goto/From across sibling subsystems under ScopeParent with GotoTagVisibility.
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/ScopeParent']);
             delete_line([m '/ScopeParent'], 'In1/1', 'Out1/1');
             delete_block([m '/ScopeParent/In1']);
             add_block('simulink/Signal Routing/Goto Tag Visibility', [m '/ScopeParent/Vis'], ...
                 'GotoTag', 'sc_sig');
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/ScopeParent/Prod']);
             delete_line([m '/ScopeParent/Prod'], 'In1/1', 'Out1/1');
             delete_block([m '/ScopeParent/Prod/In1']);
             delete_block([m '/ScopeParent/Prod/Out1']);
             add_block('simulink/Sources/Constant', [m '/ScopeParent/Prod/C'], 'Value', '5');
             add_block('simulink/Signal Routing/Goto', [m '/ScopeParent/Prod/Go'], ...
                 'GotoTag', 'sc_sig', 'TagVisibility', 'scoped');
             add_line([m '/ScopeParent/Prod'], 'C/1', 'Go/1');

             add_block('simulink/Ports & Subsystems/Subsystem', [m '/ScopeParent/Cons']);
             delete_line([m '/ScopeParent/Cons'], 'In1/1', 'Out1/1');
             delete_block([m '/ScopeParent/Cons/In1']);
             add_block('simulink/Signal Routing/From', [m '/ScopeParent/Cons/Fr'], 'GotoTag', 'sc_sig');
             add_line([m '/ScopeParent/Cons'], 'Fr/1', 'Out1/1');
             add_line([m '/ScopeParent'], 'Cons/1', 'Out1/1');

             % 3. Global Goto inside DeepSub -> From at root.
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/DeepSub']);
             delete_line([m '/DeepSub'], 'In1/1', 'Out1/1');
             delete_block([m '/DeepSub/In1']);
             delete_block([m '/DeepSub/Out1']);
             add_block('simulink/Sources/Constant', [m '/DeepSub/C'], 'Value', '7');
             add_block('simulink/Signal Routing/Goto', [m '/DeepSub/Go'], ...
                 'GotoTag', 'glob_sig', 'TagVisibility', 'global');
             add_line([m '/DeepSub'], 'C/1', 'Go/1');

             add_block('simulink/Signal Routing/From', [m '/FrGlob'], 'GotoTag', 'glob_sig');

             add_block('simulink/Sinks/Out1', [m '/Out1']);
             add_block('simulink/Sinks/Out1', [m '/Out2']);
             add_block('simulink/Sinks/Out1', [m '/Out3']);
             add_line(m, 'LocalSub/1', 'Out1/1');
             add_line(m, 'ScopeParent/1', 'Out2/1');
             add_line(m, 'FrGlob/1', 'Out3/1');

             set_param(m, 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
             before_out = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_out = sim('goto_vis');",
            quoted(&slx_path),
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('goto_vis/ScopeParent/Prod/Go', 'TagVisibility'), 'scoped')",
    );
    holds(
        &mut e,
        "strcmp(get_param('goto_vis/ScopeParent/Vis', 'GotoTag'), 'sc_sig')",
    );
    holds(
        &mut e,
        "strcmp(get_param('goto_vis/DeepSub/Go', 'TagVisibility'), 'global')",
    );
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");
    holds(
        &mut e,
        "all(abs(after_out.yout - repmat([3 5 7], size(after_out.yout, 1), 1)) < 1e-12)",
    );
}

// 8. Nested BusCreator -> Subsystem -> BusSelector (dotted paths `grp.vel,acc`
// and `OutputAsBus='on'`) with named signals (both <Port> and <Line>-only names)
// round-trips through .slx + OPC check and simulates identically.
// # analytic:
// - Round-trip model: vel=2, pos=3 -> grp; (grp, acc=9) -> ExtractSub ->
//   BS1('grp.vel,acc') -> [2, 9]; BS2('acc,grp.pos', OutputAsBus='on') ->
//   BS3('pos') -> 3; total yout = [2 9 3].
// - Hand-built <Line><P Name="Name">-only SLX: a=4, b=6 -> BS('b,a') -> [6 4].
#[test]
fn blocksim_s4d_nested_virtual_buses_across_subsystems_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("nested_buses.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "m = 'nested_buses';
             new_system(m);
             add_block('simulink/Sources/Constant', [m '/Vel'], 'Value', '2');
             add_block('simulink/Sources/Constant', [m '/Pos'], 'Value', '3');
             add_block('simulink/Sources/Constant', [m '/Acc'], 'Value', '9');
             add_block('simulink/Signal Routing/Bus Creator', [m '/BCInner'], 'Inputs', '2');
             add_block('simulink/Signal Routing/Bus Creator', [m '/BCOuter'], 'Inputs', '2');

             h1 = add_line(m, 'Vel/1', 'BCInner/1'); set_param(h1, 'Name', 'vel');
             h2 = add_line(m, 'Pos/1', 'BCInner/2'); set_param(h2, 'Name', 'pos');
             h3 = add_line(m, 'BCInner/1', 'BCOuter/1'); set_param(h3, 'Name', 'grp');
             h4 = add_line(m, 'Acc/1', 'BCOuter/2'); set_param(h4, 'Name', 'acc');

             add_block('simulink/Ports & Subsystems/Subsystem', [m '/ExtractSub']);
             delete_line([m '/ExtractSub'], 'In1/1', 'Out1/1');
             add_block('simulink/Sinks/Out1', [m '/ExtractSub/Out2']);
             add_block('simulink/Sinks/Out1', [m '/ExtractSub/Out3']);
             add_block('simulink/Signal Routing/Bus Selector', [m '/ExtractSub/BS1'], ...
                 'OutputSignals', 'grp.vel,acc', 'OutputAsBus', 'off');
             add_block('simulink/Signal Routing/Bus Selector', [m '/ExtractSub/BS2'], ...
                 'OutputSignals', 'acc,grp.pos', 'OutputAsBus', 'on');
             add_block('simulink/Signal Routing/Bus Selector', [m '/ExtractSub/BS3'], ...
                 'OutputSignals', 'pos', 'OutputAsBus', 'off');
             add_line([m '/ExtractSub'], 'In1/1', 'BS1/1');
             add_line([m '/ExtractSub'], 'In1/1', 'BS2/1');
             add_line([m '/ExtractSub'], 'BS1/1', 'Out1/1');
             add_line([m '/ExtractSub'], 'BS1/2', 'Out2/1');
             add_line([m '/ExtractSub'], 'BS2/1', 'BS3/1');
             add_line([m '/ExtractSub'], 'BS3/1', 'Out3/1');

             add_block('simulink/Sinks/Out1', [m '/OutVel']);
             add_block('simulink/Sinks/Out1', [m '/OutAcc']);
             add_block('simulink/Sinks/Out1', [m '/OutPos']);
             add_line(m, 'BCOuter/1', 'ExtractSub/1');
             add_line(m, 'ExtractSub/1', 'OutVel/1');
             add_line(m, 'ExtractSub/2', 'OutAcc/1');
             add_line(m, 'ExtractSub/3', 'OutPos/1');

             set_param(m, 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
             before_out = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_out = sim('nested_buses');",
            quoted(&slx_path),
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('nested_buses/ExtractSub/BS1', 'OutputSignals'), 'grp.vel,acc')",
    );
    holds(
        &mut e,
        "strcmp(get_param('nested_buses/ExtractSub/BS2', 'OutputAsBus'), 'on')",
    );
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");
    holds(
        &mut e,
        "all(abs(after_out.yout - repmat([2 9 3], size(after_out.yout, 1), 1)) < 1e-12)",
    );

    // Also verify signal names supplied solely on <Line><P Name="Name"> (no <Port> element).
    let line_named_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Constant" Name="A" SID="1"><P Name="Value">4</P></Block>
      <Block BlockType="Constant" Name="B" SID="2"><P Name="Value">6</P></Block>
      <Block BlockType="BusCreator" Name="BC" SID="3"><P Name="Inputs">2</P></Block>
      <Block BlockType="BusSelector" Name="BS" SID="4">
        <P Name="OutputSignals">b,a</P>
        <P Name="OutputAsBus">off</P>
      </Block>
      <Block BlockType="Outport" Name="Out1" SID="5"><P Name="Port">1</P></Block>
      <Block BlockType="Outport" Name="Out2" SID="6"><P Name="Port">2</P></Block>
      <Line><P Name="Name">a</P><P Name="Src">1#out:1</P><P Name="Dst">3#in:1</P></Line>
      <Line><P Name="Name">b</P><P Name="Src">2#out:1</P><P Name="Dst">3#in:2</P></Line>
      <Line><P Name="Src">3#out:1</P><P Name="Dst">4#in:1</P></Line>
      <Line><P Name="Src">4#out:1</P><P Name="Dst">5#in:1</P></Line>
      <Line><P Name="Src">4#out:2</P><P Name="Dst">6#in:1</P></Line>
    </System>
  </Model>
</ModelInformation>"#;
    let cs0 = fixed_cs0_xml("1", "0.5");
    let line_bus_path = dir.path().join("line_named_bus.slx");
    let bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", minimal_ct_xml()),
        ("_rels/.rels", minimal_rels_xml()),
        ("simulink/blockdiagram.xml", line_named_bd),
        ("simulink/configSetInfo.xml", minimal_csi_xml()),
        ("simulink/configSet0.xml", &cs0),
    ])
    .unwrap();
    std::fs::write(&line_bus_path, bytes).unwrap();
    assert_opc_valid(&line_bus_path);

    let mut e2 = Engine::default();
    run(
        &mut e2,
        &format!(
            "load_system('{}');
             out = sim('line_named_bus');",
            quoted(&line_bus_path),
        ),
    );
    holds(
        &mut e2,
        "all(abs(out.yout - repmat([6 4], size(out.yout, 1), 1)) < 1e-12)",
    );
}

// 9. MATLAB Function block with persistent state & multi-output script
// round-trips through .slx + OPC check, AND hand-built SFBlockType="MATLAB Function"
// XML (ignoring internal <System>) loads and runs.
// # analytic:
// - Round-trip: persistent total accumulates u1=2 on each of 5 steps (0:0.5:2) ->
//   acc = [2 4 6 8 10], diff_out = u1 - u2 = 1.5 at every step.
// - SFBlockType: u=4 -> y1 = 3*u = 12, y2 = u + 5 = 9.
#[test]
fn blocksim_s4d_matlab_function_block_roundtrip_and_sfblocktype() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("mf_roundtrip.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "m = 'mf_roundtrip';
             new_system(m);
             add_block('simulink/Sources/Constant', [m '/U1'], 'Value', '2');
             add_block('simulink/Sources/Constant', [m '/U2'], 'Value', '0.5');
             add_block('simulink/User-Defined Functions/MATLAB Function', [m '/MF'], ...
                 'SampleTime', '0.5');
             mf_script = sprintf(['function [acc, diff_out] = accum(u1, u2)\\n' ...
                 'persistent total\\n' ...
                 'if isempty(total)\\n' ...
                 '  total = 0;\\n' ...
                 'end\\n' ...
                 'if u1 > 0 && u2 < 10\\n' ...
                 '  total = total + u1;\\n' ...
                 'end\\n' ...
                 'acc = total;\\n' ...
                 'diff_out = u1 - u2;\\n' ...
                 'end\\n']);
             set_param([m '/MF'], 'Script', mf_script);
             add_block('simulink/Sinks/Out1', [m '/OutAcc']);
             add_block('simulink/Sinks/Out1', [m '/OutDiff']);
             add_line(m, 'U1/1', 'MF/1');
             add_line(m, 'U2/1', 'MF/2');
             add_line(m, 'MF/1', 'OutAcc/1');
             add_line(m, 'MF/2', 'OutDiff/1');
             set_param(m, 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '2', 'SaveFormat', 'Array');
             before_out = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after_out = sim('mf_roundtrip');",
            quoted(&slx_path),
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('mf_roundtrip/MF', 'Script'), mf_script)",
    );
    holds(&mut e, "isequal(after_out.tout, before_out.tout)");
    holds(&mut e, "isequal(after_out.yout, before_out.yout)");
    holds(&mut e, "isequal(after_out.yout(:,1)', [2 4 6 8 10])");
    holds(&mut e, "all(abs(after_out.yout(:,2) - 1.5) < 1e-12)");

    // Hand-built <Block BlockType="SubSystem"> with SFBlockType="MATLAB Function".
    let sf_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Constant" Name="C" SID="1"><P Name="Value">4</P></Block>
      <Block BlockType="SubSystem" Name="SFMF" SID="2">
        <P Name="SFBlockType">MATLAB Function</P>
        <P Name="Script">function [y1, y2] = scale_and_add(u)
if u &gt; 0 &amp;&amp; u &lt; 100
  y1 = 3 * u;
  y2 = u + 5;
else
  y1 = 0;
  y2 = 0;
end
end
</P>
        <System>
          <Block BlockType="S-Function" Name="SFunction" SID="2:1"/>
        </System>
      </Block>
      <Block BlockType="Outport" Name="Out1" SID="3"><P Name="Port">1</P></Block>
      <Block BlockType="Outport" Name="Out2" SID="4"><P Name="Port">2</P></Block>
      <Line><P Name="Src">1#out:1</P><P Name="Dst">2#in:1</P></Line>
      <Line><P Name="Src">2#out:1</P><P Name="Dst">3#in:1</P></Line>
      <Line><P Name="Src">2#out:2</P><P Name="Dst">4#in:1</P></Line>
    </System>
  </Model>
</ModelInformation>"#;
    let cs0 = fixed_cs0_xml("1", "0.5");
    let sf_path = dir.path().join("sf_matlab_fcn.slx");
    let bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", minimal_ct_xml()),
        ("_rels/.rels", minimal_rels_xml()),
        ("simulink/blockdiagram.xml", sf_bd),
        ("simulink/configSetInfo.xml", minimal_csi_xml()),
        ("simulink/configSet0.xml", &cs0),
    ])
    .unwrap();
    std::fs::write(&sf_path, bytes).unwrap();

    let mut e2 = Engine::default();
    run(
        &mut e2,
        &format!(
            "load_system('{}');
             out = sim('sf_matlab_fcn');",
            quoted(&sf_path),
        ),
    );
    holds(
        &mut e2,
        "all(abs(out.yout - repmat([12 9], size(out.yout, 1), 1)) < 1e-12)",
    );
}

// 10. Hand-built .slx with cyclic <System Ref="system_1"/> -> <System Ref="system_1"/>
// (plus alias cycle via blockdiagram.xml.rels) and subsystem nesting > 32 levels
// fail cleanly with clear SLX errors, while 32 nested levels succeed.
#[test]
fn blocksim_s4d_rejects_cyclic_system_ref_and_excessive_depth() {
    let cs0 = fixed_cs0_xml("1", "0.5");
    let cancel = AtomicBool::new(false);

    // 10a. Direct cyclic <System Ref="system_1"/> -> <System Ref="system_1"/>.
    let cyclic_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="SubSystem" Name="Loop" SID="1">
        <System Ref="system_1"/>
      </Block>
    </System>
  </Model>
</ModelInformation>"#;
    let cyclic_sys1 = br#"<?xml version="1.0" encoding="utf-8"?>
<System>
  <Block BlockType="SubSystem" Name="LoopInner" SID="2">
    <System Ref="system_1"/>
  </Block>
</System>"#;
    let cyclic_bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", minimal_ct_xml()),
        ("_rels/.rels", minimal_rels_xml()),
        ("simulink/blockdiagram.xml", cyclic_bd),
        ("simulink/systems/system_1.xml", cyclic_sys1),
        ("simulink/configSetInfo.xml", minimal_csi_xml()),
        ("simulink/configSet0.xml", &cs0),
    ])
    .unwrap();
    let mut h = Handles::default();
    let err = slx::from_slx_bytes(&cyclic_bytes, "cyc_direct", &mut h, &cancel)
        .expect_err("expected cyclic System Ref error");
    assert!(
        err.contains("SLX") && err.contains("cyclic"),
        "unexpected cyclic error: {err}"
    );

    // 10b. Alias cycle through simulink/_rels/blockdiagram.xml.rels.
    let alias_rels = br#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="r_alias" Target="systems/system_1.xml" Type="http://schemas.mathworks.com/simulink/2018/relationships/system"/>
</Relationships>"#;
    let alias_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="SubSystem" Name="Loop" SID="1">
        <System Ref="r_alias"/>
      </Block>
    </System>
  </Model>
</ModelInformation>"#;
    let alias_bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", minimal_ct_xml()),
        ("_rels/.rels", minimal_rels_xml()),
        ("simulink/_rels/blockdiagram.xml.rels", alias_rels),
        ("simulink/blockdiagram.xml", alias_bd),
        ("simulink/systems/system_1.xml", cyclic_sys1),
        ("simulink/configSetInfo.xml", minimal_csi_xml()),
        ("simulink/configSet0.xml", &cs0),
    ])
    .unwrap();
    let err = slx::from_slx_bytes(&alias_bytes, "cyc_alias", &mut h, &cancel)
        .expect_err("expected alias cyclic System Ref error");
    assert!(
        err.contains("SLX") && err.contains("cyclic"),
        "unexpected alias cyclic error: {err}"
    );

    // Helper to build a split-<System Ref> archive with `levels` nested SubSystems.
    let build_split_depth = |levels: usize| -> Vec<u8> {
        let mut owned_parts: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".into(), minimal_ct_xml().to_vec()),
            ("_rels/.rels".into(), minimal_rels_xml().to_vec()),
            (
                "simulink/configSetInfo.xml".into(),
                minimal_csi_xml().to_vec(),
            ),
            ("simulink/configSet0.xml".into(), cs0.clone()),
        ];
        let bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="SubSystem" Name="S1" SID="1">
        <System Ref="system_1"/>
      </Block>
    </System>
  </Model>
</ModelInformation>"#;
        owned_parts.push(("simulink/blockdiagram.xml".into(), bd.to_vec()));
        for lvl in 1..=levels {
            let xml = if lvl < levels {
                format!(
                    r#"<?xml version="1.0" encoding="utf-8"?>
<System>
  <Block BlockType="SubSystem" Name="S{}" SID="{}">
    <System Ref="system_{}"/>
  </Block>
</System>"#,
                    lvl + 1,
                    lvl + 1,
                    lvl + 1
                )
            } else {
                format!(
                    r#"<?xml version="1.0" encoding="utf-8"?>
<System>
  <Block BlockType="Constant" Name="Leaf" SID="{}">
    <P Name="Value">1</P>
  </Block>
</System>"#,
                    lvl + 1
                )
            };
            owned_parts.push((
                format!("simulink/systems/system_{lvl}.xml"),
                xml.into_bytes(),
            ));
        }
        let refs: Vec<(&str, &[u8])> = owned_parts
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
            .collect();
        opc::write_opc_zip(&refs).unwrap()
    };

    // 10c. Exactly 32 nested subsystem levels loads cleanly.
    let ok32 = build_split_depth(32);
    let d32 = slx::from_slx_bytes(&ok32, "depth_ok_32", &mut h, &cancel)
        .expect("32 nested subsystem levels should load cleanly");
    assert_eq!(d32.blocks.len(), 33);

    // 10d. 33 nested subsystem levels fails with clear SLX depth error.
    let too_deep = build_split_depth(33);
    let err = slx::from_slx_bytes(&too_deep, "depth_bad_33", &mut h, &cancel)
        .expect_err("33 nested subsystem levels must fail");
    assert!(
        err.contains("SLX") && err.contains("32"),
        "unexpected excessive depth error: {err}"
    );
}
