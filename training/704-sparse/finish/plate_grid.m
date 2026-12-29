% plate_grid.m: how the motor heats its mounting plate, on a grid of n by n points
n = 100;
e = ones(n, 1);
T = spdiags([-e 2*e -e], -1:1, n, n);         % one row of points and its neighbours
A = kron(speye(n), T) + kron(T, speye(n));    % the plate, its edge as cool as the hall

motor = zeros(n);                             % the motor covers this part
motor(round(.5*n):round(.7*n), round(.25*n):round(.45*n)) = 1;
watt = 20*motor/sum(motor(:));                % 20 W in all

rise = A\watt(:)/0.6;                         % degrees above the hall, 3 mm of aluminium
figure; imagesc(reshape(rise, n, n)); axis image; colorbar