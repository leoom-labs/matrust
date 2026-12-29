function [wh, ah] = energy(time, voltage, current)
% [wh, ah] = energy(time, voltage, current): energy in watt-hours and charge in ampere-hours, time in seconds
wh = trapz(time, voltage.*current)/3600;
ah = trapz(time, current)/3600;
end

