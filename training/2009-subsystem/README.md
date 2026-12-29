# Group blocks into a subsystem

Put the parts of the motor into one block and look inside.

[Watch the video](https://matrust.dev/course/2009-subsystem/) (1:06)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two blocks, one motor**

   Volts to speed and Rover speed belong together, both describe the motor. In the diagram they should be one block, called a subsystem.

2. **Cut the two blocks out**

   Hold Shift, draw a box around both, and cut them out with Control X.

3. **Put in an empty subsystem**

   The library has the Subsystem. Drag it into the gap and double click to open it.

4. **Paste the motor inside**

   We're one level deeper now. The line at the top shows the way back. I remove the line in there and paste our two blocks.

5. **Connect the input and the output**

   A subsystem needs a door for every signal. In1 brings the volts in, Out1 takes the speed out. Two lines, and the inside is ready.

6. **Go back and connect it**

   A click on drive leads back up. The new block has one input and one output, and I connect them like any other: the controller, the scope, and the way back. Its name is Motor.

7. **Run it**

   After a run, the scope shows the same curve as before, so nothing got lost on the way. From here on we can improve the motor without touching the controller.
