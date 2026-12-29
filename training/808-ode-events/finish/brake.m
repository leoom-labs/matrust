% Solve ODE (MatRust app), generated 2026-12-28 11:12 UTC.
% Running this script reproduces the app's result.
mu = 1;
f = @(t, y) [y(2); -1.5];
opts = odeset('Events', @zeroCrossing);
[t, y, te, ye, ie] = ode113(f, 0:0.02:2, [0 1.25], opts);
plot(t, y)
xlabel('t')
legend('y1', 'y2', 'AutoUpdate', 'off')
hold on
plot(repmat(te, 1, size(ye, 2)), ye, 'o')
hold off

function [value, isterminal, direction] = zeroCrossing(t, y)
% An event is a zero of value.
value = y(2);
isterminal = 1;
direction = -1;
end
