# Compare systems side by side

See what ten more kilos do to the rover.

[Watch the video](https://matrust.dev/course/1805-compare-systems/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Empty or loaded?**

   On the way back, the rover carries 10 kg of stones. The script motor.m has a model for each case, motor for the empty rover and loaded for the full one.

2. **Both in one plot**

   The Linear System Analyzer draws several systems at once. Tick the empty rover as well, so that both are in the plot, each in its own colour. This is how they answer when the voltage jumps by one volt.

3. **The same speed, but later**

   Both reach the same speed in the end. The blue one, with the load, takes longer to get there.

4. **Put a number on it**

   Under Characteristics you find the settling time. That is when the speed stays within 2 percent of its end value. A dot on each curve marks the moment.

5. **A quarter of a second**

   The empty rover has settled after 0.77 seconds, the loaded one after 1.01. A controller has to work with both.

6. **The same story in the Bode plot**

   We switch to the Bode plot from the last lesson, because it can show both rovers too. Slow swings of the voltage pass equally well, so the curves start together.

7. **Fast swings show the load**

   For faster swings the loaded rover is weaker, because there is more mass to move.

8. **Read the rest from the table**

   The table on the right gives the exact numbers for each system, such as its poles and its rise time. When a design has to work in two cases, compare them before you tune anything.
