# Watch the heat spread

Start the motor at 20 degrees and follow the plate for ten minutes.

[Watch the video](https://matrust.dev/course/813-pde-time/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The plate after a long time**

   With the motor at 20 watts, the mounting plate ends at 31.6 degrees. How long does it take to get there? A climb up a ramp is short, so that matters.

2. **Parabolic adds the time**

   Parabolic adds the time to the equation. The new number d is the heat that a square centimetre stores for each degree, 0.729 joules in this aluminium.

3. **Say when it starts and when it ends**

   u0 is the temperature at the start, 20 degrees. We follow the plate for 600 seconds, in 61 points, one every 10 seconds.

4. **Solve and play**

   Solve calculates the plate for all 61 points in time. Play shows them one after the other, like a film. The heat begins under the motor and spreads to the two sides that are held at 20.

5. **Go back to the first minute**

   Pause stops the film, and the slider takes us to any moment. After 60 seconds the plate is already close to its last picture.

6. **Read the hottest place**

   Export brings the numbers to the workspace, and these lines read the hottest place after 1, 4 and 10 minutes. 29.8, 31.5 and 31.6 degrees.

7. **What that means for the rover**

   So a climb of 4 minutes heats the plate almost all the way. We plan the rover with the full 31.6 degrees, not with less.
