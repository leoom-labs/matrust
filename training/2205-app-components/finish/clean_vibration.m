function y = clean_vibration(x)
% y = clean_vibration(x): takes the mains hum and everything
% above 100 Hz out of a shaking signal with 1000 samples a second
notch = load('notch.mat');
low = load('lowpass.mat');
y = filtfilt(notch.b, notch.a, x);
y = filtfilt(low.b, low.a, y);
end
