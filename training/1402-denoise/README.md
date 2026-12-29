# Remove noise, keep the edges

Take hum and hiss out of a sound, and leave the knocks sharp.

[Watch the video](https://matrust.dev/course/1402-denoise/) (1:29)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Three knocks under a hum**

   This is our second of sound, with three knocks in it. We want them alone, without the hum and the hiss. But smoothing would flatten the knocks as well.

2. **Load the sound into the denoiser**

   So open the Wavelet Signal Denoiser. Choose the signal, knock, and enter its sample rate.

3. **Compare it with short waves**

   A wavelet is one short wave that starts and dies out. The app compares the sound with wavelets of many lengths. Each length is a level, and d1 is the shortest. Here the knocks stand out clearly.

4. **Set a limit for noise**

   As the method, choose Universal threshold. The dashed lines are the threshold. Whatever stays between them counts as noise and is taken out.

5. **Give every level its own limit**

   The hiss is gone, but the hum is still there, because the app looked for noise in d1 only. Set the noise estimate to each level. Now whatever is there all the time counts as noise.

6. **Look at one knock**

   Hold the right mouse button and draw a box around the second knock. Grey is before, orange is after. The knock still starts from one moment to the next.

7. **Read the signal-to-noise ratio**

   The signal-to-noise ratio, SNR, compares the sound with the part we took out. Near 0 dB both are about equally strong. That's fine here, because most of this sound was hum.

8. **Keep the result**

   Call the result clean, and export it. We save it with its sample rate, for the next lessons. Now the three knocks are clean.
