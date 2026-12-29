raw = struct2table(load('drive-raw.mat'));
raw.time = seconds(raw.time); raw = table2timetable(raw);
% Data Cleaner (MatRust app), generated 2026-12-28 04:23 UTC.
% Running this script reproduces the app's result.
% Clean raw (3595 rows, 6 variables), one statement per step.
cleanedData = raw;
cleanedData = fillmissing(cleanedData, 'linear', 'DataVariables', {'speed'});
cleanedData = fillmissing(cleanedData, 'previous', 'DataVariables', {'temperature'});
cleanedData = filloutliers(cleanedData, 'linear', 'movmedian', seconds(30), 'ThresholdFactor', 20, 'DataVariables', {'current'});
cleanedData{:, {'current'}} = smoothdata(cleanedData{:, {'current'}}, 1, 'movmean', 3);
cleanedData = retime(cleanedData, (cleanedData.Properties.RowTimes(1):seconds(10):cleanedData.Properties.RowTimes(end))', 'linear');
clean = timetable2table(cleanedData); clean.time = seconds(clean.time);
s = table2struct(clean, 'ToScalar', true); save('drive.mat', '-struct', 's')
