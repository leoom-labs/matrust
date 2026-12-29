% read_all.m: the mean speed of every file in the folder logs.
files = dir('logs/*.csv');
for k = 1:numel(files)
    name = files(k).name;
    log = readtable(fullfile('logs', name));
    fprintf('%-16s %.2f m/s\n', name, mean(log.speed));
end
