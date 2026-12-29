% Solve ODE (MatRust app), generated 2026-12-28 11:05 UTC.
% Running this script reproduces the app's result.
% x'' = -(k*x + c*x')/m as a first-order system: y(1) = x, y(2) = x'
m = 6.7;
k = 3000;
c = 200;
f = @(t, y) [y(2); -(k*y(1) + c*y(2))/m];
[t, y] = ode45(f, [0 1], [2 0]);
plot(t, y)
xlabel('t')
legend('x', 'x''')
