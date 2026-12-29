# Prepare a signal before you measure

Take out drift and high tones, and keep only the samples you need.

[Watch the video](https://matrust.dev/course/1204-prepare-signal/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Keep only what you want to measure**

   We care about the motor, and all its strong tones lie below 100 Hz. The log also has a bearing and noise far above that. So we clean it up before we measure anything.

2. **Take out the drift**

   First choose Detrend. It takes out a constant offset or a slow drift, which would look like a tone near zero. Make it, and the result is a new signal. This log hardly drifts, but I do it every time.

3. **Take out the high tones**

   Next choose Lowpass, which lets only the low tones through. Set the edge to 100 Hz and make that one too. It starts from the signal we made a moment ago.

4. **Check what is left**

   In the spectrum, the tones of the motor and the hum stand where they were. Above 160 Hz almost nothing is left.

5. **Keep a quarter of the samples**

   Low tones don't need 1000 samples a second. Resample to 250. Now the spectrum ends at 125, half the new rate. Anything higher would come back in the wrong place, so take it out first.

6. **Bring the result into the workspace**

   Export puts every step into the workspace. The name tells you what was done, one short ending for each step.

7. **Save it with its new rate**

   I give it a clear name. The old sample rate would be wrong now, so fs becomes 250. Save them together, and the original log stays as it is.
