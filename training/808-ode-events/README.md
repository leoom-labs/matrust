# Stop when something happens

An event ends the calculation when the rover stops.

[Watch the video](https://matrust.dev/course/808-ode-events/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **How long is the braking distance?**

   Our rover drives at top speed, 1.25 metres per second. Then we brake hard. How far does it still roll before it stops?

2. **Two rules for braking**

   We open Solve ODE again, and type one rule in each line. The first rule says that the distance grows with the speed, y2. The second rule takes away 1.5 metres per second, every second.

3. **Where it starts**

   We remove the parameter of the example. Then we start at zero metres, with full speed. And we ask for a value every 0.02 seconds, up to 2 seconds.

4. **It rolls backwards**

   But look, the speed falls below zero, and the rover rolls back. No brake does that. So we have to stop at the right moment.

5. **Add an event**

   Further down we find the events. We choose Condition, which watches one value for us. That's y2, because we wait until the speed is zero. At this event the calculation stops.

6. **The braking distance**

   Now the curves end after 0.83 seconds, and the distance is 0.52 metres. By hand we get the same: the speed squared, divided by two times the brake.

7. **Keep the brake**

   Generate script writes the calculation and its event into a file, and we call it brake.m. So the rover has to brake at least half a metre before a wall.
