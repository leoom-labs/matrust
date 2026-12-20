//! Block simulation stage 4, piece `s4e`: plain-text `.mdl` model importer,
//! `LOAD_EXTENSIONS` bare-name lookup, import-only save refusal, and `.mdl` ->
//! `.slx` conversion verified with `tool/slx-opc-check.py`.
//!
//! All `.mdl` fixtures below are hand-authored from the public Simulink model
//! file format description (`docs/ref/blocksim-s4-slx-format.md` §3).
//! Expected numerical outputs come from exact analytic closed forms or the
//! Demo 6 enabled-ramp closed form (`tests/blocksim_demos.rs`).
use matrust::blocksim::diagram::Handles;
use matrust::blocksim::mdl;
use matrust::{Array, Engine};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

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

// 1. Harmonic oscillator x'' = -x with x(0) = 1, x'(0) = 0 under ode45
// (RelTol 1e-6, SolverName fallback inside Simulink.ConfigSet / Simulink.SolverCC).
// # analytic: x(t) = cos(t) on [0, 2*pi].
#[test]
fn blocksim_s4e_continuous_harmonic_oscillator_ode45() {
    let mdl_src = r#"
# Hand-authored harmonic oscillator .mdl fixture
Model {
  Name                    "harmonic_osc"
  Version                 8.5
  GraphicalInterface {
    NumRootInports        0
    NumRootOutports       1
  }
  Array {
    Type                  "Handle"
    Dimension             1
    Simulink.ConfigSet {
      $ObjectID           1
      Name                "Configuration"
      Array {
        Type              "Handle"
        Dimension         2
        Simulink.SolverCC {
          $ObjectID       2
          StartTime       "0.0"
          StopTime        "6.283185307179586"
          SolverName      "ode45"
          RelTol          "1e-6"
          AbsTol          "1e-9"
        }
        Simulink.DataIOCC {
          $ObjectID       3
          SaveFormat      "Array"
        }
      }
    }
  }
  System {
    Name                  "harmonic_osc"
    PaperOrientation      "landscape"
    Block {
      BlockType           Integrator
      Name                "V"
      Position            [120, 40, 150, 70]
      InitialCondition    "0"
      ZOrder              1
    }
    Block {
      BlockType           Integrator
      Name                "X"
      Position            [220, 40, 250, 70]
      InitialCondition    "1"
      ZOrder              2
    }
    Block {
      BlockType           Gain
      Name                "Neg"
      Position            [170, 120, 200, 150]
      Gain                "-1"
      BlockMirror         on
      ZOrder              3
    }
    Block {
      BlockType           Outport
      Name                "Out1"
      Position            [330, 48, 360, 62]
      Port                "1"
    }
    Annotation {
      Name                "x'' + x = 0"
      Position            [180, 15]
    }
    Line {
      SrcBlock            "V"
      SrcPort             1
      DstBlock            "X"
      DstPort             1
    }
    Line {
      SrcBlock            "X"
      SrcPort             1
      Points              [25, 0]
      Branch {
        DstBlock          "Out1"
        DstPort           1
      }
      Branch {
        Points            [0, 80]
        DstBlock          "Neg"
        DstPort           1
      }
    }
    Line {
      SrcBlock            "Neg"
      SrcPort             1
      DstBlock            "V"
      DstPort             1
    }
  }
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("harmonic_osc.mdl");
    std::fs::write(&path, mdl_src).unwrap();

    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "load_system('{}'); out = sim('harmonic_osc');",
            quoted(&path)
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('harmonic_osc', 'Solver'), 'ode45')",
    );
    holds(
        &mut e,
        "strcmp(get_param('harmonic_osc', 'RelTol'), '1e-6')",
    );
    holds(
        &mut e,
        "strcmp(get_param('harmonic_osc/Neg', 'Orientation'), 'left')",
    );
    holds(
        &mut e,
        "isequal(get_param('harmonic_osc/X', 'Position'), [220 40 250 70])",
    );

    let t = values(&mut e, "out.tout");
    let x = values(&mut e, "out.yout(:,1)");
    assert!(t.len() > 5, "expected ode45 steps, got {}", t.len());
    for (&ti, &xi) in t.iter().zip(&x) {
        let want = ti.cos();
        assert!(
            (xi - want).abs() <= 1e-5,
            "harmonic_osc at t={ti}: got {xi}, want {want}"
        );
    }
}

// 2. Discrete accumulator recurrence x[k+1] = x[k] + 2 with x[0] = 5, exercising
// BlockDefaults, BlockParameterDefaults cascade, legacy top-level config, and
// nested fan-out Branch wiring.
// # analytic: x[k] = 5 + 2*k -> [5, 7, 9, 11, 13] for k = 0..4.
#[test]
fn blocksim_s4e_discrete_feedback_with_branches_and_defaults() {
    let mdl_src = r#"
Model {
  Name                    "disc_fb"
  StartTime               "0"
  StopTime                "4"
  Solver                  "FixedStepDiscrete"
  FixedStep               "1"
  SaveFormat              "Array"
  BlockDefaults {
    Orientation           "right"
    BackgroundColor       "lightBlue"
    SampleTime            "1"
  }
  BlockParameterDefaults {
    Block {
      BlockType           UnitDelay
      InitialCondition    "5"
      SampleTime          "1"
    }
    Block {
      BlockType           Sum
      Inputs              "|++"
    }
    Block {
      BlockType           Constant
      BackgroundColor     "yellow"
    }
  }
  System {
    Name                  "disc_fb"
    Block {
      BlockType           Constant
      Name                "StepInc"
      Position            [20, 30, 50, 60]
      Value               "2"
    }
    Block {
      BlockType           Sum
      Name                "Add"
      Position            [100, 35, 130, 65]
    }
    Block {
      BlockType           UnitDelay
      Name                "Delay"
      Position            [180, 35, 210, 65]
    }
    Block {
      BlockType           Outport
      Name                "Out1"
      Position            [290, 42, 320, 58]
      Port                "1"
    }
    Block {
      BlockType           Outport
      Name                "Out2"
      Position            [290, 92, 320, 108]
      Port                "2"
      BackgroundColor     "white"
    }
    Line {
      SrcBlock            "StepInc"
      SrcPort             1
      DstBlock            "Add"
      DstPort             1
    }
    Line {
      SrcBlock            "Add"
      SrcPort             1
      DstBlock            "Delay"
      DstPort             1
    }
    Line {
      SrcBlock            "Delay"
      SrcPort             1
      Points              [20, 0]
      Branch {
        Points            [0, 60; -140, 0]
        DstBlock          "Add"
        DstPort           2
      }
      Branch {
        Branch {
          DstBlock        "Out1"
          DstPort         1
        }
        Branch {
          DstBlock        "Out2"
          DstPort         1
        }
      }
    }
  }
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("disc_fb.mdl");
    std::fs::write(&path, mdl_src).unwrap();

    let mut e = Engine::default();
    run(
        &mut e,
        &format!("load_system('{}'); out = sim('disc_fb');", quoted(&path)),
    );
    // Verify defaults cascade: BlockDefaults -> BlockParameterDefaults -> Block.
    holds(
        &mut e,
        "strcmp(get_param('disc_fb/Delay', 'BackgroundColor'), 'lightBlue')",
    );
    holds(
        &mut e,
        "strcmp(get_param('disc_fb/StepInc', 'BackgroundColor'), 'yellow')",
    );
    holds(
        &mut e,
        "strcmp(get_param('disc_fb/Out2', 'BackgroundColor'), 'white')",
    );
    holds(
        &mut e,
        "isequal(out.yout(:,1)', [5 7 9 11 13]) && isequal(out.yout(:,2)', [5 7 9 11 13])",
    );
}

// 3. Reference block (PID Controller with newline in SourceBlock and multiline
// concatenated quoted strings) in closed loop with Integrator plant G(s) = 1/s.
// C(s) = 2 + 1/s => T(s) = (2s + 1)/(s + 1)^2.
// # analytic: unit step response y(t) = 1 + (t - 1) * exp(-t).
#[test]
fn blocksim_s4e_reference_blocks_and_multiline_strings() {
    let mdl_src = r#"
Model {
  Name                    "pid_ref_mdl"
  Array {
    Type                  "Handle"
    Dimension             1
    Simulink.ConfigSet {
      Array {
        Type              "Handle"
        Dimension         2
        Simulink.SolverCC {
          StartTime       "0.0"
          StopTime        "5.0"
          Solver          "ode45"
          RelTol          "1e-6"
          AbsTol          "1e-9"
        }
        Simulink.DataIOCC {
          SaveFormat      "Array"
        }
      }
    }
  }
  System {
    Name                  "pid_ref_mdl"
    Block {
      BlockType           Step
      Name                "Ref"
      Position            [20, 40, 50, 70]
      Time                "0"
      Before              "0"
      After               "1"
    }
    Block {
      BlockType           Sum
      Name                "Err"
      Position            [90, 45, 110, 65]
      Inputs              "|+-"
    }
    Block {
      BlockType           Reference
      Name                "PID"
      Position            [150, 35, 190, 75]
      SourceBlock         "simulink/Continuous/"
                          "PID\nController"
      SourceType          "PID 1dof"
      Description         "Closed-loop PI "
                          "controller\nline two"
      Controller          "PI"
      Form                "Parallel"
      P                   "2"
      I                   "1"
    }
    Block {
      BlockType           Integrator
      Name                "Plant"
      Position            [230, 40, 260, 70]
      InitialCondition    "0"
    }
    Block {
      BlockType           Outport
      Name                "Out1"
      Position            [320, 48, 350, 62]
      Port                "1"
    }
    Line {
      SrcBlock            "Ref"
      SrcPort             1
      DstBlock            "Err"
      DstPort             1
    }
    Line {
      SrcBlock            "Err"
      SrcPort             1
      DstBlock            "PID"
      DstPort             1
    }
    Line {
      SrcBlock            "PID"
      SrcPort             1
      DstBlock            "Plant"
      DstPort             1
    }
    Line {
      SrcBlock            "Plant"
      SrcPort             1
      Branch {
        DstBlock          "Out1"
        DstPort           1
      }
      Branch {
        DstBlock          "Err"
        DstPort           2
      }
    }
  }
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pid_ref_mdl.mdl");
    std::fs::write(&path, mdl_src).unwrap();

    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "load_system('{}'); out = sim('pid_ref_mdl');",
            quoted(&path)
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('pid_ref_mdl/PID', 'Description'), sprintf('Closed-loop PI controller\\nline two'))",
    );
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout(:,1)");
    assert!(t.len() > 5);
    for (&ti, &yi) in t.iter().zip(&y) {
        let want = 1.0 + (ti - 1.0) * (-ti).exp();
        assert!(
            (yi - want).abs() <= 1e-4,
            "pid_ref_mdl at t={ti}: got {yi}, want {want}"
        );
    }
}

// 4. Nested SubSystem inside an Enabled SubSystem (EnablePort + DstPort enable +
// Inport/Outport + TreatAsAtomicUnit) matching Demo 6 enabled ramp formula.
// # closed form: Demo 6 (tests/blocksim_demos.rs) held variant:
// -1 before t=0.5, ramps 1+2j + 2(t - a_j) on [0.5+2j, 1.5+2j), holds while disabled.
#[test]
fn blocksim_s4e_nested_subsystems_and_enabled_port() {
    let mdl_src = r#"
Model {
  Name                    "demo6_mdl"
  Array {
    Type                  "Handle"
    Dimension             1
    Simulink.ConfigSet {
      Array {
        Type              "Handle"
        Dimension         2
        Simulink.SolverCC {
          StartTime       "0.0"
          StopTime        "6.0"
          Solver          "ode45"
        }
        Simulink.DataIOCC {
          SaveFormat      "Array"
        }
      }
    }
  }
  System {
    Name                  "demo6_mdl"
    Block {
      BlockType           Constant
      Name                "Rate"
      Position            [20, 50, 50, 80]
      Value               "2"
    }
    Block {
      BlockType           DiscretePulseGenerator
      Name                "Enable"
      Position            [20, 10, 50, 40]
      PulseType           "Time based"
      Amplitude           "1"
      Period              "2"
      PulseWidth          "50"
      PhaseDelay          "0.5"
    }
    Block {
      BlockType           SubSystem
      Name                "Sub"
      Ports               [1, 1, 1]
      Position            [120, 40, 200, 90]
      TreatAsAtomicUnit   on
      System {
        Name              "Sub"
        Block {
          BlockType       Inport
          Name            "In1"
          Port            "1"
        }
        Block {
          BlockType       EnablePort
          Name            "Enable"
          StatesWhenEnabling "held"
        }
        Block {
          BlockType       SubSystem
          Name            "Inner"
          Ports           [1, 1]
          System {
            Name          "Inner"
            Block {
              BlockType   Inport
              Name        "In1"
              Port        "1"
            }
            Block {
              BlockType   Integrator
              Name        "Integrator"
              InitialCondition "1"
            }
            Block {
              BlockType   Outport
              Name        "Out1"
              Port        "1"
            }
            Line {
              SrcBlock    "In1"
              SrcPort     1
              DstBlock    "Integrator"
              DstPort     1
            }
            Line {
              SrcBlock    "Integrator"
              SrcPort     1
              DstBlock    "Out1"
              DstPort     1
            }
          }
        }
        Block {
          BlockType       Outport
          Name            "Out1"
          Port            "1"
          OutputWhenDisabled "held"
          InitialOutput   "-1"
        }
        Line {
          SrcBlock        "In1"
          SrcPort         1
          DstBlock        "Inner"
          DstPort         1
        }
        Line {
          SrcBlock        "Inner"
          SrcPort         1
          DstBlock        "Out1"
          DstPort         1
        }
      }
    }
    Block {
      BlockType           Outport
      Name                "y"
      Port                "1"
    }
    Line {
      SrcBlock            "Rate"
      SrcPort             1
      DstBlock            "Sub"
      DstPort             1
    }
    Line {
      SrcBlock            "Enable"
      SrcPort             1
      DstBlock            "Sub"
      DstPort             enable
    }
    Line {
      SrcBlock            "Sub"
      SrcPort             1
      DstBlock            "y"
      DstPort             1
    }
  }
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo6_mdl.mdl");
    std::fs::write(&path, mdl_src).unwrap();

    let mut e = Engine::default();
    run(
        &mut e,
        &format!("load_system('{}'); out = sim('demo6_mdl');", quoted(&path)),
    );
    holds(
        &mut e,
        "strcmp(get_param('demo6_mdl/Sub', 'TreatAsAtomicUnit'), 'on')",
    );
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout(:,1)");
    assert_eq!(t.last().copied(), Some(6.0));

    const ON: [(f64, f64); 3] = [(0.5, 1.5), (2.5, 3.5), (4.5, 5.5)];
    let mut last_on: Option<(f64, usize)> = None;
    for (&time, &got) in t.iter().zip(&y) {
        let on = ON
            .iter()
            .position(|&(a, b)| time >= a - 1e-12 && time < b - 1e-12);
        let want = match on {
            Some(j) => 1.0 + 2.0 * j as f64 + 2.0 * (time - ON[j].0),
            None if time < ON[0].0 => -1.0,
            None => {
                let (before, j) = last_on.expect("enabled sample before disable edge");
                1.0 + 2.0 * j as f64 + 2.0 * (before - ON[j].0)
            }
        };
        assert!(
            (got - want).abs() <= 1e-6,
            "demo6_mdl at t={time}: got {got}, want {want}"
        );
        if let Some(j) = on {
            last_on = Some((time, j));
        }
    }
}

// 5. Masked SubSystem with Mask on, MaskVariables, MaskValueString, MaskPromptString,
// and multiline concatenated MaskInitialization.
// # analytic: k = 3, gain_val = 2*k + 1 = 7, bias_val = k - 1 = 2;
// y = 7 * 5 + 2 = 37.
#[test]
fn blocksim_s4e_masked_subsystem_with_init_code() {
    let mdl_src = r#"
Model {
  Name                    "masked_mdl"
  StartTime               "0"
  StopTime                "1"
  Solver                  "FixedStepDiscrete"
  FixedStep               "0.5"
  SaveFormat              "Array"
  System {
    Name                  "masked_mdl"
    Block {
      BlockType           Constant
      Name                "InVal"
      Value               "5"
    }
    Block {
      BlockType           SubSystem
      Name                "Affine"
      Ports               [1, 1]
      Mask                on
      MaskType            "AffineBlock"
      MaskPromptString    "Parameter k"
      MaskVariables       "k=@1;"
      MaskValueString     "3"
      MaskInitialization  "gain_val = 2 * k + 1;\n"
                          "bias_val = k - 1;"
      System {
        Name              "Affine"
        Block {
          BlockType       Inport
          Name            "In1"
          Port            "1"
        }
        Block {
          BlockType       Gain
          Name            "G"
          Gain            "gain_val"
        }
        Block {
          BlockType       Bias
          Name            "B"
          Bias            "bias_val"
        }
        Block {
          BlockType       Outport
          Name            "Out1"
          Port            "1"
        }
        Line {
          SrcBlock        "In1"
          SrcPort         1
          DstBlock        "G"
          DstPort         1
        }
        Line {
          SrcBlock        "G"
          SrcPort         1
          DstBlock        "B"
          DstPort         1
        }
        Line {
          SrcBlock        "B"
          SrcPort         1
          DstBlock        "Out1"
          DstPort         1
        }
      }
    }
    Block {
      BlockType           Outport
      Name                "Out1"
      Port                "1"
    }
    Line {
      SrcBlock            "InVal"
      SrcPort             1
      DstBlock            "Affine"
      DstPort             1
    }
    Line {
      SrcBlock            "Affine"
      SrcPort             1
      DstBlock            "Out1"
      DstPort             1
    }
  }
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("masked_mdl.mdl");
    std::fs::write(&path, mdl_src).unwrap();

    let mut e = Engine::default();
    // Base-workspace values are shadowed by Mask on + MaskVariables + MaskInitialization.
    run(
        &mut e,
        &format!(
            "k = 100; gain_val = 0; bias_val = 0; load_system('{}'); out = sim('masked_mdl');",
            quoted(&path)
        ),
    );
    holds(
        &mut e,
        "strcmp(get_param('masked_mdl/Affine', 'MaskVariables'), 'k=@1;')",
    );
    holds(
        &mut e,
        "strcmp(get_param('masked_mdl/Affine', 'MaskValueString'), '3')",
    );
    holds(
        &mut e,
        "strcmp(get_param('masked_mdl/Affine', 'MaskPromptString'), 'Parameter k')",
    );
    holds(
        &mut e,
        "strcmp(get_param('masked_mdl/Affine', 'MaskInitialization'), sprintf('gain_val = 2 * k + 1;\\nbias_val = k - 1;'))",
    );
    holds(&mut e, "isequal(out.yout', [37 37 37])");
}

// 6. Goto / From / GotoTagVisibility, BusCreator / BusSelector, Port signal
// naming & DataLogging, and Line.Name propagation.
// # analytic: u = 11 (via Line.Name + scoped Goto/From), v = 23 (via Port Name +
// DataLogging on); BusSelector selects "v,u" -> Out1 = 23, Out2 = 11, logsout{1} = v (23).
#[test]
fn blocksim_s4e_goto_from_and_virtual_buses_with_port_logging() {
    let mdl_src = r#"
Model {
  Name                    "bus_goto_mdl"
  StartTime               "0"
  StopTime                "1"
  Solver                  "FixedStepDiscrete"
  FixedStep               "0.5"
  SaveFormat              "Array"
  SignalLogging           "on"
  System {
    Name                  "bus_goto_mdl"
    Block {
      BlockType           GotoTagVisibility
      Name                "Vis"
      GotoTag             "tag_u"
    }
    Block {
      BlockType           Constant
      Name                "SrcU"
      Value               "11"
    }
    Block {
      BlockType           Goto
      Name                "SendU"
      GotoTag             "tag_u"
      TagVisibility       "scoped"
    }
    Block {
      BlockType           Constant
      Name                "SrcV"
      Value               "23"
      Port {
        PortNumber        1
        Name              "v"
        DataLogging       on
      }
    }
    Block {
      BlockType           SubSystem
      Name                "Consumer"
      Ports               [1, 2]
      System {
        Name              "Consumer"
        Block {
          BlockType       Inport
          Name            "InV"
          Port            "1"
        }
        Block {
          BlockType       From
          Name            "RecvU"
          GotoTag         "tag_u"
        }
        Block {
          BlockType       BusCreator
          Name            "BusC"
          Inputs          "2"
        }
        Block {
          BlockType       BusSelector
          Name            "BusS"
          OutputSignals   "v,u"
        }
        Block {
          BlockType       Outport
          Name            "OutV"
          Port            "1"
        }
        Block {
          BlockType       Outport
          Name            "OutU"
          Port            "2"
        }
        Line {
          Name            "u"
          SrcBlock        "RecvU"
          SrcPort         1
          DstBlock        "BusC"
          DstPort         1
        }
        Line {
          SrcBlock        "InV"
          SrcPort         1
          DstBlock        "BusC"
          DstPort         2
        }
        Line {
          SrcBlock        "BusC"
          SrcPort         1
          DstBlock        "BusS"
          DstPort         1
        }
        Line {
          SrcBlock        "BusS"
          SrcPort         1
          DstBlock        "OutV"
          DstPort         1
        }
        Line {
          SrcBlock        "BusS"
          SrcPort         2
          DstBlock        "OutU"
          DstPort         1
        }
      }
    }
    Block {
      BlockType           Outport
      Name                "Out1"
      Port                "1"
    }
    Block {
      BlockType           Outport
      Name                "Out2"
      Port                "2"
    }
    Line {
      Name                "u"
      SrcBlock            "SrcU"
      SrcPort             1
      DstBlock            "SendU"
      DstPort             1
    }
    Line {
      SrcBlock            "SrcV"
      SrcPort             1
      DstBlock            "Consumer"
      DstPort             1
    }
    Line {
      SrcBlock            "Consumer"
      SrcPort             1
      DstBlock            "Out1"
      DstPort             1
    }
    Line {
      SrcBlock            "Consumer"
      SrcPort             2
      DstBlock            "Out2"
      DstPort             1
    }
  }
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bus_goto_mdl.mdl");
    std::fs::write(&path, mdl_src).unwrap();

    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "load_system('{}'); out = sim('bus_goto_mdl');",
            quoted(&path)
        ),
    );
    holds(&mut e, "isequal(out.yout(:,1)', [23 23 23])");
    holds(&mut e, "isequal(out.yout(:,2)', [11 11 11])");
    holds(
        &mut e,
        "strcmp(out.logsout{1}.Name, 'v') && isequal(out.logsout{1}.Values.Data', [23 23 23])",
    );
}

// 7. Model callbacks (PreLoadFcn, PostLoadFcn, InitFcn, StopFcn) parsed from
// Model properties and executed on load_system and sim.
// # analytic: PreLoadFcn defines K_cb = 9; Constant outputs 9; callback log =
// {'pre', 'post', 'init', 'stop'}.
#[test]
fn blocksim_s4e_model_callbacks_execute_on_load_and_sim() {
    let mdl_src = r#"
Model {
  Name                    "cb_mdl"
  PreLoadFcn              "cb_log = {'pre'}; K_cb = 9;"
  PostLoadFcn             "cb_log{end+1} = 'post';"
  InitFcn                 "cb_log{end+1} = 'init';"
  StopFcn                 "cb_log{end+1} = 'stop';"
  StartTime               "0"
  StopTime                "1"
  Solver                  "FixedStepDiscrete"
  FixedStep               "1"
  SaveFormat              "Array"
  System {
    Name                  "cb_mdl"
    Block {
      BlockType           Constant
      Name                "C"
      Value               "K_cb"
    }
    Block {
      BlockType           Outport
      Name                "Out1"
      Port                "1"
    }
    Line {
      SrcBlock            "C"
      SrcPort             1
      DstBlock            "Out1"
      DstPort             1
    }
  }
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cb_mdl.mdl");
    std::fs::write(&path, mdl_src).unwrap();

    let mut e = Engine::default();
    run(&mut e, &format!("load_system('{}');", quoted(&path)));
    holds(&mut e, "isequal(cb_log, {'pre', 'post'}) && K_cb == 9");
    run(&mut e, "out = sim('cb_mdl');");
    holds(
        &mut e,
        "isequal(cb_log, {'pre', 'post', 'init', 'stop'}) && isequal(out.yout', [9 9])",
    );
}

// 8. Bare-name load_system('legacy_mdl') discovers legacy_mdl.mdl on path,
// save_system converts to .slx passing tool/slx-opc-check.py with matching sim
// output, and saving to .mdl (explicitly or implicitly) is refused clearly.
// # analytic: Constant 4 -> Integrator(x0=1) => y(t) = 1 + 4*t on [0, 2].
#[test]
fn blocksim_s4e_bare_name_load_and_convert_to_slx() {
    let mdl_src = r#"
Model {
  Name                    "legacy_mdl"
  StartTime               "0"
  StopTime                "2"
  Solver                  "ode45"
  RelTol                  "1e-6"
  SaveFormat              "Array"
  System {
    Name                  "legacy_mdl"
    Block {
      BlockType           Constant
      Name                "Slope"
      Value               "4"
    }
    Block {
      BlockType           Integrator
      Name                "Int"
      InitialCondition    "1"
    }
    Block {
      BlockType           Outport
      Name                "Out1"
      Port                "1"
    }
    Line {
      SrcBlock            "Slope"
      SrcPort             1
      DstBlock            "Int"
      DstPort             1
    }
    Line {
      SrcBlock            "Int"
      SrcPort             1
      DstBlock            "Out1"
      DstPort             1
    }
  }
}
"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("legacy_mdl.mdl"), mdl_src).unwrap();

    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    // Bare-name discovery via LOAD_EXTENSIONS.
    run(
        &mut e,
        "load_system('legacy_mdl'); before = sim('legacy_mdl');",
    );
    holds(
        &mut e,
        "max(abs(before.yout - (1 + 4*before.tout))) <= 1e-6",
    );

    // Explicit save to .mdl and implicit save over .mdl are both refused.
    let err_explicit = error(&mut e, "save_system('legacy_mdl', 'out.mdl');");
    assert!(
        err_explicit.contains(".mdl") && err_explicit.contains("import-only"),
        "{err_explicit}"
    );
    let err_implicit = error(&mut e, "save_system('legacy_mdl');");
    assert!(
        err_implicit.contains(".mdl") && err_implicit.contains("import-only"),
        "{err_implicit}"
    );

    // Convert to .slx, validate OPC/XML, close, reload .slx, and compare sim.
    run(&mut e, "save_system('legacy_mdl', 'converted.slx');");
    let slx_path = dir.path().join("converted.slx");
    assert_opc_valid(&slx_path);

    run(
        &mut e,
        "bdclose('converted'); load_system('converted'); after = sim('converted');",
    );
    holds(&mut e, "isequal(after.tout, before.tout)");
    holds(&mut e, "isequal(after.yout, before.yout)");
}

// 9. Integrator state port (SrcPort state) and If Action Subsystem (DstPort ifaction).
// # analytic (ode1, FixedStep 0.5, t = 0:0.5:3):
//   OutState = 2 + 3*t = [2, 3.5, 5, 6.5, 8, 9.5, 11]
//   ActPos (runs when t > 1, 2*t) = [0, 0, 0, 3, 4, 5, 6]
//   ActNeg (runs when t <= 1, -t, then holds -1) = [0, -0.5, -1, -1, -1, -1, -1].
#[test]
fn blocksim_s4e_integrator_state_port_and_if_action() {
    let mdl_src = r#"
Model {
  Name                    "state_ifaction_mdl"
  StartTime               "0"
  StopTime                "3"
  Solver                  "ode1"
  FixedStep               "0.5"
  SaveFormat              "Array"
  System {
    Name                  "state_ifaction_mdl"
    Block {
      BlockType           Constant
      Name                "Rate"
      Value               "3"
    }
    Block {
      BlockType           Integrator
      Name                "Int"
      InitialCondition    "2"
      ShowStatePort       on
    }
    Block {
      BlockType           Outport
      Name                "OutState"
      Port                "1"
    }
    Block {
      BlockType           Clock
      Name                "T"
    }
    Block {
      BlockType           If
      Name                "IfBlk"
      IfExpression        "u1 > 1"
    }
    Block {
      BlockType           SubSystem
      Name                "ActPos"
      Ports               [1, 1, 0, 0, 0, 0, 0, 1]
      System {
        Name              "ActPos"
        Block {
          BlockType       Inport
          Name            "In1"
          Port            "1"
        }
        Block {
          BlockType       ActionPort
          Name            "Action"
        }
        Block {
          BlockType       Gain
          Name            "G"
          Gain            "2"
        }
        Block {
          BlockType       Outport
          Name            "Out1"
          Port            "1"
        }
        Line {
          SrcBlock        "In1"
          SrcPort         1
          DstBlock        "G"
          DstPort         1
        }
        Line {
          SrcBlock        "G"
          SrcPort         1
          DstBlock        "Out1"
          DstPort         1
        }
      }
    }
    Block {
      BlockType           SubSystem
      Name                "ActNeg"
      Ports               [1, 1, 0, 0, 0, 0, 0, 1]
      System {
        Name              "ActNeg"
        Block {
          BlockType       Inport
          Name            "In1"
          Port            "1"
        }
        Block {
          BlockType       ActionPort
          Name            "Action"
        }
        Block {
          BlockType       Gain
          Name            "G"
          Gain            "-1"
        }
        Block {
          BlockType       Outport
          Name            "Out1"
          Port            "1"
        }
        Line {
          SrcBlock        "In1"
          SrcPort         1
          DstBlock        "G"
          DstPort         1
        }
        Line {
          SrcBlock        "G"
          SrcPort         1
          DstBlock        "Out1"
          DstPort         1
        }
      }
    }
    Block {
      BlockType           Outport
      Name                "OutPos"
      Port                "2"
    }
    Block {
      BlockType           Outport
      Name                "OutNeg"
      Port                "3"
    }
    Line {
      SrcBlock            "Rate"
      SrcPort             1
      DstBlock            "Int"
      DstPort             1
    }
    Line {
      SrcBlock            "Int"
      SrcPort             state
      DstBlock            "OutState"
      DstPort             1
    }
    Line {
      SrcBlock            "T"
      SrcPort             1
      Branch {
        DstBlock          "IfBlk"
        DstPort           1
      }
      Branch {
        DstBlock          "ActPos"
        DstPort           1
      }
      Branch {
        DstBlock          "ActNeg"
        DstPort           1
      }
    }
    Line {
      SrcBlock            "IfBlk"
      SrcPort             1
      DstBlock            "ActPos"
      DstPort             ifaction
    }
    Line {
      SrcBlock            "IfBlk"
      SrcPort             2
      DstBlock            "ActNeg"
      DstPort             ifaction
    }
    Line {
      SrcBlock            "ActPos"
      SrcPort             1
      DstBlock            "OutPos"
      DstPort             1
    }
    Line {
      SrcBlock            "ActNeg"
      SrcPort             1
      DstBlock            "OutNeg"
      DstPort             1
    }
  }
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state_ifaction_mdl.mdl");
    std::fs::write(&path, mdl_src).unwrap();

    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "load_system('{}'); out = sim('state_ifaction_mdl');",
            quoted(&path)
        ),
    );
    holds(
        &mut e,
        "max(abs(out.yout(:,1)' - [2 3.5 5 6.5 8 9.5 11])) < 1e-12",
    );
    holds(&mut e, "max(abs(out.yout(:,2)' - [0 0 0 3 4 5 6])) < 1e-12");
    holds(
        &mut e,
        "max(abs(out.yout(:,3)' - [0 -0.5 -1 -1 -1 -1 -1])) < 1e-12",
    );
}

// 10. Negative / bounds tests: invalid syntax, Library { ... }, unknown BlockType
// & SourceBlock, missing/unknown DstBlock, container nesting > 64, and cancellation.
#[test]
fn blocksim_s4e_rejects_malformed_library_unknown_block_and_excess_depth() {
    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);

    // Invalid syntax (unterminated brace, unterminated string, random text).
    for bad in [
        "not a valid mdl = file;",
        "Model { Name \"unterminated }",
        "Model { System { Name \"m\" ",
        "Model { System { Block { BlockType } } }",
    ] {
        let err = mdl::from_mdl_str(bad, "m", &mut h, &cancel).unwrap_err();
        assert!(err.starts_with("MDL:"), "expected MDL: prefix, got: {err}");
    }

    // Library { ... } explicitly refused.
    let lib_err = mdl::from_mdl_str(
        "Library { Name \"mylib\" System { Name \"mylib\" } }",
        "mylib",
        &mut h,
        &cancel,
    )
    .unwrap_err();
    assert_eq!(
        lib_err,
        "MDL: Library files are not supported yet; open a Model .mdl file."
    );

    // Unknown BlockType reports block path & type.
    let unk_bt = mdl::from_mdl_str(
        r#"Model { System { Block { BlockType WarpDrive Name "Hyper" } } }"#,
        "m",
        &mut h,
        &cancel,
    )
    .unwrap_err();
    assert!(
        unk_bt.contains("MDL") && unk_bt.contains("m/Hyper") && unk_bt.contains("WarpDrive"),
        "{unk_bt}"
    );

    // Unknown Reference SourceBlock reports block path & SourceBlock.
    let unk_ref = mdl::from_mdl_str(
        r#"Model { System { Block { BlockType Reference Name "RefX" SourceBlock "simulink/Nope/Foo" } } }"#,
        "m",
        &mut h,
        &cancel,
    )
    .unwrap_err();
    assert!(
        unk_ref.contains("MDL")
            && unk_ref.contains("m/RefX")
            && unk_ref.contains("simulink/Nope/Foo"),
        "{unk_ref}"
    );

    // Missing DstBlock / unknown DstBlock.
    let missing_dst = mdl::from_mdl_str(
        r#"Model { System {
             Block { BlockType Constant Name "C1" }
             Line { SrcBlock "C1" SrcPort 1 DstPort 1 }
           } }"#,
        "m",
        &mut h,
        &cancel,
    )
    .unwrap_err();
    assert!(
        missing_dst.starts_with("MDL:") && missing_dst.contains("DstBlock"),
        "{missing_dst}"
    );

    let unknown_dst = mdl::from_mdl_str(
        r#"Model { System {
             Block { BlockType Constant Name "C1" }
             Line { SrcBlock "C1" SrcPort 1 DstBlock "Ghost" DstPort 1 }
           } }"#,
        "m",
        &mut h,
        &cancel,
    )
    .unwrap_err();
    assert!(
        unknown_dst.starts_with("MDL:") && unknown_dst.contains("Ghost"),
        "{unknown_dst}"
    );

    // Nesting > 64 (65 nested containers) rejected.
    let mut deep = String::from("Model {\n");
    for _ in 0..64 {
        deep.push_str("  Array {\n");
    }
    for _ in 0..64 {
        deep.push_str("  }\n");
    }
    deep.push_str("  System { Name \"m\" }\n}\n");
    let depth_err = mdl::from_mdl_str(&deep, "m", &mut h, &cancel).unwrap_err();
    assert!(
        depth_err.starts_with("MDL:") && depth_err.contains("depth"),
        "{depth_err}"
    );

    // Cancellation respected.
    let cancelled = AtomicBool::new(true);
    let cancel_err =
        mdl::from_mdl_str("Model { System { Name \"m\" } }", "m", &mut h, &cancelled).unwrap_err();
    assert!(
        cancel_err.starts_with("MDL:") && cancel_err.contains("cancelled"),
        "{cancel_err}"
    );
}
