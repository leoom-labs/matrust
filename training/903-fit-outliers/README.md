# Fit when some points are wrong

Leave out odd readings, or let the fit give them less weight.

[Watch the video](https://matrust.dev/course/903-fit-outliers/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Three readings pull the curve**

   The voltage of the rover's battery should fall in a smooth line. Three readings in this log are about a volt off, and they pull the curve with them.

2. **Click a point to leave it out**

   Click the worst one in the plot. It turns into a cross, and the fit no longer counts it.

3. **Take out the other two**

   Now the second one, and the third. The curve is smooth again.

4. **The error drops**

   RMSE is the typical distance from the curve. With all readings it was 0.31 volts, now it's 0.03. Leave a point out only when you have a reason, for example a loose contact.

5. **With many readings, let the fit decide**

   Nobody clicks through a thousand readings. So duplicate the fit, and the first one stays as it is. In the copy, bring the three points back and choose Bisquare. Readings far from the curve now count less.

6. **Both ways give the same curve**

   This is fit 1 without the three readings, and this is fit 2 with them. The curve doesn't move, and this time we didn't have to pick anything.

7. **Don't compare the RMSE of the two**

   One warning. Fit 2 has a far higher RMSE, yet its curve looks the same. So compare the curves.

8. **Keep the coefficients**

   Fit 2 is the one we keep. Export puts it into the Workspace, where a script can use it. Then save its coefficients with the project, and nobody has to sort these readings again.
