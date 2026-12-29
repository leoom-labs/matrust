# Check the theory by simulation

Send random bits through noise, count the errors and compare.

[Watch the video](https://matrust.dev/course/1502-simulate-errors/) (1:16)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Theory first, then a test**

   The formula says that QAM 16 is good enough for the rover's radio. These are our numbers from link.m. Before we build on them, we count the errors ourselves.

2. **Draw the theory once more**

   In Bit Error Rate Analysis we add the curve for QAM 16, from 2 to 12 decibels like in the last lesson. At 12 decibels it says 1.39 errors in 10000 bits.

3. **Monte Carlo sends real bits**

   Monte Carlo sends random bits through noise and counts the wrong ones. It stops at a level when it has 500 errors, or after 200000 bits.

4. **The points lie on the curve**

   Add dataset starts the count for all six levels, one after the other, and the counted points lie close to the curve of the theory.

5. **Too few errors at our level**

   But look at 12 decibels. Only 26 errors came together, and with so few, chance plays a big part.

6. **Send more bits**

   We allow 2 million bits, ten times as many as before, and count again, with everything else as it was. Now it's 277 errors, or 1.385 in 10000. That's almost exactly the theory.

7. **The seed makes it repeatable**

   The seed chooses the random bits. With seed 7 the same numbers come back every time, so anyone can check them.
