# Build arrays without typing them

Make a time axis and a speed profile from four short commands.

[Watch the video](https://matrust.dev/course/201-build-arrays/) (1:26)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Start, step, end: a time axis**

   Before its first test drive, the rover needs a plan: one speed for every 2 seconds. Write the start, the step and the end, with colons between them. That makes 19 moments, the first at 0 and the last at 36 seconds.

2. **linspace: say how many values you want**

   The rover shouldn't jerk when it starts. linspace goes from 0 to 0.7 metres per second, in five values with even gaps. With the colon you choose the gap. Here you choose the number of values.

3. **ones and zeros for the flat parts**

   Then it drives at a steady speed, so we take four ones, times 0.7. At the plate it stands and looks. That's five zeros. The 1 in front means one row. Leave it out, and you get a whole square.

4. **Join the pieces with square brackets**

   Square brackets join the pieces. The way down is the way up, flipped around. Now look at the sizes. Time and speed must have the same number of values, and both have 19.

5. **Keep the plan in a script**

   Ctrl+N opens a new script. It gets the same lines, and one more that puts time and speed side by side, in two columns. Ctrl+S saves it. The name is plan.m, and now it's on the tab.

6. **F5 draws the plan**

   F5 runs it, and there's the first test drive. It takes 8 seconds to speed up, drives on at 0.7 metres per second, and stands in front of the plate for the last 10 seconds.
