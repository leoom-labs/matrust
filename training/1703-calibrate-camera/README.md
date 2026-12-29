# Calibrate a camera

Find out how a camera draws the world, from photos of a board.

[Watch the video](https://matrust.dev/course/1703-calibrate-camera/) (1:23)

## Files

You begin with an empty folder. [finish](finish/) shows what you have at the end.

## Steps

1. **Can we trust a distance in a photo?**

   The rover should tell how long a crack is. But a photo only holds pixels, and every lens bends the picture a little. So the camera has to be measured first, which is called calibration.

2. **A board with known squares**

   For practice we load the sample data of the app. It shows a checkerboard, because the corners of its squares are easy to find. There are ten pictures of it from different sides, all drawn by the program.

3. **Say how large a square is**

   One square is 25 millimetres wide. This number is the only link to real lengths, so measure your own board with care.

4. **Find the corners and calculate**

   Calibrate looks for the corners in every picture and then works out the camera. All ten pictures could be used.

5. **Read the camera**

   The focal length says how strongly the lens enlarges, here about 800 pixels. The radial numbers describe the distortion, that's how far straight lines are bent.

6. **How good is it?**

   Now every corner goes back into the picture, where this camera would see it. The distance to the real corner is the reprojection error. On average it's a tenth of a pixel, and anything below half a pixel is usually fine.

7. **Compare the pictures**

   One bar stands for one picture. The first and the last board fit worst, so we look there next.

8. **Save plain numbers**

   Export the result, then save the focal length, the centre and the distortion. These few numbers describe the whole camera.
