# Fix a model that will not run

Read three messages and repair one fault after the other.

[Watch the video](https://matrust.dev/course/2012-model-errors/) (1:21)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **It worked on another computer**

   Somebody sent us a copy of the drive, and here it doesn't run. I press Run and read what it says, before I change anything.

2. **Read the first message**

   The message names the block, Controller, and then the reason: it uses Kp, and nobody has defined that.

3. **Define the gain**

   The Command Window has the message too. Kp is forty, so I type that in. Run again. The red message is gone, and now there's an orange one.

4. **Close the open input**

   This warning says that the input of the Battery isn't connected and reads zero. A block with an open input doesn't stop the run, it quietly gives a wrong result. So I draw the missing line.

5. **Understand the algebraic loop**

   I run it once more, and there's the next warning. It speaks of an algebraic loop. The speed depends on the voltage, and the voltage on the same speed, at the same moment.

6. **Give the motor its time back**

   A real motor needs time. Somebody has replaced it by a plain gain. The message names a cure, so I put in a transfer function with our time constant. Now the speed can't jump any more, and that breaks the loop.

7. **Look at the curve too**

   It runs without a message now, but the speed stops at 0.68 instead of one. This controller has no integral part, and no message will tell you that.
