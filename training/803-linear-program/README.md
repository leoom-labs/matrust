# Find the best mix

Which sensors fit on the rover, first in fractions, then in pieces.

[Watch the video](https://matrust.dev/course/803-linear-program/) (1:25)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **What should the rover carry?**

   We can put five kinds of sensors on the rover. Each one has a value for our mission, and each one costs mass and power. But there are only 3 kilograms and 16 watts for all of them.

2. **Choose the linear program**

   All these totals are simple sums, one term for each kind. That's called a linear program, and the app has an entry for it.

3. **The value gets a minus sign**

   The solver looks for the smallest total, but we want the highest value. A minus sign in front of the values turns it around.

4. **Type the limits**

   Now we tick two kinds of limits, inequalities and bounds. Each row of A is one sum, first the mass and then the watts. Both must stay below our two maximums. We can't carry more than we own, and not less than zero.

5. **The best mix has a fraction in it**

   Run finds the best mix at once. It's worth 51.4, but it wants 0.19 of a laser scanner. Nobody can carry that.

6. **Ask for whole numbers**

   So we switch to the mixed-integer linear program. 1 to 5 means that all five numbers must be whole.

7. **Now the answer can be packed**

   We run it again. The laser scanner stays at home, and the value is 48. Export sends the result to the workspace.

8. **The packing list**

   Next to the names, it's a packing list. Two cameras, one thermal camera, two microphones and a gas sensor.
