% ROI and display workflow: non-interactive ROIs, masks, regionfill, and montage.

[X, Y] = meshgrid(1:64, 1:64);
I = (X + Y) / 128;
I((X - 32).^2 + (Y - 32).^2 <= 6^2) = 1.0;

% Create non-interactive ROIs on the displayed image and build masks.
figure;
subplot(1, 2, 1);
imshow(I);
hold on;
r_rect = drawrectangle('Position', [8 8 14 14]);
r_circ = drawcircle('Center', [32 32], 'Radius', 7);
r_poly = drawpolygon('Position', [42 42; 56 42; 56 56; 42 56]);

mask_c = createMask(r_circ);
mask_p = createMask(r_poly);
I_filled = regionfill(I, mask_c);

% Overlay ROI boundaries and circle outlines.
visboundaries(mask_p, 'Color', 'g');
viscircles([32 32], 7, 'Color', 'r');
title('ROIs & Boundaries');

% Show fused before/after comparison and a multi-panel montage.
F = imfuse(I, I_filled, 'falsecolor');
subplot(1, 2, 2);
imshow(F);
title('Before vs Regionfill');

figure;
montage({I, I_filled, F}, 'Size', [1 3]);
title('Original / Filled / Fused');

n_circ = nnz(mask_c);
n_poly = nnz(mask_p);
fill_mean = mean(I_filled(mask_c));
fprintf('Circle mask=%d px, Poly mask=%d px, Filled mean=%.4f\n', n_circ, n_poly, fill_mean);
