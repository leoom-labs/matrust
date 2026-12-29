# See a frequency change over time

Follow a motor while it speeds up, tone by tone.

[Watch the video](https://matrust.dev/course/1203-spectrogram/) (1:25)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The swings get closer and closer**

   In this log the rover goes from standstill to full speed. At first you can count the swings. Later they're too close together for that.

2. **Make one spectrum for each moment**

   One spectrum of the whole log would mix slow and fast. The spectrogram cuts the log into pieces and gives each its own spectrum. Time runs to the right, frequency goes up, and yellow means strong.

3. **Three tones climb together**

   The lowest line is the motor itself. The next one is twice as high, and the top one ten times. All of them climb with the speed.

4. **Long pieces blur a moving tone**

   But they climb in broad steps. Each piece is more than two seconds long, and the motor speeds up in the meantime. Only at the end, at a steady speed, the lines are thin.

5. **Try shorter pieces**

   So set the window length to 250 samples. That's a quarter of a second for each piece. Now you can follow the motor all the way up.

6. **You pay with thicker lines**

   At the end the lines are thicker than before. That's the trade: short pieces tell you when, long ones tell you which frequency. You never get both at their sharpest.

7. **Let the pieces overlap**

   With an overlap, every piece shares samples with its neighbour. At 90 percent the picture looks smoother, but the lines stay as thick as they were.

8. **Read the moment of full speed**

   At eight seconds the lines go flat, and the rover is at full speed. From here the motor is steady, so longer pieces will give you its exact tone.
