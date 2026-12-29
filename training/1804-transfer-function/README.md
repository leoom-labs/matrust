# Describe a system and test it

Write the motor as a transfer function, then try it out.

[Watch the video](https://matrust.dev/course/1804-transfer-function/) (1:18)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **From two numbers to a system**

   The test drive gave us a gain and a time constant. They are all we need to try the motor on the computer.

2. **Write it as a transfer function**

   The command tf makes a transfer function. It is a fraction that says how the voltage turns into speed. The gain is on top, and the time constant is below.

3. **Switch on one volt**

   The command step switches on one volt and draws the speed. After one time constant the motor has made 63 percent, and then it settles at the gain.

4. **Shake the voltage**

   A Bode plot shows what happens when the voltage swings, slowly on the left and fast on the right. Slow swings get through. Fast ones fade, and every 20 decibels less means ten times weaker.

5. **The same motor from physics**

   Physics gives two equations, one for the current and one for the turning. Written with matrices, that is a state-space model.

6. **Put both to the test**

   The command step takes both models at once, and each of them gets one volt. The two curves lie on top of each other, so measurement and physics agree.

7. **One script for later**

   All of this goes into one script for the later tests. It keeps the physical model, and a second one with 10 kg more on board. Every design from here on starts with motor.m.
