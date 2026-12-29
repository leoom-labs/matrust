# Design a lowpass filter

Keep the low tones of a signal and stop the high ones.

[Watch the video](https://matrust.dev/course/1301-lowpass/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The motor is low, the bearing is high**

   The rover's shaking sensor picks up more than the motor. Here's the motor, at 33 Hz, with its double at 66. And near 180 there's a bearing, which we don't want today.

2. **Ctrl+K finds the Filter Designer**

   A filter that keeps only the low tones is called a lowpass. Press Ctrl+K and type "filter". Enter opens the app, and lowpass is already chosen.

3. **Choose IIR and Butterworth**

   Click IIR. Filters of this type need only a few numbers. The method changes to Butterworth, a good first choice. Its curve stays flat and then falls, without any ripple.

4. **Set the order, the cutoff and the rate**

   I take order 4. A higher one gives a steeper curve. The cutoff goes to 100 Hz, between the motor and the bearing. And the sensor takes 1000 samples a second.

5. **The motor passes, the cutoff loses 3 dB**

   Now look at the curve. At 66 Hz it's still at zero decibels, so the motor passes. At the cutoff it has dropped by 3, so never put the cutoff right on a tone you need.

6. **The bearing gets much weaker**

   The bearing is down by 23 decibels, so about a fifteenth of it is left. The mains hum at 50 still gets through. That needs a filter of its own.

7. **Export the numbers of the filter**

   Now take it out of the app. Direct form gives us the two usual rows of numbers, b and a. Export puts them into the workspace.

8. **Save the filter with the project**

   We save them with the sample rate, because a filter only fits signals of the same rate. Now the lowpass is a file in the rover's folder.
