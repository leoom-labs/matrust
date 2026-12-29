% Optimize (MatRust app), generated 2026-12-28 12:59 UTC.
% Running this script reproduces the app's result.
% Minimize a function with fmincon
fun = @(x) 5.76 + 24.3*x + 12/x;
x0 = 1;
lb = 0.8;
ub = 1.25;
nonlcon = @(x) deal(500/x - 600, []);
[solution, objectiveValue, exitflag, output] = fmincon(fun, x0, [], [], [], [], lb, ub, nonlcon);
solution
objectiveValue
