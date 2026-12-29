# Connect a slider to a plot

Drag a slider through a log and read the value at any moment.

[Watch the video](https://matrust.dev/course/2203-app-slider-plot/) (1:29)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two hours at once, but no single moment**

   The dashboard draws the whole drive, but I can't ask how fast the rover was at one moment. A slider under the plot can choose it.

2. **Put a slider into the free row**

   It goes into the last row. I call it TimeSlider, and it takes the first three columns. The limits are 0 and 120, because the drive takes 120 minutes. Beside it I've put a second label, for the value.

3. **React while the handle moves**

   ValueChangingFcn runs again and again while someone drags the handle. Code opens the empty function.

4. **Draw the curve and the moment**

   The drive will wait in UserData, a free place for data that every component has. event dot Value is where the handle stands. So we draw the curve, and xline puts a red line there.

5. **Write the value beside the slider**

   interp1 looks for the reading nearest to that moment, and sprintf puts it into the label, with two decimals.

6. **Let the button keep the drive**

   A variable in a callback is gone when the callback ends. So the button stores the drive in UserData, and leaves the drawing to the slider's function. It hands over the slider, because that has a Value too.

7. **Load the drive again**

   I run the app and load the drive, as before. This time, the button passes the work on to the slider's function. The curve is back, now with a red line at zero.

8. **Drag through the drive**

   Take the handle and drag it. The line follows. At 105 minutes, on the hill, the rover still does 0.89 metres per second.
