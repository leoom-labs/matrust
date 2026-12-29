% Solve ODE (MatRust app), generated 2026-12-28 10:56 UTC.
% Running this script reproduces the app's result.
vmax = 1.25;
T = 0.2;
f = @(t, y) (vmax - y(1))/T;
[t, y] = ode45(f, [0 1], 0);
plot(t, y)
xlabel('t')
legend('y1')
