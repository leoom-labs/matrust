# FIR or IIR?

Get the same delay for every tone, and see what it costs.

[Watch the video](https://matrust.dev/course/1306-fir-or-iir/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The IIR filter delays unevenly**

   This elliptic filter keeps our limits with order 4. But a tone near 80 Hz waits three times as long as the motor, and that changes the shape of a knock. An FIR filter doesn't do that.

2. **FIR gives a flat delay**

   Choose FIR as the filter type. The method is Equiripple, the one that makes all ripples equally high. Now look at the same plot. The delay is a flat line, and that means every tone waits for the same time.

3. **Minimum finds order 39**

   The order is still on Minimum, and for this filter it's 39. Under Magnitude we see that it keeps our limits. Every ripple in the part we stop stays below the line at 40 decibels, and in the part we keep less than 1 is lost.

4. **Export and save the FIR filter**

   We export it. An FIR filter is only b, because its a is always 1. And we save b with the sample rate.

5. **What the flat line costs**

   What does it cost? Ask for the delay at three tones, and it's 19 and a half samples for each of them. That's about 20 milliseconds here. And order 39 instead of 4 means far more work for every sample.

6. **When to take which**

   The project has both kinds now. When something has to react fast, I take IIR. When the shape has to stay and I can wait, I take FIR.
