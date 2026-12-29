# Treat outliers without guessing

Find the spikes in a signal and leave the real peaks alone.

[Watch the video](https://matrust.dev/course/305-clean-outliers/) (1:17)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Eight spikes in the current**

   The log of the long drive has eight spikes in the current, about 40 A high and only one reading long. Around 1.5 A is normal. The spikes have to go, but this climb is real and should stay.

2. **The default rule takes too much**

   Tick the current and add the step "Clean outlier data". It compares every value with the median of the whole drive. 88 values have changed, and the climb is among them.

3. **Compare with the neighbours**

   So choose "Moving median". Then each value is compared with the readings around it. A window of 30 seconds holds 15 of them.

4. **A spike is far from its neighbours**

   That still changes 43 values. The threshold factor says how far is too far. We raise it from 3 to 20, and exactly eight are left.

5. **Clipping leaves a bump**

   What should replace a spike? "Clip" cuts it off at the threshold. In the Summary the highest current is 4.6 A then. That's still too much.

6. **Fill it from both sides**

   "Linear interpolation" connects the two neighbours instead. The highest value is 3.06 A now, and that's the climb.

7. **Only the spikes are gone**

   Back to the plot. Click on the thresholds in the legend to hide them. Eight repaired values, and all the others are untouched.
