# Let one band through

Cut one band out of a signal and see what happens inside it.

[Watch the video](https://matrust.dev/course/1308-bandpass/) (1:35)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A weak tone at 180 Hz: the bearing**

   One of the rover's bearings may be wearing out. It hums at 180 Hz, but the motor next to it is almost seven times as strong. We need only this narrow band.

2. **Choose Bandpass, then IIR**

   In the Filter Designer that's called a bandpass. I take IIR, for steep edges with few coefficients.

3. **Give both edges of the band**

   Every edge needs two numbers. On the left we block up to 160 Hz, and from 170 everything passes. The right side is the mirror image, open up to 190 and closed from 200.

4. **Set the sample rate and the depth**

   The sensor takes 1000 samples a second. Outside the band we ask for 60 dB, so at most a thousandth gets through.

5. **Compare the order of two methods**

   Butterworth needs order 24 for these limits. Let's try Elliptic instead, which falls off faster. It's down to 10, at the price of a small ripple inside the band.

6. **Check the curve against the limits**

   At 180 Hz the curve is up at 0 dB, so the bearing passes. The motor at 33 lies far below the dashed limit line.

7. **Filter the shaking signal**

   Direct form gives the plain coefficients b and a. Our signal is called shake, and filtfilt doesn't shift it in time. The result lands in y.

8. **Plot the result and keep the filter**

   Let's plot two seconds of the result. The tone swells and fades about three times a second, typical of a worn bearing. We'll need this filter again, so save it in its own file.
