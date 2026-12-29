% plan.m: the first test drive, one speed for every 2 seconds
t = 0:2:36;                      % s
up = linspace(0, 0.7, 5);        % speed up, m/s
go = 0.7*ones(1, 4);             % drive to the plate
stand = zeros(1, 5);             % look at it
speed = [up go flip(up) stand];

planned = [t; speed]';           % one row for every moment
plot(t, speed, '.-', 'LineWidth', 1.5, 'MarkerSize', 14)
xlabel('Time (s)'); ylabel('Speed (m/s)'); grid on
title('Plan for the first test drive')
