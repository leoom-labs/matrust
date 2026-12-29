% motor.m: the drive of the rover as a system, motor voltage in, speed in m/s out
K = 0.115; R = 4.5; L = 4.5e-3; J = 5.8e-4; r = 0.06; gear = 10;
motor = tf(r/(K*gear), [L*J/K^2, R*J/K^2, 1]);              % the empty rover
Jload = J + 10/2*(r/gear)^2;                                % 10 kg more, half of it for each motor
loaded = tf(r/(K*gear), [L*Jload/K^2, R*Jload/K^2, 1]);
