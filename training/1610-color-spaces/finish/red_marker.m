% Color Thresholder (MatRust app), generated 2026-12-28 07:01 UTC.
% Running this script reproduces the app's result.
function [BW, maskedRGBImage] = createMask(RGB)
% Colour limits apply to im2double RGB; Lab uses D65 sRGB.
if ~any(strcmp(class(RGB), {'uint8', 'uint16', 'single', 'double', 'logical'})) || ~isreal(RGB)
error('Color Thresholder: unsupported RGB image class');
end
if ndims(RGB) ~= 3 || size(RGB,3) ~= 3 || isempty(RGB)
error('Color Thresholder: an M-by-N-by-3 RGB image is required; gray input is not RGB');
end
if numel(RGB) > 50331648
error('Color Thresholder: %d-by-%d-by-3 image has %d elements, above the limit of 50331648', size(RGB,1), size(RGB,2), numel(RGB));
end
I = im2double(RGB);
for channel = 1:3
plane = I(:,:,channel);
if any(any(~isfinite(plane))) || any(any(plane < 0)) || any(any(plane > 1))
error('Color Thresholder: floating RGB values must be finite and in [0,1]');
end
end
I = rgb2hsv(I);
channel1Min = 0.95; channel1Max = 0.05;
channel2Min = 0.5; channel2Max = 1;
channel3Min = 0; channel3Max = 1;
BW = (I(:,:,1) >= channel1Min | I(:,:,1) <= channel1Max) & (I(:,:,2) >= channel2Min & I(:,:,2) <= channel2Max) & (I(:,:,3) >= channel3Min & I(:,:,3) <= channel3Max);
clear I;
maskedRGBImage = RGB;
background = 0;
for channel = 1:3
    plane = RGB(:,:,channel);
    plane(~BW) = background;
    maskedRGBImage(:,:,channel) = plane;
end
end
