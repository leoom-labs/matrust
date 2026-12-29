# Solve a stiff problem

The current takes milliseconds, the heat takes many minutes.

[Watch the video](https://matrust.dev/course/809-ode-stiff/) (1:29)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Fast current, slow heat**

   Our motor has two very different speeds. The current rises in about a thousandth of a second. But it takes many minutes until the motor is warm.

2. **Two rules in one problem**

   We open Solve ODE and type one rule in each line. The first is for the current, with 9 volts and 4.5 ohms. The second is for the temperature, because the current heats the motor, and the plate under it takes the heat away.

3. **A cold start**

   We remove the old parameter. Then we start without current, and at 20 degrees.

4. **Far too many steps**

   For only 20 seconds, ode45 needs more than 6000 steps. The app tells us why. A problem with a fast and a slow part is called stiff.

5. **The solver for stiff problems**

   So we tick Stiff problem, and the app picks another solver. Now 62 steps are enough.

6. **Twenty minutes**

   With that we can look at 20 minutes, one value every 10 seconds. The motor gets 64 degrees warm.

7. **Two more lines**

   We save it all as motor_heat.m, and open this script in the editor. Two numbers for our next lesson are still missing in it. One line reads the last temperature. The other one takes 0.4 watts for every degree above 20.

8. **What the plate has to carry**

   We save the script, go back to the Command Window and run it. The motor gets 64 degrees warm, and 17.7 watts go into the plate.
