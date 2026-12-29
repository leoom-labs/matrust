function tones(x, fs)
% tones(x, fs): the strength of every tone in the signal x, measured with fs samples a second
n = numel(x);
w = hann(n);
strength = 2*abs(fft(x(:).*w))/sum(w);
f = (0:n-1)*fs/n;
plot(f, strength, 'LineWidth', 1.5)
xlim([0 100]); ylim([0 1]); grid on
xlabel('Frequency (Hz)'); ylabel('Strength (m/s^2)')
title('What makes the rover shake?')
end
