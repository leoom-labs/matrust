# Use a designed filter in a model

A noisy speed sensor, and the lowpass from the Filter Designer.

[Watch the video](https://matrust.dev/course/2105-filter-in-model/) (1:08)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A real sensor has noise**

   Until now, the controller knew the speed exactly. A real speed sensor is noisy, so I've put one into the way back. It gives a thousand readings a second, and each one is a little wrong.

2. **The noise reaches the motor**

   The voltage jumps up and down all the time, over a range of four volts. That heats the motor and wears it out.

3. **Our lowpass is still there**

   In the Filter Designer I've set our lowpass again: it keeps everything up to 80 hertz, and it's made for a thousand readings a second. One button adds it to the block model.

4. **Into the way back**

   It arrives as a block. The signal runs from right to left here, so I turn the filter round with a command.

5. **Between sensor and controller**

   The old line goes, and the filter takes its place. Then the sensor goes to the filter, and the filter to the controller.

6. **Less than half**

   The dashed line is the voltage from before. With the filter, less than half of the jumping is left.

7. **Nothing is free**

   But the filter needs time, so the controller learns the speed a bit later. Now the rover gets 13 percent too fast instead of nine. A stronger filter would make that worse.
