# Run a loop on several cores

Turn a slow for loop into a parfor loop and check the result.

[Watch the video](https://matrust.dev/course/407-parallel-loop/) (1:09)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **How far does one battery take us?**

   How far the rover gets depends on its speed and on its load. This function tries many speeds, each one with 21 loads from 0 to 20 kilograms.

2. **No speed waits for another**

   The outer loop takes one speed after the other. Each one fills its own column and never looks at the others. So several of them could run at the same time.

3. **Take the time of the plain loop**

   First the plain loop, with 5000 speeds, so there's something to measure. toc prints the time on this computer. It's busy with other work, so yours will differ.

4. **for becomes parfor**

   Now three more letters in front of the loop, "par", and save. The iterations are shared out to the cores, in any order.

5. **The same call again**

   The same line once more, only this time the result goes into b. It took less time in this run.

6. **Are the numbers the same?**

   Compare the two maps. A 1 means that every value is equal. I'd never skip this check.

7. **When it pays off**

   For the real map, 200 speeds are enough. Sharing the work costs time too, so keep parfor for loops that make you wait. At best the rover gets 21.7 kilometres.
