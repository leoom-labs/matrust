function km = range_left(time, voltage, current, speed)
% km = range_left(time, voltage, current, speed): how far the rover still gets with this battery
capacity = 240;                         % Wh, a full battery
power = voltage .* current;              % W
minutes = time/60;
used = energy_used(minutes, power);     % Wh
metres = distance(time, speed);
perMetre = used / metres(end);          % Wh for one metre
km = (capacity - used) / perMetre / 1000;
end

function wh = energy_used(minutes, power)
% adds up the energy piece by piece
wh = 0;
for k = 2:numel(power)
    piece = power(k) * (minutes(k) - minutes(k-1));
    wh = wh + piece/3600;
end
end

function metres = distance(time, speed)
% the way after every reading
step = time(2) - time(1);
metres = zeros(size(speed));
for k = 1:numel(speed)
    metres(k) = sum(speed(1:k)) * step;
end
end
