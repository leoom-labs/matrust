function v = wheel_speed(motor, gear, r)
% v = wheel_speed(motor, gear, r): speed of the rover in m/s, motor speed in rad/s
v = motor/gear*r;
end
