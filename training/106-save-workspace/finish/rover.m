% rover.m: the numbers of our inspection rover
mass = 30;                      % kg
r = 0.06;                       % radius of a wheel, m
gear = 10;                      % the motor turns 10 times, the wheel once
battery = 24;                   % V
K = 0.115;                      % motor constant, V s/rad
R = 4.5;                        % resistance of the motor, ohm
L = 4.5e-3;                     % inductance of the motor, H
J = 5.8e-4;                     % inertia for one motor, kg m^2

gain = r/(K*gear);              % m/s for every volt
tau = R*J/K^2;                  % seconds until 63 % of the speed
top = gain*battery              % top speed without a load, m/s

voltage = 0:2:24;
speed = gain*voltage;
plot(voltage, speed, 'LineWidth', 1.5)
xlabel('Voltage (V)'); ylabel('Speed (m/s)'); grid on
title('Speed of the rover')
