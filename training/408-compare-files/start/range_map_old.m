function [km, speeds, loads] = range_map_old(n)
% [km, speeds, loads] = range_map_old(n): how far the rover gets with a full battery, for n speeds and 21 loads
speeds = linspace(0.1, 1.2, n);     % m/s
loads = 0:20;                       % kg on top of the rover
km = zeros(numel(loads), n);
for i = 1:n
    column = zeros(numel(loads), 1);
    for j = 1:numel(loads)
        column(j) = 240*3600 / joule_per_metre(speeds(i), loads(j)) / 1000;
    end
    km(:, i) = column;
end
end

function e = joule_per_metre(speed,load)
% 8 W for the computer, then the rolling force, then what grows with the speed
e = 8/speed + 0.02*(30+load)*9.81 + 24*speed;
end
