% Demo 1: bouncing ball (zero crossing + Integrator reset through the state port).
%
% Shows: a ball dropped from h0 = 10 m (v0 = 0) under gravity g = 9.81 m/s^2 that
% bounces with coefficient of restitution 0.8. The velocity Integrator V is reset
% when the position falls to zero (falling reset driven by the state port of the
% position Integrator P); its new value comes through the external initial
% condition port: -0.8 times the state of V just before the reset (state port of V
% through a Gain). The solver locates each impact as a zero crossing.
%
% Reference: analytic impact times t1 = sqrt(2*h0/g), t(k+1) = t(k) + 2*0.8^k*v1/g
% with v1 = g*t1, cross-checked with SciPy solve_ivp (RK45, rtol = atol = 1e-12, a
% terminal event per bounce): tool/refs/blocksim/demos_ref.py, values in
% tests/fixtures/blocksim/demos_ref.txt. Four impacts fall within the 8 s run.
%
% Run: matrust examples/blocksim/demo1_bouncing_ball.m   (or run it from the
% console). Afterwards `out` holds the results: out.tout, out.yout (columns:
% position, velocity) and the To Workspace logs out.position and out.velocity.

g = 9.81;            % gravity (m/s^2)
h0 = 10;             % initial height (m)
restitution = 0.8;   % coefficient of restitution

m = 'demo1_bouncing_ball';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);

% Signal flow left to right: gravity -> velocity -> position -> outputs.
add_block('simulink/Sources/Constant', [m '/Gravity'], 'Value', '-g', ...
    'Position', [40 95 80 125]);
add_block('simulink/Continuous/Integrator', [m '/Velocity'], ...
    'ExternalReset', 'falling', 'InitialConditionSource', 'external', ...
    'ShowStatePort', 'on', 'Position', [160 80 200 160]);
add_block('simulink/Continuous/Integrator', [m '/Position'], ...
    'InitialCondition', 'h0', 'ShowStatePort', 'on', ...
    'Position', [300 95 340 135]);
add_block('simulink/Math Operations/Gain', [m '/Bounce'], 'Gain', '-restitution', ...
    'Position', [160 210 200 240]);
add_block('simulink/Sinks/Out1', [m '/Pos'], 'Position', [460 100 490 120]);
add_block('simulink/Sinks/Out1', [m '/Vel'], 'Position', [460 160 490 180]);
add_block('simulink/Sinks/To Workspace', [m '/LogPosition'], ...
    'VariableName', 'position', 'Position', [440 30 510 60]);
add_block('simulink/Sinks/To Workspace', [m '/LogVelocity'], ...
    'VariableName', 'velocity', 'Position', [440 220 510 250]);

add_line(m, 'Gravity/1', 'Velocity/1');
add_line(m, 'Velocity/1', 'Position/1');
add_line(m, 'Position/1', 'Pos/1');
add_line(m, 'Velocity/1', 'Vel/1');
add_line(m, 'Position/1', 'LogPosition/1');
add_line(m, 'Velocity/1', 'LogVelocity/1');
% Reset when the position falls through zero; the new velocity is -0.8 times
% the velocity at impact (both through state ports, so no algebraic loop). At
% t = 0 the state is 0, so the external initial condition gives v0 = 0.
add_line(m, 'Position/State', 'Velocity/2');
add_line(m, 'Velocity/State', 'Bounce/1');
add_line(m, 'Bounce/1', 'Velocity/3');

set_param(m, 'Solver', 'ode45', 'RelTol', '1e-8', 'StopTime', '8', ...
    'SaveFormat', 'Array');

out = sim(m);

% Usage hint: save the model and open it later with load_system.
% save_system(m, fullfile(tempdir, 'demo1_bouncing_ball'));
