% energy_columns.m: the same with whole columns
d = load('drive.mat');
wh = trapz(d.time, d.voltage.*d.current)/3600
