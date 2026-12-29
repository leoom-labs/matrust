# Compare two ways to denoise

Soft or hard, and why a lowpass would lose the knock.

[Watch the video](https://matrust.dev/course/1403-denoise-compare/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two rules for the same threshold**

   Is a knock as high after denoising as it was before? That depends on the threshold rule. Soft makes everything that stays a little smaller, by the size of the threshold. Hard leaves it as it is.

2. **Keep the first result**

   This is the soft result from the last lesson. We keep it, and make a second version next to it.

3. **Switch to hard**

   In version 2, set the rule to Hard. The table now has one row for each version.

4. **The SNR is nearly the same**

   The SNR values are 0.30 and 0.33 dB. Both are mostly about the hum, so they won't tell you which knock is better.

5. **Compare the height**

   So look at the knock itself. With hard it goes up to 0.43, close to the 0.47 of the grey curve. Go back to version 1. With soft it only reaches 0.38.

6. **Try the lowpass as well**

   And the lowpass from the last chapter? We run it over the same second of sound. At this sample rate it cuts at 1600 Hz, still below the knock. The plot shows both curves around the second knock.

7. **The lowpass loses the knock**

   The hum is still there, but the knock is gone. A lowpass keeps slow swings, and a knock is fast.

8. **Choose by what you need**

   So if you're after short events, denoise with wavelets. Take hard when the height counts, and soft when you only need the time.
