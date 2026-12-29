% energy_loop.m: the energy of the drive, row by row
d = load('drive.mat');
total = 0;
for k = 2:numel(d.time)
    before = d.voltage(k-1)*d.current(k-1);
    now    = d.voltage(k)*d.current(k);
    total  = total + (before + now)/2*(d.time(k) - d.time(k-1));
end
wh = total/3600
