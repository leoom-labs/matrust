% Morphology and region analysis: binarize, clean, label, and measure synthetic disks.

[X, Y] = meshgrid(1:64, 1:64);
I = 0.1 * ones(64, 64);
I((X - 18).^2 + (Y - 20).^2 <= 7^2) = 0.85;
I((X - 44).^2 + (Y - 22).^2 <= 5^2) = 0.75;
I((X - 32).^2 + (Y - 48).^2 <= 6^2) = 0.90;

% Add small isolated specks that morphological cleaning will remove.
I(5:6, 5:6) = 0.90;
I(58, 10) = 0.90;

% Threshold, remove small components, fill holes, and smooth boundaries.
bw = imbinarize(I);
bw = bwareaopen(bw, 10);
bw = imfill(bw, 'holes');
se = strel('disk', 1);
bw = imopen(bw, se);

% Label connected components and measure region properties.
cc = bwconncomp(bw);
L = bwlabel(bw);
stats = regionprops('table', cc, 'Area', 'Centroid', 'EquivDiameter');
n_regions = cc.NumObjects;
total_area = sum(stats.Area);
fprintf('Regions=%d, TotalArea=%d\n', n_regions, total_area);

% Visualize the synthetic input and labeled regions with centroids overlaid.
figure;
subplot(1, 2, 1);
imshow(I);
title('Synthetic Disks');

subplot(1, 2, 2);
imshow(label2rgb(L));
hold on;
c = stats.Centroid;
plot(c(:, 1), c(:, 2), 'k+', 'MarkerSize', 8, 'LineWidth', 1.5);
title('Labeled Regions & Centroids');
