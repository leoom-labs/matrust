# Time your own code

Measure two versions of one calculation and read the table.

[Watch the video](https://matrust.dev/course/2303-benchmark/) (1:10)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two ways to the same energy**

   This script adds up the energy of the drive row by row, in a loop. This one does it with whole columns. The second looks shorter, but is it faster?

2. **First check the answers**

   Before we measure anything, we run both scripts, one after the other, and compare what they say. Both find 60.7 watt-hours. A fast wrong answer would help nobody.

3. **Start the measurement**

   Measuring your own code like this is called a benchmark. bench runs each script several times. tail shows only the end of the output, the table.

4. **Read the middle**

   Each script has its own row, and the times are in milliseconds. Each number is a median: sort all runs by their time and take the one in the middle. One slow run can't spoil it.

5. **Read the range**

   The range goes from the fastest run to the slowest. The computer has other things to do as well, so a single run can take much longer. That's why we compare the medians, and only trust a clear difference.

6. **Decide what it's worth**

   The columns need less than a tenth of the time. For one drive you'd never notice, for a thousand drives you would. Measure first, then rewrite.
