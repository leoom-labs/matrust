# Compare two filters

Put both lowpass filters in one plot and see where they differ.

[Watch the video](https://matrust.dev/course/1315-compare-filters/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Load both filters**

   The rover has two lowpass filters now, each in its own file. Both files hold a b, and the last one loaded wins. So b is the FIR filter, and we take the other one from its sections.

2. **Add the first filter**

   Open Filter Visualization. Click Add for the first filter, and call it IIR, so the plot can name its line.

3. **Choose its sections**

   It's given as sections, which stay accurate at a high order. Choose sos, the variable from the file. Then enter g as the gain and 1000 as the sample rate.

4. **Add the second filter**

   Add another one and call it FIR. It gets a colour of its own. This one is given as FIR coefficients, so it only needs b and the same rate. Now both share one plot.

5. **The same job**

   Now point at 120 Hz. The line below the plot reads both, and each has lost more than 40 decibels. Up to 80 Hz they lie almost on top of each other. Here you could take either.

6. **The phase tells them apart**

   Now look at the phase. In the part we keep, the FIR filter is a straight line. The IIR filter bends, so some tones wait longer than others.

7. **Read it in words**

   The panel on the right says it in words. One has linear phase, the other doesn't. When two filters seem equal, I check that line first.
