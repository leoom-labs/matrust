% Image filtering workflow: noise injection, denoising, sharpening, and edge detection.
% Uses a synthetic Shepp-Logan phantom so all metrics are self-contained.

I = phantom(64);
rng(11);

% Add salt & pepper noise, then denoise with median, Gaussian, and Wiener filters.
In = imnoise(I, 'salt & pepper', 0.04);
Im = medfilt2(In, [3 3]);
Ig = imgaussfilt(In, 0.8);
Iw = wiener2(In, [3 3]);

% Sharpen the median-filtered result and extract Sobel edges.
Is = imsharpen(Im, 'Radius', 1.2, 'Amount', 0.8);
E = edge(Im, 'sobel');
E_clean = edge(I, 'sobel');

% Evaluate image quality and edge counts.
p_noisy = psnr(In, I);
p_med = psnr(Im, I);
s_med = ssim(Im, I);
edge_count = nnz(E);
clean_edge_count = nnz(E_clean);
fprintf('PSNR noisy=%.2f dB, median=%.2f dB, SSIM=%.4f, edges=%d (clean=%d)\n', ...
    p_noisy, p_med, s_med, edge_count, clean_edge_count);

% Display the original, noisy, sharpened, and edge images in one figure.
figure;
subplot(2, 2, 1);
imshow(I);
title('Original Phantom');

subplot(2, 2, 2);
imshow(In);
title('Salt & Pepper Noise');

subplot(2, 2, 3);
imshow(Is);
title('Median + Sharpened');

subplot(2, 2, 4);
imshow(E);
title('Sobel Edges');
