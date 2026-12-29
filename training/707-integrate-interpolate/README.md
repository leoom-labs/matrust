# Integrate and interpolate data

Add up a measured curve, and read values between its points.

[Watch the video](https://matrust.dev/course/707-integrate-interpolate/) (1:14)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The area under the power**

   How much of the battery did the long drive use? This is the power during those two hours. The area under the curve is the energy.

2. **trapz adds up the area**

   trapz cuts the area into narrow slices and adds them up. The time is in seconds, so we divide by 3600 to get watt-hours. With the current alone we get the charge.

3. **A quarter of the battery**

   We load the log, and call the function with the time, the voltage and the current. The whole drive took 61 watt-hours of energy, or 2.4 amp-hours of charge. That's about a quarter of our battery.

4. **A value between two readings**

   The log has a reading every 10 seconds. And in between? interp1 takes the times, the voltages and the moment we want, second 6345. It draws a straight line between the neighbours, so we get 24.7 volts.

5. **Three ways to fill the gap**

   There are other ways, so let's draw three. "previous" holds the last value until the next one comes. "linear" is the straight line. "spline" bends smoothly through all points.

6. **Smooth isn't always right**

   But look here. The spline swings below every reading around it. For a sudden jump like this one, the straight line is the honest choice.
