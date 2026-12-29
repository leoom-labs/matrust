# Fit a line on a plot

Add a trend to a curve and judge it by what is left over.

[Watch the video](https://matrust.dev/course/610-fit-on-plot/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The voltage falls as the charge goes**

   How much voltage does the rover lose for every amp hour it uses? Here's the battery voltage of the long drive. The axis below is the used charge, and that's the current added up over time.

2. **Open Basic Fitting**

   Press Ctrl+K and type "basic". Basic Fitting works on a line that's already in a figure, and it has found ours.

3. **Start with a straight line**

   We untick quadratic and tick linear. The formula says that the voltage falls by 0.387 V for each amp hour, starting from 25.59.

4. **Look at the residuals**

   Below the curve are the residuals, the distance from every reading to the line. They should scatter around zero. These bend: high at both ends, low in the middle.

5. **Add a curve and compare**

   So a straight line misses something. We tick quadratic as well. The norm of the residuals is one number for all the misses. It was 1.78 for the line, and it's 1.20 for the curve.

6. **Put the fits on the figure**

   Apply to figure draws both fits into our plot, with the residuals below. The legend tells you which one is which.

7. **Keep the simplest fit that works**

   More degrees always bring that number down a little, so don't chase it. What's left are jumps where the rover stops or climbs. No curve over charge can explain those, so quadratic is enough.
