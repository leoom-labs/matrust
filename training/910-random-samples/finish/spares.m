% How many rovers need a spare motor within 1000 hours?
load('life-fit.mat')
rng(0)
life = wblrnd(scale, shape, 1000, 2);   % 1000 rovers, two motors each
first = min(life, [], 2);               % the first failure stops a rover
share = mean(first > 1000)

one = 1 - wblcdf(1000, scale, shape)    % one motor, by formula
both = one^2
