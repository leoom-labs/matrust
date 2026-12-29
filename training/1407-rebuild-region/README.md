# Rebuild one part of a signal

Cut out a single knock, and find out where it comes from.

[Watch the video](https://matrust.dev/course/1407-rebuild-region/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **What is it that knocks?**

   These are the three knocks, without the hum. The time from one to the next can tell us which part of the rover they come from.

2. **Make the scalogram**

   In the Time-Frequency Analyzer, choose the signal, clean. Switch to hertz, and enter the sample rate of the sound, 16000.

3. **Three bright spots**

   Every knock is one bright spot. All three are at the same height, near 2300 Hz, so it's the same thing that knocks each time.

4. **Draw a box around one knock**

   Now drag a box around the second one. The app rebuilds the signal from this box alone. Orange is our knock, and the other two stay grey.

5. **Export only the knock**

   We don't need the coefficients or the frequencies, so untick them. Call the signal "one", and export it.

6. **Read the time between two**

   Point at the first spot, and you read 0.12 seconds. The second is at 0.42. That's 0.3 seconds from knock to knock, or 3.3 knocks a second.

7. **The wheel turns just as often**

   The motor turns 33.2 times a second, and the gear is 10 to 1. So the wheel turns 3.3 times a second, and it knocks once per turn. The bad bearing is at the wheel, not in the motor.

8. **Save it for later**

   We save the knock with its sample rate. If the rover makes that noise again, you have something to compare it with.
