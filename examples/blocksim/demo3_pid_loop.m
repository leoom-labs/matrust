% Demo 3: PID loop on a second-order plant.
%
% Shows: a unit setpoint step (0 -> 1 at t = 0) into a unity negative feedback
% loop with a PID Controller (parallel form, P = 10, I = 5, D = 1, filter
% coefficient N = 100) driving the plant 1/(s^2 + 3 s + 2) (Transfer Fcn). A To
% Workspace block with sample time 0.5 logs y every 0.5 s; its sample hits make
% the variable-step solver land exactly on those times.
%
% Reference: closed-loop transfer function T = C*G/(1 + C*G) with
% C(s) = P + I/s + D*N*s/(s + N), i.e.
% T(s) = (110 s^2 + 1005 s + 500)/(s^4 + 103 s^3 + 412 s^2 + 1205 s + 500),
% step response by partial fractions cross-checked with SciPy signal.step on a
% 1e-5 grid; peak overshoot 7.1386 % and 2 % settling time 3.0321 s:
% tool/refs/blocksim/demos_ref.py, values in tests/fixtures/blocksim/demos_ref.txt.
%
% Run: matrust examples/blocksim/demo3_pid_loop.m   (or run it from the console).
% Afterwards `out` holds out.tout, out.yout (columns: y, u) and the 0.5-s
% samples of y in out.y_sampled (a timeseries).

Kp = 10; Ki = 5; Kd = 1; Nf = 100;   % PID gains and derivative filter coefficient
plant_num = 1;
plant_den = [1 3 2];

m = 'demo3_pid_loop';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);

% Signal flow left to right: setpoint -> error -> PID -> plant -> output; the
% measured output feeds back into the error sum.
add_block('simulink/Sources/Step', [m '/Setpoint'], 'Time', '0', 'Before', '0', ...
    'After', '1', 'Position', [30 95 60 125]);
add_block('simulink/Math Operations/Sum', [m '/Error'], 'Inputs', '|+-', ...
    'Position', [110 100 130 120]);
add_block('simulink/Continuous/PID Controller', [m '/PID'], 'Form', 'Parallel', ...
    'P', 'Kp', 'I', 'Ki', 'D', 'Kd', 'N', 'Nf', 'Position', [180 90 240 130]);
add_block('simulink/Continuous/Transfer Fcn', [m '/Plant'], ...
    'Numerator', 'plant_num', 'Denominator', 'plant_den', ...
    'Position', [290 90 370 130]);
add_block('simulink/Sinks/Out1', [m '/y'], 'Position', [470 100 500 120]);
add_block('simulink/Sinks/Out1', [m '/u'], 'Position', [470 30 500 50]);
add_block('simulink/Sinks/To Workspace', [m '/LogY'], ...
    'VariableName', 'y_sampled', 'SampleTime', '0.5', 'Position', [450 160 520 190]);

add_line(m, 'Setpoint/1', 'Error/1');
add_line(m, 'Error/1', 'PID/1');
add_line(m, 'PID/1', 'Plant/1');
add_line(m, 'Plant/1', 'y/1');
add_line(m, 'PID/1', 'u/1');
add_line(m, 'Plant/1', 'LogY/1');
add_line(m, 'Plant/1', 'Error/2');

set_param(m, 'Solver', 'ode45', 'RelTol', '1e-8', 'StopTime', '10', ...
    'SaveFormat', 'Array');

out = sim(m);

% Usage hint: save the model and open it later with load_system.
% save_system(m, fullfile(tempdir, 'demo3_pid_loop'));
