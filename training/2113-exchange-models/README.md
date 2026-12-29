# Bring in a Simulink file

Open a gearbox from somebody else, check it, and read a refusal.

[Watch the video](https://matrust.dev/course/2113-exchange-models/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A gearbox from somebody else**

   Our rover's motor turns the wheel through a gearbox. Somebody has already built a model of it and sends me two files. They end in slx, the format of Simulink.

2. **Open it**

   The button Open takes this format too. I pick the first of the two files, gearbox. All five blocks are there, and so are the four lines between them.

3. **Check the numbers**

   Before I trust it, I look into the dialogs. The gear multiplies by 0.1, so ten turns become one. And the worn teeth have a play of 0.4. That's a small gap between two teeth.

4. **Does it behave like a gearbox?**

   I run it for eight seconds and open the scope. Whenever the motor turns back, the wheel stands still for 0.3 seconds. In that time, the teeth cross the gap.

5. **Keep it in our format**

   It works, so I save it as gearbox once more. This time it ends in mrsim, that's the format of this program. From now on I work with this copy, and the file from outside stays as it was.

6. **The second file**

   In the second file, the gearbox has a shaft as well, and this one doesn't open. The message names the block, Shaft, and where it comes from.

7. **What you can do**

   Shaft belongs to Simscape. Those are physical blocks that this program doesn't have. Ask for a version without them, or build that part yourself from a gain and an integrator.
