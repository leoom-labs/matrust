# Close the loop with a PID block

Let the model measure its speed and correct the voltage itself.

[Watch the video](https://matrust.dev/course/2005-pid-model/) (1:31)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Gains that wait for a test**

   The PID Tuner has found gains for our controller. They're in the file pid.mat, forty for P and two hundred for I. Before the rover gets them, the model has to try them.

2. **Make room and ask for a speed**

   The two motor blocks move to the right, and the old line goes. From now on the step isn't a voltage any more. It's the speed we want, one metre per second.

3. **Compare wanted and measured**

   A sum block with a plus and a minus takes the measured speed away from the wanted one. I type the signs into its dialog. What's left is called the error.

4. **Add the controller**

   A PID controller turns that error into volts. I drag one in and name it Controller. P reacts to the error of this moment, and I adds the error up over time.

5. **Close the loop**

   Now connect the row, from the wanted speed to the motor. One more line brings the speed back to the minus, and the loop is closed.

6. **Run it**

   I run it and open the scope. The rover reaches one metre per second in less than half a second, and it doesn't go over.

7. **Change one gain and compare**

   What if P is only ten, a quarter of what it was? I change it in the dialog and run again. The speed goes 15 percent too far, because the I part is too strong for it.

8. **Keep the good one**

   Forty goes back in, I run it again and save. Change one gain at a time, then you know which one did it.
