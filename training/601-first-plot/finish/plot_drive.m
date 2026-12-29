% plot_drive.m: the speed of the long drive
d = load('drive.mat');
plot(d.time/60, d.speed)
xlabel('Time (min)')
ylabel('Speed (m/s)')
yline(mean(d.speed), 'LineWidth', 2)
legend('speed', 'average')
title('The long drive'); grid on; ylim([0 1.2])
