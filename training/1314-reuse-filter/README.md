# Use the design again

Turn finished filters into one function that cleans every new log.

[Watch the video](https://matrust.dev/course/1314-reuse-filter/) (1:25)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Every new log needs the same two filters**

   Each log of the rover needs the same cleaning: a notch against the mains hum, and a lowpass against the noise. Clicking that together again every time is slow, and one day a number will be wrong.

2. **Export is for right now**

   Export puts the coefficients into the workspace. That's fine for a quick try, but they're gone when you close the program, and nobody can see how they were made.

3. **Copy script keeps the recipe**

   Copy script writes the design down as code. Pasted into a new script, all the limits are there, so you can change a number later and run it again.

4. **Load both filters in one function**

   For daily work I'd rather have one function. Its name and a help text are there already. First it loads the two files. Both hold a b and an a, so each file gets its own name, and nothing is overwritten.

5. **Apply one filter after the other**

   Then the notch runs over the signal, and the lowpass runs over the result. Save it, and it's ready.

6. **Test it with tones you know**

   Before I trust a function, I give it something I know: tones at 33, 50 and 180 Hz, all equally strong. One call cleans them, and the spectrum shows what's left. Blue is before, orange is after.

7. **Only the motor tone is left**

   At 33 Hz, where the motor is, the tone is still there in full. Of the hum at 50, almost nothing is left, and the 180 is gone. From now on, one line cleans a whole log.
