# Draw random samples

Let 1000 motors run in the computer before you buy two.

[Watch the video](https://matrust.dev/course/910-random-samples/) (1:10)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two motors, and both have to work**

   The rover has two motors and stops when one of them fails. We know the life of one motor from a test. How often do two get through 1000 hours?

2. **Draw 1000 motors**

   Choose Random samples, and the app draws 1000 motors from this curve, each with its own life. The line is the theory, and the bars stay close to it.

3. **The seed decides which motors you get**

   New seed draws another 1000 from the same curve, and the bars change a little. Type the old seed, and the first motors are back. That way a colleague gets the same numbers as you.

4. **Two motors for each rover**

   This script draws two lives for each of 1000 rovers. The smaller one counts, because the first failure stops the rover.

5. **Run it**

   Its name is enough to run it. 88 percent of the rovers get through 1000 hours.

6. **Check it with a short calculation**

   One motor makes it in 93.5 percent of all cases. Both together make 87.5, so our 1000 rovers are close.

7. **Plan the spare parts**

   Now you know what to pack: about one rover in eight needs a spare motor. And when a rule gets too hard to calculate, the script still works.
