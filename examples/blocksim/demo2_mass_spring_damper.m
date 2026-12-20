% Demo 2: mass-spring-damper driven by a unit step force.
%
% Shows: m*x'' + c*x' + k*x = F(t) with m = 1, c = 0.5, k = 4, F a unit Step at
% t = 1 and x(0) = 0, x'(0) = 0, built from Gain, Sum and two Integrators (no
% Transfer Fcn). A To Workspace block with sample time 2 logs x every 2 s; its
% sample hits also make the variable-step solver land exactly on t = 0, 2, ..., 20.
%
% Reference: closed form of the underdamped step response shifted by 1 s,
% x = (1/k)*(1 - exp(-zeta*wn*tau)*(cos(wd*tau) + zeta*wn/wd*sin(wd*tau))),
% tau = t - 1, wn = sqrt(k/m), zeta = c/(2*sqrt(k*m)), wd = wn*sqrt(1 - zeta^2),
% cross-checked with SciPy solve_ivp (DOP853, rtol 1e-12):
% tool/refs/blocksim/demos_ref.py, values in tests/fixtures/blocksim/demos_ref.txt.
%
% Run: matrust examples/blocksim/demo2_mass_spring_damper.m   (or run it from the
% console). Afterwards `out` holds out.tout, out.yout (columns: x, v) and the
% 2-s samples of x in out.x_sampled (a timeseries).

mass = 1;       % m (kg)
damping = 0.5;  % c (N s/m)
stiffness = 4;  % k (N/m)

m = 'demo2_mass_spring_damper';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);

% Signal flow left to right: force -> sum of forces -> 1/m -> v -> x -> outputs;
% the damper and spring gains feed back below.
add_block('simulink/Sources/Step', [m '/Force'], 'Time', '1', 'Before', '0', ...
    'After', '1', 'Position', [30 95 60 125]);
add_block('simulink/Math Operations/Sum', [m '/Forces'], 'Inputs', '+--', ...
    'Position', [110 90 140 130]);
add_block('simulink/Math Operations/Gain', [m '/InvMass'], 'Gain', '1/mass', ...
    'Position', [180 95 220 125]);
add_block('simulink/Continuous/Integrator', [m '/Velocity'], ...
    'InitialCondition', '0', 'Position', [260 95 300 125]);
add_block('simulink/Continuous/Integrator', [m '/Displacement'], ...
    'InitialCondition', '0', 'Position', [350 95 390 125]);
add_block('simulink/Math Operations/Gain', [m '/Damper'], 'Gain', 'damping', ...
    'Orientation', 'left', 'Position', [260 170 300 200]);
add_block('simulink/Math Operations/Gain', [m '/Spring'], 'Gain', 'stiffness', ...
    'Orientation', 'left', 'Position', [350 230 390 260]);
add_block('simulink/Sinks/Out1', [m '/x'], 'Position', [480 100 510 120]);
add_block('simulink/Sinks/Out1', [m '/v'], 'Position', [480 40 510 60]);
add_block('simulink/Sinks/To Workspace', [m '/LogX'], ...
    'VariableName', 'x_sampled', 'SampleTime', '2', 'Position', [460 150 530 180]);

add_line(m, 'Force/1', 'Forces/1');
add_line(m, 'Forces/1', 'InvMass/1');
add_line(m, 'InvMass/1', 'Velocity/1');
add_line(m, 'Velocity/1', 'Displacement/1');
add_line(m, 'Displacement/1', 'x/1');
add_line(m, 'Velocity/1', 'v/1');
add_line(m, 'Displacement/1', 'LogX/1');
add_line(m, 'Velocity/1', 'Damper/1');
add_line(m, 'Damper/1', 'Forces/2');
add_line(m, 'Displacement/1', 'Spring/1');
add_line(m, 'Spring/1', 'Forces/3');

% AbsTol 'auto' stays at 1e-6 here; with x near 0.25 that would dominate
% RelTol 1e-8, so the absolute tolerance is set explicitly.
set_param(m, 'Solver', 'ode45', 'RelTol', '1e-8', 'AbsTol', '1e-10', ...
    'StopTime', '20', 'SaveFormat', 'Array');

out = sim(m);

% Usage hint: save the model and open it later with load_system.
% save_system(m, fullfile(tempdir, 'demo2_mass_spring_damper'));
