function brake_rule(block)
% the closer the plate, the slower the rover may drive
setup(block);

function setup(block)
block.NumInputPorts = 1;            % the way that is left
block.NumOutputPorts = 1;           % the speed that is allowed
block.SampleTimes = [0.02 0];       % 50 times a second
block.RegBlockMethod('Outputs', @Outputs);

function Outputs(block)
left = max(block.InputPort(1).Data - 0.2, 0);    % stop 0.2 m before it
block.OutputPort(1).Data = sqrt(2*0.5*left);     % braking: 0.5 m/s^2
