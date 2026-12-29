# See what a filter does to timing

Read how long each tone waits and what becomes of a knock.

[Watch the video](https://matrust.dev/course/1316-filter-delay/) (1:05)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Same tones, different timing**

   Both of our lowpass filters keep the same tones. But every filter also makes a signal wait. The group delay shows for how long.

2. **The FIR filter waits evenly**

   The FIR filter is flat at 19 and a half samples. That's about 20 milliseconds for every tone.

3. **The IIR filter doesn't**

   The IIR filter starts at 15, but near 80 Hz it's more than 30. Point at the first motor tone, and it waits 16 samples. The second one waits 22, so the two come out shifted against each other.

4. **What becomes of a knock**

   Impulse shows a single short knock. The FIR filter spreads it evenly to both sides. Behind the IIR filter it rings on, and that looks like shaking that never happened.

5. **What becomes of a jump**

   Step shows a value that jumps from 0 to 1. The IIR filter gets there first, but it shoots over by 20 percent.

6. **What to do with it**

   So when the rover has to react, I look at the step and count the milliseconds. For the shape of a knock I take the FIR filter. And when the recording is finished, filtfilt removes the delay anyway.
