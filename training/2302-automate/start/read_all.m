% read_all.m: the mean speed of every file in the folder logs. A broken file does not stop the others
files = dir('logs/*.csv');
for k = 1:numel(files)
    name = files(k).name;
    try
        log = readtable(fullfile('logs', name));
        fprintf('%-16s %.2f m/s\n', name, mean(log.speed));
    catch problem
        fprintf('%-16s skipped: %s\n', name, problem.message);
    end
end
