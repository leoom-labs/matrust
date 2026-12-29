function loss = mast(p)
% loss = mast(p): mean loss of the radio link in dB, if the mast stands at p(1), p(2) metres in the hall of 40 by 20 metres
left = 14*exp(-((p(1) - 9)^2 + (p(2) - 6)^2)/60);       % free view from the gate
right = 18*exp(-((p(1) - 29)^2 + (p(2) - 13)^2)/40);    % free view between the shelves
loss = 62 - left - right;
end
