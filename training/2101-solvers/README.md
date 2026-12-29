# Choose a solver

One model with a very fast part and a very slow one.

[Watch the video](https://matrust.dev/course/2101-solvers/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The motor heats up**

   Uphill, the motor of our rover gets warm, and I've added that to the model. The current heats the motor, and these blocks turn the heat into a temperature.

2. **Fast and slow together**

   The temperature takes minutes to settle. That's the 1020 seconds in this block. The current in the motor settles in a thousandth of a second. A model with both is called stiff.

3. **Count the steps**

   A solver goes through the time in small steps. I run one minute and ask how many it took. More than eighteen thousand.

4. **Why so many**

   The solver here is ode45, the usual choice. Its longest step was four milliseconds. The fast part forces it to go on like that, even when nothing moves any more.

5. **Take another solver**

   Another one, ode15s, is made for stiff models. I choose it by name, with set_param. I run the same minute again and ask once more. Now it's 185 steps.

6. **Uphill for an hour**

   So a whole hour is no problem. The stop time becomes 3600 seconds. The motor warms up from 21 to 62 degrees, and at the end the curve is almost flat.

7. **Which one to take**

   I save the model with this solver. Stay with ode45 until a model takes far too many steps. Then try ode15s, and check that the curve is still the same.
