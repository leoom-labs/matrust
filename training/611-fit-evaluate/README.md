# Read a value between the points

Ask a fit for a voltage nobody measured, and find its limits.

[Watch the video](https://matrust.dev/course/611-fit-evaluate/) (1:26)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Ask for a charge we didn't measure**

   The long drive left us 720 readings of battery voltage against used charge. What was the voltage at exactly 1.5 amp hours? No reading sits on that spot, so we ask a fit.

2. **Type the value into Evaluate at x**

   In Basic Fitting the quadratic is ticked already. Type 1.5 into Evaluate at x, and the answer is 24.963 volts.

3. **Ask a spline the same question**

   A spline goes through every single reading. We choose it in the list, and it says 24.961. Two very different curves agree to two millivolts, so I trust this value.

4. **See how a spline can go wrong**

   But look here: the spline shoots up past 25.5 volts, and the readings around it stay below 25. It has to hit every reading, so noise throws it around.

5. **Now ask beyond the data**

   The drive ended at 2.4 amp hours. We ask the spline for 3 anyway, and it says minus 60 thousand volts.

6. **The quadratic fails more quietly**

   So we drop the spline, plot the evaluated point, and ask the quadratic for 5. It says 25.18, more than at 1.5. No battery fills itself by driving.

7. **Stay inside what you measured**

   We type 1.5 once more, and our point sits right between the readings. There a fit is a good guess. Beyond them it's only a formula, so look where your data ends.
