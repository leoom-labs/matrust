# Choose between two fits

Judge a curve by its residuals and by adjusted R-square.

[Watch the video](https://matrust.dev/course/902-compare-fits/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One discharge with three odd readings**

   How much charge is left in the rover's battery? The voltage can tell us, once we have a curve for it. This log holds one discharge, from full to empty, and three of its readings look odd.

2. **Start with degree 2**

   A polynomial of degree 2 is a calm start. Near empty, though, the voltage drops fast, and the curve misses that.

3. **Look at the residuals**

   Residuals show how far each reading is from the curve. These follow a bend, so the curve has the wrong shape. The last one is more than a volt off.

4. **Add a second fit with degree 9**

   New fit adds a second curve and keeps the first one in the table. This time we take degree 9, the highest in the list. Now the curve follows the drop at the end, but it also bends towards the odd readings.

5. **Every coefficient has a price**

   R-square never falls when you add a coefficient, even a useless one. Adjusted R-square charges for each of them, so compare that one.

6. **Try something in between**

   Let's add a third fit with degree 5. It has the highest adjusted R-square of the three, and it needs 6 coefficients where degree 9 needs 10.

7. **Keep the coefficients**

   Export puts the fit into the Workspace, where a script can use it. Save its coefficients with the project. When two fits are this close, I take the one with fewer coefficients.
