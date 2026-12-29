% suspension.m: one corner of the rover, a body and a wheel on springs
body = 6.7;                     % kg, a quarter of the rover without the wheel
wheel = 0.8;                    % kg
spring = 3000;                  % N/m, between body and wheel
tyre = 40000;                   % N/m, between wheel and ground
damper = 60;                    % N s/m, beside the spring

M = [body 0; 0 wheel];
S = [spring -spring; -spring spring+tyre];
[shape, w2] = eig(M\S);
frequency = sort(sqrt(diag(w2)))/(2*pi)     % Hz, the body and the wheel
