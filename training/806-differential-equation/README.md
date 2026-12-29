# Describe how the rover speeds up

One rule for the change is enough to get the whole curve.

[Watch the video](https://matrust.dev/course/806-differential-equation/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **How fast does it get going?**

   We switch our rover on. It can reach 1.25 metres per second. And this number says how long the start takes, about 0.2 seconds. What happens in between?

2. **A rule instead of a curve**

   We open the app Solve ODE. It doesn't need a finished curve, only a rule for the change. It starts with an example, and we replace it.

3. **Type the rule**

   The change of the speed y1 is what's still missing to the top speed, divided by the time T. So the rover pulls hard at first, and then less and less.

4. **Give the two numbers**

   The top speed is 1.25. We add a second parameter, and T is 0.2 seconds.

5. **Where it starts**

   At the beginning the rover stands still, so we type zero. One second is long enough. The app solves it after every change, without a button.

6. **Read the curve**

   After 0.2 seconds the rover does 0.79 metres per second, or 63 percent. And after one second it's almost at the top.

7. **Keep the rule**

   Generate script writes all this into a file, and we name it speed_up.m. The command edit opens this file in the editor. Here's our rule, ready for the day when the rover has to brake.
