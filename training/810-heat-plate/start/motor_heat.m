% Solve ODE (MatRust app), generated 2026-12-28 10:13 UTC.
% Running this script reproduces the app's result.
f = @(t, y) [(9 - 4.5*y(1))/0.0045; (4.5*y(1)^2 - 0.4*(y(2)-20))/120];
[t, y] = ode15s(f, 0:10:1200, [0 20]);
plot(t, y)
xlabel('t')
legend('y1', 'y2')
temperature = y(end, 2)          % degrees C
heat = 0.4*(temperature - 20)    % W into the plate