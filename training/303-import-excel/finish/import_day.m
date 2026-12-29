% Import Tool (MatRust app), generated 2026-12-28 00:07 UTC.
% Running this script reproduces the app's result.
opts = detectImportOptions('/home/demo/rover/drives.xlsx', 'Sheet', 'day2');
opts.DataRange = '2:36';
drives = readtimetable('/home/demo/rover/drives.xlsx', opts);
clear opts
