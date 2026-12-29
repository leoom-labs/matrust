function [BW, row] = find_bolts(X)
BW = segmentImage(X);
row.bolts = bwconncomp(BW, 8).NumObjects;
end

function [BW, maskedImage] = segmentImage(X)
% Replays the Image Segmenter steps on a gray or RGB image X. BW is the
% logical mask; maskedImage is X with the pixels outside BW set to 0.
if ~ismember(class(X), {'uint8', 'uint16', 'single', 'double', 'logical'}) || ~(ismatrix(X) || (ndims(X) == 3 && size(X, 3) == 3))
    error('segmentImage: X must be a uint8, uint16, single, double or logical gray (M-by-N) or RGB (M-by-N-by-3) image');
end
if size(X, 3) == 3
    I = rgb2gray(X);
else
    I = X;
end
I = im2double(I);
BW = false(size(I));
% 1. Threshold: adaptive
BW = imbinarize(I, 'adaptive', 'Sensitivity', 0.43, 'ForegroundPolarity', 'bright');
% 2. Clear border objects
BW = imclearborder(BW);
% 3. Remove small objects
BW = bwareaopen(BW, 50);
% 4. Morphology
BW = imclose(BW, strel('disk', 2, 0));
% 5. Morphology
BW = imopen(BW, strel('disk', 22, 0));
maskedImage = X;
maskedImage(repmat(~BW, [1 1 size(X, 3)])) = 0;
end
