% distance.m: how far the rover drove, from its speed
load('drive.mat')
step = 10;                 % seconds between two readings

km = cumsum(speed)*step/1000;
km(end)
plot(time/60, km, 'LineWidth', 1.5)
xlabel('Time (min)'); ylabel('Distance (km)'); grid on
