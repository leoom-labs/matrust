# Let the tool find the order

Say what a filter may lose and get the smallest order for it.

[Watch the video](https://matrust.dev/course/1304-filter-spec/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Start with the limits**

   I'd rather say what the rover's lowpass has to do and get its order from that. The motor's tones end below 80 Hz, so all of that has to pass. From 120 Hz on it's the bearing and noise. That has to go.

2. **Leave the order on Minimum**

   In the Filter Designer choose IIR, which gives us a Butterworth filter. The order stays on Minimum.

3. **How much may be lost**

   In the part we keep, 1 decibel, and that's already set. In the part we stop, 40 have to go. That leaves a hundredth.

4. **Where the two parts begin and end**

   Fpass is the end of the part we keep, 80 Hz. Fstop is where the other part begins, 120. And the signal has 1000 samples a second.

5. **The answer is order 13**

   Order 13. No smaller Butterworth keeps these limits. At 80 Hz the curve ends right on the first dashed line, and at 120 it's already below the second.

6. **A narrow gap is expensive**

   What costs so much is the gap between 80 and 120. Let's try 100 instead, and the order jumps to 23. So leave all the room your signal allows. Back to 120.

7. **Export both forms**

   Export the sections first. They stay accurate at a high order. Then change the structure from Sections to Direct form and export b and a, which many functions want.

8. **Save the lowpass**

   Everything goes into one file, with the rate. That's the rover's lowpass from now on.
