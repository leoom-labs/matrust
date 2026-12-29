function out = batch_contrast(image)
% Stretch the intensities to the full range (1 % saturated at each end).
if size(image, 3) == 3
    out = imadjust(image, stretchlim(image));
else
    out = imadjust(image);
end
end

