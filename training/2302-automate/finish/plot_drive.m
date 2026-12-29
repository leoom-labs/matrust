% plot_drive.m: speed, current and voltage of the long drive
d = load('drive.mat');
minutes = d.time/60;
tiledlayout(3, 1)
a = nexttile; plot(minutes, d.speed); ylabel('Speed (m/s)'); grid on
title('The long drive')
b = nexttile; plot(minutes, d.current); ylabel('Current (A)'); grid on
c = nexttile; plot(minutes, d.voltage); ylabel('Battery (V)'); grid on
xlabel('Time (min)')
linkaxes([a b c], 'x')

