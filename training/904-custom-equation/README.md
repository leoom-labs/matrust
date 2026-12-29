# Fit your own equation

Get numbers that say something about the battery.

[Watch the video](https://matrust.dev/course/904-custom-equation/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A model instead of a polynomial**

   A polynomial can follow the rover's battery, but its coefficients tell us nothing. We know more than that: the voltage falls slowly, then drops when the battery is nearly empty.

2. **Write that as an equation**

   At the end of the list of fit types there is Custom equation. We type in a full voltage, minus a slow loss, minus a drop that grows towards 9.9 amp hours.

3. **Every other name is a coefficient**

   The x stands for the charge. All other names are coefficients, and the fit has to find them.

4. **Give it a good first guess**

   It needs a place to start, and the plot tells us where. About 26 volts when full, 0.3 lost per amp hour, a drop of 2 volts, half an amp hour wide.

5. **Set a limit where it matters**

   We divide by the width w, so it must never reach zero. A lower limit of 0.1 takes care of that.

6. **Fit it**

   Now press the Fit button, and the search for the four numbers starts from our first guess. The curve follows the slope and the drop, with four coefficients.

7. **Read what the battery says**

   Full, it has 25.6 volts. Each amp hour costs 0.27, and the drop at the end is another 1.9.

8. **Keep the model**

   Export puts the fit into the Workspace, under the name fittedmodel. Save the four numbers with the project. The pairs in brackets were narrow, so the readings really settle these values.
