# Choose a window for the spectrum

Make a weak tone visible beside two strong ones.

[Watch the video](https://matrust.dev/course/1206-windows/) (1:25)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Which bump is real?**

   This is the spectrum of a quarter of a second of shaking. The motor and the hum are clear. The double of the motor should be at 66, but there are bumps everywhere.

2. **Strong tones leak**

   Most of these bumps aren't in the signal. The piece starts and stops suddenly, somewhere in the middle of a swing. That makes every strong tone spill over to its neighbours, and it's called leakage.

3. **Open the Window Designer**

   A window fades the piece in and out again. Press Ctrl+K and look for the Window Designer. It starts with one of the best known, called Hamming.

4. **Add the case without a window**

   Add another one and choose rectwin. That's a rectangle, so nothing fades, as until now.

5. **Compare the lobes**

   The hill on the left is the main lobe. That's how wide a tone gets. Everything beside it is a side lobe, and that's the leakage. Hamming, the blue curve, pushes it down by almost 30 decibels, but its main lobe is wider.

6. **Try Hann as well**

   Add one more and choose Hann, now in yellow. Its first side lobe is higher than Hamming's, but then they fall fast. So take Hamming when the weak tone sits right beside a strong one, and Hann when it's further away.

7. **The weak tone shows up**

   Back to our piece. Multiply it by a Hann window of the same length, and divide by the window's sum to keep the height. The bumps are gone, and the motor's double stands alone, close to 66 Hz.
