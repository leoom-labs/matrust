classdef BlockData < handle
  % One port, dialog parameter, work vector or state vector of a Level-2
  % MATLAB S-Function block (MatRust runtime object).
  properties
    Data = []
    Dimensions = -1
    DatatypeID = 0
    Datatype = 'double'
    Complexity = 'Real'
    SamplingMode = 'Sample'
    DirectFeedthrough = true
    Overwritable = false
    DimensionsMode = 'Fixed'
    SampleTime = [-1 0]
    Name = ''
    Usage = 'DWork'
    UsedAsDiscState = false
    Tunable = true
    IsBus = false
    BusMode = 'NonBus'
  end
end
