% How long does the start take with a load?
carry = 0:5:30;                      % kg
start = zeros(1, 7);
load_system('drive')

for k = 1:7
    set_param('drive/Motor', 'load', num2str(carry(k)))
    out = sim('drive');
    v = out.logsout.get('speed').Values;
    start(k) = v.Time(find(v.Data > 0.8, 1));
end

plot(carry, start, 'o-'), grid on
xlabel('Load in kg'), ylabel('Time to 0.8 m/s in s')
