% slope_sym.m: the force on a slope, as a formula
syms m g a F0                   % mass, gravity, angle, force to roll
down = m*g*sin(a)               % pulls the rover back
press = m*g*cos(a)              % presses it on the ground
