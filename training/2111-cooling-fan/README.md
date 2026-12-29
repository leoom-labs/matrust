# Switch a fan with two limits

A chart cools the motor, with one limit for on and one for off.

[Watch the video](https://matrust.dev/course/2111-cooling-fan/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A motor that gets too warm**

   Uphill, our motor reached 62 degrees after an hour. Now its heat is one block with a second input, for a fan. A small chart switches that fan.

2. **One limit**

   It has two states, Off and On, and it starts in Off. Above 55 degrees it goes to On, and below 55 it goes back to Off.

3. **The fan can't decide**

   I run the model for one hour uphill, and look only at the signal of the fan. After almost 28 minutes, the fan begins to switch on and off all the time, 253 times in this hour. No fan likes that.

4. **Two limits**

   So the way back gets a limit of its own, 45 degrees instead of 55. That's called hysteresis, and it's the same idea as the relay in the last chapter.

5. **Only twice**

   I press Apply, and run the same hour again. Now the fan runs only twice, for about four minutes each time. And the motor stays between 45 and 55 degrees.

6. **Into the rover**

   The chart works alone, so it may go into the rover. One command copies it into the model modes, with its states and its arrows. There, the temperature goes in, and the signal for the fan comes out.

7. **Two charts, side by side**

   One chart decides where to drive, the other one keeps the motor cool. Each knows only its own job, so you can test each one alone.
