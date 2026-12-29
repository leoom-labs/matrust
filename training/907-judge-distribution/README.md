# Check a distribution in the tails

Compare two fits where the first failures happen.

[Watch the video](https://matrust.dev/course/907-judge-distribution/) (1:12)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **In the middle both lines look good**

   Two lines describe how long the rover's motors live, and in the middle both look good. But we care about the first failures, and those are out here on the left.

2. **The probability plot stretches the ends**

   The probability plot pulls the two ends of the scale apart. Each cross is a motor, and a good fit runs through the crosses.

3. **Look at the first failures**

   Down here the normal line is above the crosses, so it promises more early failures than there were. Weibull stays closer to them.

4. **Ask for a number**

   Evaluate gives us numbers. With the normal fit, 1.5 percent of the motors have failed at zero hours, before anybody switched them on. Weibull says zero.

5. **AIC puts it into one number**

   AIC rewards a close fit and charges for every parameter. Smaller is better, and Weibull wins with 1298.8 against 1302.8. BIC agrees.

6. **Keep the winner**

   Take the check mark off Normal and export the Weibull fit. Save its scale and shape with the project. A gap of 4 in the AIC is worth something. Below 2 I'd call it a draw and look at the plot again.
