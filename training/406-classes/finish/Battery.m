classdef Battery < handle
    properties
        charge = 10     % Ah, full
    end
    methods
        function b = use(b, current, seconds)
            b.charge = b.charge - sum(current)*seconds/3600;
        end
    end
end
