# See the whole behaviour

Check a fuzzy controller as one surface and use it in your code.

[Watch the video](https://matrust.dev/course/1906-fuzzy-surface/) (1:06)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One situation is not enough**

   At 1 metre and 0.9 metres per second our careful driver brakes with 58 percent. What about all the other situations?

2. **Look at all of them at once**

   Surface calculates a whole grid of situations. The distance goes to the right, the speed goes up, and the colour is the brake.

3. **Read the colours**

   Near and fast, it brakes hardest. Far away, it hardly brakes. In between the colour changes slowly, and there's no hole that we forgot.

4. **Look closer**

   More grid points show smaller details. 41 in each direction are enough to see small steps.

5. **The brake never lets go completely**

   The range starts at 6 percent, not at 0. The centre of a triangle never lies at its edge. In the code, treat everything below 10 as no brake.

6. **Use it in your code**

   readfis loads the file, and evalfis answers for one distance and one speed: 58 percent, as in the app.

7. **Drive towards the wall**

   Four distances go in as four rows. The closer the wall, the harder the brake, without a single if in the code.
