classdef MSFcnRunTimeBlock < handle
  % The 'block' argument of a Level-2 MATLAB S-Function (MatRust runtime
  % object): setup properties, ports, dialog parameters, work vectors,
  % states and the registered block methods.
  properties
    NumInputPorts = 1
    NumOutputPorts = 1
    NumDialogPrms = 0
    DialogPrmsTunable = {}
    NumContStates = 0
    NumDworks = 0
    NumRuntimePrms = 0
    SampleTimes = [-1 0]
    SimStateCompliance = 'DefaultSimState'
    OperatingPointCompliance = 'Default'
    AllowSignalsWithMoreThan2D = false
    CurrentTime = 0
    BlockHandle = -1
    ContStates
    Derivatives
    MatRustIn = {}
    MatRustOut = {}
    MatRustPrm = {}
    MatRustDwork = {}
    MatRustMethods = struct()
    MatRustMajor = true
  end
  methods
    function obj = MSFcnRunTimeBlock()
      obj.ContStates = Simulink.BlockData();
      obj.Derivatives = Simulink.BlockData();
    end
    function p = InputPort(obj, k)
      obj.matrustIndex(k, obj.NumInputPorts, 'input port');
      while numel(obj.MatRustIn) < k
        obj.MatRustIn{end+1} = Simulink.BlockData();
      end
      p = obj.MatRustIn{k};
    end
    function p = OutputPort(obj, k)
      obj.matrustIndex(k, obj.NumOutputPorts, 'output port');
      while numel(obj.MatRustOut) < k
        q = Simulink.BlockData();
        q.DirectFeedthrough = false;
        obj.MatRustOut{end+1} = q;
      end
      p = obj.MatRustOut{k};
    end
    function p = Dwork(obj, k)
      obj.matrustIndex(k, obj.NumDworks, 'work vector (Dwork)');
      while numel(obj.MatRustDwork) < k
        q = Simulink.BlockData();
        q.Dimensions = 1;
        obj.MatRustDwork{end+1} = q;
      end
      p = obj.MatRustDwork{k};
    end
    function p = DialogPrm(obj, k)
      obj.matrustIndex(k, numel(obj.MatRustPrm), 'dialog parameter');
      p = obj.MatRustPrm{k};
    end
    function tf = IsMajorTimeStep(obj)
      tf = obj.MatRustMajor;
    end
    function RegBlockMethod(obj, name, fh)
      if ~ischar(name) && ~isstring(name)
        error('MatRust:MSFcn:method', 'RegBlockMethod: the method name must be text.');
      end
      if ~isa(fh, 'function_handle')
        error('MatRust:MSFcn:method', 'RegBlockMethod: the method ''%s'' must be a function handle.', char(name));
      end
      obj.MatRustMethods.(char(name)) = fh;
    end
    function SetPreCompInpPortInfoToDynamic(obj)
      for k = 1:obj.NumInputPorts
        p = obj.InputPort(k);
        p.Dimensions = -1; p.DatatypeID = -1; p.Complexity = 'Inherited'; p.SamplingMode = 'Inherited';
      end
    end
    function SetPreCompOutPortInfoToDynamic(obj)
      for k = 1:obj.NumOutputPorts
        p = obj.OutputPort(k);
        p.Dimensions = -1; p.DatatypeID = -1; p.Complexity = 'Inherited'; p.SamplingMode = 'Inherited';
      end
    end
    function SetPreCompPortInfoToDefaults(obj)
      for k = 1:obj.NumInputPorts
        p = obj.InputPort(k);
        p.Dimensions = 1; p.DatatypeID = 0; p.Complexity = 'Real'; p.SamplingMode = 'Sample';
      end
      for k = 1:obj.NumOutputPorts
        p = obj.OutputPort(k);
        p.Dimensions = 1; p.DatatypeID = 0; p.Complexity = 'Real'; p.SamplingMode = 'Sample';
      end
    end
    function SetAccelRunOnTLC(obj, varargin)
    end
    function SetSimViewingDevice(obj, varargin)
    end
    function AutoRegRuntimePrms(obj, varargin)
    end
    function AutoUpdateRuntimePrms(obj, varargin)
    end
    function tf = matrustHas(obj, name)
      tf = isfield(obj.MatRustMethods, name);
    end
    function matrustRun(obj, name, varargin)
      if isfield(obj.MatRustMethods, name)
        fh = obj.MatRustMethods.(name);
        fh(obj, varargin{:});
      end
    end
    function matrustIndex(obj, k, n, what)
      if ~isnumeric(k) || ~isscalar(k) || k ~= fix(k) || k < 1 || k > n
        error('MatRust:MSFcn:index', 'The block has %d %s(s); index %s is out of range.', n, what, mat2str(k));
      end
    end
  end
end
