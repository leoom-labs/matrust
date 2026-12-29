# Damage a signal on purpose

See what noise, a wrong frequency and a bad mixer do to the points.

[Watch the video](https://matrust.dev/course/1504-impairments/) (1:15)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A clean signal to start with**

   No radio signal arrives as clean as we built it. Our waveform is still in waveform.mat, 1024 samples, and each one is a complex number. We damage it now, one fault at a time, and learn what each one looks like.

2. **The points without any fault**

   The app shows the same 16 points as before. The faults wait below, under Impairments.

3. **Noise makes clouds**

   AWGN adds noise, here 20 decibels below the signal, so it has a hundredth of the power. Every point becomes a small cloud. When two clouds touch, the receiver mixes them up.

4. **A wrong frequency turns the points**

   We switch the noise off and try something else. The receiver listens 200 hertz beside the right frequency, and the points turn into rings.

5. **IQ imbalance bends the square**

   A radio sends two halves, I and Q, and they should match. We make one half 3 decibels stronger, and turn the other by 10 degrees, like a cheap mixer would do. Now the square is wide, and it leans to one side.

6. **The picture names the fault**

   So clouds mean noise, rings mean a wrong frequency, and a leaning square means that I and Q don't match.
