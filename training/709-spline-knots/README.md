# Smooth noisy points with a spline

Turn 150 noisy positions into one calm curve.

[Watch the video](https://matrust.dev/course/709-spline-knots/) (1:18)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **150 noisy positions**

   The rover wrote down its position 150 times along the route. It didn't really shake like this. Every position is a little off.

2. **A curve through every point**

   In the Spline Tool the first curve goes through every point. So it shakes as well, and that's no use to us.

3. **Allow a small miss**

   We choose Smoothing with a tolerance. That's how much the curve may miss the points. 0.01 still follows the noise. With 1 the curve is calm.

4. **Or use only a few pieces**

   Least squares does it another way: it joins a few simple pieces, and the joints are called knots. We put them at 10, 20, 25 and 30.

5. **Add a knot**

   The curve runs below the points here, and the residual norm is 2.55. So we add a knot at 15. Now it's 2.19, and the curve fits.

6. **Remove a knot**

   Do we need the one at 25? One click and it's gone, but the number is still 2.19. So we leave it out, because fewer knots make a calmer curve.

7. **Keep the smooth track**

   We name the curve "track" and its values track_y, and export both to the workspace, as with the route. One line saves both in track-smooth.mat, and there it is in the list of files.
