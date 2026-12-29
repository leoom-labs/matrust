% wheel_load.m: how much each wheel carries on a flat floor
parts = [20; 6; 4];             % kg: frame, battery, mast
ahead = [0; -0.10; 0.20];       % m in front of the middle
left = [0; 0; 0.10];            % m to the left of the middle

% one column for each wheel: front left, front right, rear left, rear right
A = [1     1     1     1        % together they carry everything
     0.25  0.25 -0.25 -0.25     % it doesn't tip forwards
     0.20 -0.20  0.20 -0.20     % it doesn't tip sideways
     1    -1    -1     1];      % flat floor: both diagonals carry the same
b = [sum(parts); sum(parts.*ahead); sum(parts.*left); 0];

carry = A\b                     % kg on each wheel