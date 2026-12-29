# Draw a smooth curve through points

The Spline Tool turns 8 way points into one smooth route.

[Watch the video](https://matrust.dev/course/708-splines/) (1:09)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Eight points, one route**

   The rover has to pass these eight points. Straight lines give a sharp corner at every point. We want one smooth curve instead.

2. **Open the Spline Tool**

   Ctrl+K opens the search. Type "spline" and press Enter. The tool finds our x and y, and draws a smooth curve through every point.

3. **Look at the slope**

   The first derivative shows how steep the route is. At the start it's below zero, so the rover would first turn away from the next point.

4. **Choose both ends**

   Under End conditions we pick End slopes. Both are zero, so the rover starts and arrives straight ahead.

5. **Check the slope again**

   Now the slope is zero at the start, and zero again at the end. The steepest place has a slope of 1.2. That's an angle of 50 degrees.

6. **Keep the route**

   We name the curve "route" and its values route_y, and export both to the workspace.

7. **Ask for any point**

   ppval reads the curve at any x, for example at 20 metres. There the rover is at 2.7 metres. We save the route, because later it has to follow it.
