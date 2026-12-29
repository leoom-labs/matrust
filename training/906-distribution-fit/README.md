# Find the distribution of your data

See how long motors live and which curve describes that.

[Watch the video](https://matrust.dev/course/906-distribution-fit/) (1:14)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **80 motors ran until they failed**

   How long does a motor of the rover live? The log of a life test has 80 of them. The first one failed after 135 hours, the last one after 4434. So the average alone doesn't tell us much.

2. **Open the Distribution Fitter**

   Ctrl+K and "distribution" bring it up. For the data we pick hours, and a first fit appears by itself.

3. **Bars and a bell**

   Every bar shows how many motors failed in that time. The line is a normal distribution, the well-known bell.

4. **The bell doesn't suit these motors**

   It has the same slope on both sides. Our bars don't: they rise early and have a long tail to the right.

5. **Add a Weibull fit**

   New fit adds a second line. It starts as a normal distribution too, so we change it to Weibull, the usual one for things that wear out.

6. **Compare the two lines**

   It rises earlier and leans the way the bars do.

7. **Read the two numbers**

   A is the scale. After 2006 hours 63 percent of the motors have failed. B is the shape, the number that decides how the line leans. It's above one, and that means wear: the older a motor gets, the more likely it fails.
