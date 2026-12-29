# Switch a part of the model on and off

The controller works only while the drive button is pressed.

[Watch the video](https://matrust.dev/course/2103-enabled-subsystem/) (1:17)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A button for safety**

   The rover may only drive while somebody holds the drive button. So the rest of the time, the controller has to be off.

2. **A subsystem that can sleep**

   The library has the Enabled Subsystem for that. I've put our controller into one. It has an extra input on top, and it only works while that input is above zero.

3. **Connect the button**

   A pulse plays the button: two seconds pressed, two seconds not. I draw the line to the input on top.

4. **It drives on**

   After a run, look at second three. The button is let go, but the rover keeps its speed. A sleeping part holds its last output, so the motor still gets its 19 volts.

5. **Reset the output**

   Inside, I open Out1. When disabled, it should reset, to an initial output of zero.

6. **A second problem**

   Now the rover stops soon after the button is let go, and that's right. But the second start goes far over the goal. The controller has kept the sum of its integral part from the first drive.

7. **Reset the controller too**

   This belongs to the Enable block. When it wakes up, its states start again from their initial values.

8. **Two equal starts**

   Now both starts look the same. Ask for every part you switch off: what should it remember?
