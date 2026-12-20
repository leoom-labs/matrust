% Demo 4: van der Pol oscillator, mu = 1000, with the stiff solver ode15s.
%
% Shows: x1' = x2, x2' = mu*(1 - x1^2)*x2 - x1 with x(0) = [2; 0], built from two
% Integrators and Product, Constant, Sum and Gain blocks. With mu = 1000 the
% system is stiff (slow drift, then a jump in about 1/mu s): ode15s crosses the
% 3000 s run in a few hundred steps where an explicit solver needs millions.
%
% Reference: SciPy solve_ivp (Radau, rtol 1e-10, atol 1e-12, analytic Jacobian)
% with event functions for the zero crossings of x1 (downward near 807 and
% 2421 s, upward near 1614 s within the run) and x1(3000) = -1.5106...,
% cross-checked with LSODA: tool/refs/blocksim/demos_ref.py, values in
% tests/fixtures/blocksim/demos_ref.txt.
%
% Run: matrust examples/blocksim/demo4_van_der_pol.m   (or run it from the
% console). Afterwards `out` holds out.tout and out.yout (columns: x1, x2).

mu = 1000;

m = 'demo4_van_der_pol';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);

% Signal flow left to right: x2' -> x2 -> x1 -> outputs; the right-hand side
% mu*(1 - x1^2)*x2 - x1 is built below and fed back into the first Integrator.
add_block('simulink/Continuous/Integrator', [m '/X2'], 'InitialCondition', '0', ...
    'Position', [300 95 340 135]);
add_block('simulink/Continuous/Integrator', [m '/X1'], 'InitialCondition', '2', ...
    'Position', [400 95 440 135]);
add_block('simulink/Sinks/Out1', [m '/x1'], 'Position', [540 105 570 125]);
add_block('simulink/Sinks/Out1', [m '/x2'], 'Position', [540 35 570 55]);
add_block('simulink/Math Operations/Product', [m '/Square'], 'Inputs', '2', ...
    'Orientation', 'left', 'Position', [400 200 430 230]);
add_block('simulink/Sources/Constant', [m '/One'], 'Value', '1', ...
    'Position', [300 260 330 290]);
add_block('simulink/Math Operations/Sum', [m '/OneMinusSquare'], 'Inputs', '+-', ...
    'Orientation', 'left', 'Position', [250 210 270 250]);
add_block('simulink/Math Operations/Product', [m '/Damping'], 'Inputs', '2', ...
    'Orientation', 'left', 'Position', [190 150 220 190]);
add_block('simulink/Math Operations/Gain', [m '/Mu'], 'Gain', 'mu', ...
    'Orientation', 'left', 'Position', [130 155 160 185]);
add_block('simulink/Math Operations/Sum', [m '/Accel'], 'Inputs', '+-', ...
    'Position', [210 95 230 135]);

add_line(m, 'X2/1', 'X1/1');
add_line(m, 'X1/1', 'x1/1');
add_line(m, 'X2/1', 'x2/1');
add_line(m, 'X1/1', 'Square/1');
add_line(m, 'X1/1', 'Square/2');
add_line(m, 'One/1', 'OneMinusSquare/1');
add_line(m, 'Square/1', 'OneMinusSquare/2');
add_line(m, 'OneMinusSquare/1', 'Damping/1');
add_line(m, 'X2/1', 'Damping/2');
add_line(m, 'Damping/1', 'Mu/1');
add_line(m, 'Mu/1', 'Accel/1');
add_line(m, 'X1/1', 'Accel/2');
add_line(m, 'Accel/1', 'X2/1');

set_param(m, 'Solver', 'ode15s', 'RelTol', '1e-6', 'AbsTol', '1e-8', ...
    'StopTime', '3000', 'SaveFormat', 'Array');

out = sim(m);

% Usage hint: save the model and open it later with load_system.
% save_system(m, fullfile(tempdir, 'demo4_van_der_pol'));
