% Color spaces and segmentation: RGB to Lab/HSV, k-means, superpixels, and watershed.

[X, Y] = meshgrid(1:64, 1:64);
RGB = 0.15 * ones(64, 64, 3);
m1 = (X - 20).^2 + (Y - 22).^2 <= 10^2;
m2 = (X - 44).^2 + (Y - 22).^2 <= 10^2;
m3 = (X - 32).^2 + (Y - 46).^2 <= 10^2;
RGB(:, :, 1) = RGB(:, :, 1) + 0.8 * m1;
RGB(:, :, 2) = RGB(:, :, 2) + 0.8 * m2;
RGB(:, :, 3) = RGB(:, :, 3) + 0.8 * m3;

% Convert to Lab and HSV color spaces.
Lab = rgb2lab(RGB);
HSV = rgb2hsv(RGB);

% Cluster in Lab space and compute SLIC superpixels.
rng(11);
[L_km, centers] = imsegkmeans(single(Lab), 4);
[L_sp, n_sp] = superpixels(RGB, 24);

% Separate two overlapping disks with a distance-transform watershed.
bw_overlap = ((X - 24).^2 + (Y - 32).^2 <= 10^2) | ((X - 40).^2 + (Y - 32).^2 <= 10^2);
D = -bwdist(~bw_overlap);
L_ws = watershed(D);
L_ws(~bw_overlap) = 0;

km_labels = numel(unique(L_km));
ws_regions = max(L_ws(:));
fprintf('K-means clusters=%d, superpixels=%d, watershed regions=%d, maxV=%.2f\n', ...
    km_labels, n_sp, ws_regions, max(HSV(:)));

% Overlay segmentation results on the RGB image.
figure;
subplot(1, 3, 1);
imshow(RGB);
title('Synthetic RGB');

subplot(1, 3, 2);
imshow(labeloverlay(RGB, L_km));
title('Lab K-Means');

subplot(1, 3, 3);
imshow(labeloverlay(RGB, L_ws));
title('Watershed Overlay');
