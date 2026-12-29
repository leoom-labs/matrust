# Improve a calibration

Remove the worst picture, straighten a photo, see the camera.

[Watch the video](https://matrust.dev/course/1704-camera-errors/) (1:22)

## Files

You begin with an empty folder. [finish](finish/) shows what you have at the end.

## Steps

1. **One picture fits worse than the others**

   The camera of the rover is calibrated with ten pictures of a checkerboard. Most errors are small, but one bar is twice as high as the average.

2. **Go to that picture**

   Click the bar, and the picture opens. The circles are the corners that were found, the crosses are where the camera model puts them.

3. **Remove it and calculate again**

   Remove takes the picture off the list, the file stays. After Calibrate the average error is lower, and the distortion comes closer to the true values of this sample.

4. **Undo the bend of the lens**

   Now choose a board that reaches the edge. Show Undistorted removes what the lens has bent.

5. **Watch the corner of the board**

   In the middle nearly nothing moves, near the edge it's several pixels. That's why a length at the edge of a raw photo is wrong.

6. **See where the boards stood**

   Show extrinsics draws the boards in front of the camera. Extrinsics are the place and the angle of each board. A board that floats alone in a strange spot would be a mistake.

7. **Save the better camera**

   Export once more and save the new numbers over the old ones.

8. **Don't remove too much**

   Nine boards from different angles are still enough. Take out one bad picture, not every bar that's above the line, because the camera needs many views.
