% plot_range.m: how far the rover gets, for every speed and load
[km, speeds, loads] = range_map(23);
figure(1); surf(speeds, loads, km)
xlabel('Speed (m/s)'); ylabel('Load (kg)'); zlabel('Range (km)')
colorbar; colormap(parula)

figure(2); contourf(speeds, loads, km, 6:2:20); colorbar
xlabel('Speed (m/s)'); ylabel('Load (kg)'); title('Range (km)')
