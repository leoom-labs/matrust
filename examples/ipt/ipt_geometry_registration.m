% Geometry and registration: transform an asymmetric phantom and register it back.

fixed = phantom(64);
angle_deg = 15;

% Build an affine rotation transform and also test imresize on the reference.
theta = angle_deg * pi / 180;
tform_fwd = affinetform2d([cos(theta) -sin(theta) 0; sin(theta) cos(theta) 0; 0 0 1]);
moving = imrotate(fixed, angle_deg, 'bilinear', 'crop');
half_img = imresize(fixed, 0.5);

% Estimate rigid alignment via phase correlation and warp moving back to fixed.
tform_est = imregcorr(moving, fixed, 'rigid');
registered = imwarp(moving, tform_est, 'OutputView', imref2d(size(fixed)));

recovered_angle = atan2(tform_est.A(2, 1), tform_est.A(1, 1)) * 180 / pi;
p_before = psnr(moving, fixed);
p_after = psnr(registered, fixed);
fprintf('Recovered angle=%.2f deg, PSNR before=%.2f dB, after=%.2f dB, half=%dx%d\n', ...
    recovered_angle, p_before, p_after, size(half_img, 1), size(half_img, 2));

% Compare misaligned and registered pairs side by side.
figure;
subplot(1, 2, 1);
imshowpair(fixed, moving, 'falsecolor');
title('Before Registration');

subplot(1, 2, 2);
imshowpair(fixed, registered, 'falsecolor');
title('After Registration');
