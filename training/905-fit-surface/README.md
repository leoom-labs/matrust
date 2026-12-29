# Fit a surface

Put two inputs and one output into a single formula.

[Watch the video](https://matrust.dev/course/905-fit-surface/) (1:18)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The current depends on two things**

   How much current does the rover draw on a hill? That depends on its speed and on the slope. One curve can't show both, so we need a surface.

2. **Choose x, y and z**

   Speed goes on the x axis, the slope goes on the y axis, and z is the current that we want to know. The first result is a flat plane.

3. **Test the plane**

   It says that the current gets negative at the slow end, and the log never shows that. The residuals bend like a smile, so the plane has the wrong shape.

4. **Give the speed degree 2**

   Something grows faster than a straight line, and that's the speed. Set the degree in x to 2, and the surface can bend along the speed. For the slope, degree 1 is enough.

5. **The pattern is gone**

   Now the residuals have no shape left. The typical error fell from 0.27 to 0.05 amps.

6. **The term that mixes both**

   This coefficient belongs to speed times slope. At 1 m/s each degree costs 0.2 amps, at half the speed only half of that.

7. **Ask the formula**

   Export puts the fit into the Workspace, under the name fittedmodel. Ask it for 1 m/s on a slope of 10 degrees, and it answers 3.7 amps.

8. **Keep the map**

   Save the coefficients with the project. For the next route you can then work out the current before you drive.
