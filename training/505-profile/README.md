# Find the slow line

Measure where the time goes, change one line and measure again.

[Watch the video](https://matrust.dev/course/505-profile/) (1:02)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Don't guess, measure**

   Our range function gives the right answer now. Later it will run hundreds of times, so let's see where its time goes. On the Apps page, open the Profiler.

2. **Run the code in the Profiler**

   Type the call as in the Command Window and press "Run and Profile".

3. **Which function takes the time?**

   Every function has a row. distance needs most of the time, though it's called only once. But sum is called 720 times.

4. **Which line?**

   Click on distance. Below, the time stands next to each line, and one line has nearly all of it. For every reading, it adds up the whole way from the start.

5. **Change that one line**

   These four lines aren't needed. cumsum keeps a running total, and the result is the same. Save it.

6. **Measure again**

   Run the Profiler once more. distance has dropped down the list. And the answer? Still 13.2 km. Check that after every change.
