# Read the statistics of a curve

Mean, median and maximum, and what a few bad readings do to them.

[Watch the video](https://matrust.dev/course/612-plot-statistics/) (1:14)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The raw current has a few bad readings**

   Here's the raw current of the long drive, with the sensor's faults still in it. Eight readings jump to about 40 A. What do they do to our statistics?

2. **Open Data Statistics**

   Press Ctrl+K and type "statistics". The app reads the line straight from the figure. The column for Y is our current.

3. **The maximum believes one bad reading**

   It says 44 A. The rover never draws that much. A single wrong reading is enough to set the maximum.

4. **Compare with the clean line**

   The figure holds a second line, the same log without those eight readings. We pick it in the list on the left, and the maximum is down to 3.06 A.

5. **The mean moves, the median stays**

   The mean was 1.29 and is 1.21 now. The median is 1.28 both times. It's the reading in the middle, and eight out of 3595 can't push it away.

6. **Show both on the plot**

   Back to the raw line. We tick max and median in the column for Y, then press Apply to figure. One line hangs on a single spike, the other runs through the data.

7. **Look at the plot, then at the numbers**

   For a sensor that sometimes lies, the median is the safer number. And before you believe a maximum, look at the reading behind it.
