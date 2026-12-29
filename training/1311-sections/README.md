# Keep a high order accurate

See direct form fail, and store a filter as sections instead.

[Watch the video](https://matrust.dev/course/1311-sections/) (1:27)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A sharper filter needs a higher order**

   The rover's bandpass lets 20 Hz around the bearing through. I'd like it much tighter, so less noise gets in. But a tighter band needs a higher order, and then it matters how the filter is stored.

2. **Squeeze the band to 8 Hz**

   The band opens at 176 now, 4 Hz below the bearing, and closes at 184. Only 8 Hz in all. One hertz further out, all should be gone.

3. **Ask for 80 dB, and look at the order**

   And gone means 80 dB down. That takes order 18.

4. **The top of the curve breaks down**

   Now look at the top of the curve. It should be flat at 0 dB, but it's jagged and far too low.

5. **In direct form, it isn't stable**

   Info says why: this filter isn't stable. In Direct form it's one long polynomial, and a tiny rounding error pushes the poles outside.

6. **Sections keep it stable**

   Now switch the structure to Sections. With the same limits, the filter is stable. It's stored as nine small filters in a row, and rounding in one can't upset the others. And the top is flat again.

7. **Does our own bandpass need it?**

   Our own bandpass has order 10, so let's measure. We split its b and a into sections, send one knock through both forms, and compare. The difference is far below what the sensor can see.

8. **Save the sections as well**

   Being safe costs nothing, though. We add sos and g to the file, and from now on we use the sections when the order goes up.
