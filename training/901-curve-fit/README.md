# Fit a curve to measurements

Turn 46 readings into three numbers that you can work with.

[Watch the video](https://matrust.dev/course/901-curve-fit/) (1:27)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **After a climb the motor is hot**

   After a steep climb the rover's motor needs a rest. The log holds its temperature for 90 minutes, from 68 degrees down to about 21. How long should it stand still?

2. **Ctrl+K opens the Curve Fitter**

   Type "curve" and press Enter. The x axis gets the minutes of the log, the y axis gets the temperature.

3. **A cooling motor needs an exponential**

   Cooling slows down as the motor gets closer to the air around it. That's an exponential, the second type in the list. With one term it runs towards zero degrees and misses the end.

4. **Two terms: the air and the motor**

   Two terms follow the log. One of them is the air around the motor, the other is the extra heat of the motor.

5. **Hold the air constant with two limits**

   The air doesn't change in these 90 minutes, so b, its rate, has to be zero. Type 0 as the lower limit of b and again as the upper limit, and it can't move.

6. **Read the coefficients**

   Now every number means something. The air has 21 degrees, the motor starts 47 above it, and d says how fast that goes away.

7. **Turn the rate into minutes**

   Export puts the fit into the Workspace, under the name fittedmodel. One divided by the rate gives the time constant, 17 minutes.

8. **Three time constants are enough**

   Save the three numbers. After three times 17 minutes only 5 percent of the extra heat is left, so a rest of 50 minutes will do.
