# Draw and turn a surface

See how speed and load together decide the range.

[Watch the video](https://matrust.dev/course/605-surface/) (1:32)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One number depends on two others**

   How far does the rover get on one battery? range_map works that out for 23 speeds and 21 loads. That makes 483 numbers, and nobody reads them in a table.

2. **surf draws a height over two axes**

   We write this as a script. surf takes the speeds, the loads and the kilometres. Save it and press F5, and the numbers become a surface. The further the rover gets, the higher it is.

3. **Name all three axes**

   There's a third axis now, so there's a third label, zlabel. And colorbar shows which colour stands for how many kilometres.

4. **Pick the colours with care**

   Every height gets its colour from a colour map, and jet is the old rainbow. It draws bright bands where nothing special happens in the numbers. parula runs evenly from dark to light, so we take that one.

5. **Turn the surface with the mouse**

   Hold the left button and drag. From this side you see a ridge, so there's a best speed. And if you creep, the range falls off a cliff.

6. **Look at it from above**

   For reading values, a flat map is better. contourf colours the steps, like the heights on a hiking map, here one step every 2 kilometres. Save it, and run it once more.

7. **Read the map**

   The best speed is 0.7 metres per second, whatever the load. Even with 20 kilos on top, the rover gets almost 20 kilometres. At 0.2 it's only 12, because the computer and the lamp draw power all the time.
