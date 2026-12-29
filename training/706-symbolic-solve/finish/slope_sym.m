% slope_sym.m: the force on a slope, as a formula
syms m g a F0                   % mass, gravity, angle, force to roll
down = m*g*sin(a)               % pulls the rover back
press = m*g*cos(a)              % presses it on the ground
force = down + F0               % what the motors must give
steeper = diff(force, a)        % how fast it grows with the angle

syms Fmax                       % the most the motors can give
steepest = solve(force == Fmax, a)
