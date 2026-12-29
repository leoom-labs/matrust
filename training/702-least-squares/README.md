# Fit more measurements than unknowns

Find the best line through many readings with the backslash.

[Watch the video](https://matrust.dev/course/702-least-squares/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **40 readings, and they scatter**

   How much force does it take to roll through the hall? Each dot is one reading: the power of the motors, divided by the speed. The dots scatter, so no line can hit them all.

2. **One row for each reading**

   We're looking for two numbers, the force it takes to get rolling, and the extra force for speed. So A gets a column of ones and a column with the speeds. That's 40 equations for only two unknowns.

3. **The backslash finds the best line**

   Again we use the backslash. With too many equations, it looks for the smallest sum of the squared misses. That's called least squares. The answer is 5.8 newtons to roll at all, and 24 more for every metre per second.

4. **Draw the line through the readings**

   A times x gives the force on the line. It runs right through the middle of the dots, with about as many above it as below.

5. **How far off are the readings?**

   Take the line away from the readings, and look at how much is left. They miss it by about 0.7 newtons. That's fine, because the smallest force here is almost 7.

6. **polyfit does the same**

   For a line or another polynomial, polyfit saves you the matrix. The numbers are the same, but the slope comes first. It's a common trap.

7. **Keep the result**

   We store the two numbers under names that make sense, with the 12 watts for the computer and the lamp. Now loss.mat knows what driving costs.
