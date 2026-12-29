function out = summarize(drives, f)
% out = summarize(drives, f): applies f to the speeds of every drive
out = zeros(1, numel(drives));
for k = 1:numel(drives)
    out(k) = f(drives(k).speed);
end
end
