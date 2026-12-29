% report.m: cleans the last drive and prints its numbers
clean_drive
d = load('drive.mat');
[wh, ah] = energy(d.time, d.voltage, d.current);
km = trapz(d.time, d.speed)/1000;
fprintf('Drive    %.0f min, %.2f km\n', d.time(end)/60, km);
fprintf('Energy   %.1f Wh, %.2f Ah\n', wh, ah);
fprintf('Per km   %.1f Wh\n', wh/km);
plot_drive
