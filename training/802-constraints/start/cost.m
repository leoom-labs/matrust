% Optimize (MatRust app), generated 2026-12-28 04:28 UTC.
% Running this script reproduces the app's result.
% Minimize a function with fminunc
fun = @(x) 5.76 + 24.3*x + 12/x;
x0 = 1;
[solution, objectiveValue, exitflag, output] = fminunc(fun, x0);
solution
objectiveValue
