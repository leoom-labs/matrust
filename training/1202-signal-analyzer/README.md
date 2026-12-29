# Look at time and spectrum

Find out when a signal gets loud, and which tones are in it.

[Watch the video](https://matrust.dev/course/1202-signal-analyzer/) (1:17)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One app for both questions**

   The rover shakes for ten seconds in this log. When is it worst, and which tones are behind it? The Signal Analyzer answers both. Press Ctrl+K and type "signal".

2. **Your signals are listed already**

   The app lists every signal in the workspace. Ours is called shake. It has a tick, so it's in the plot.

3. **Tell the app the sample rate**

   The app can't know how often the sensor measured, so it assumes once a second. Type 1000 here, and the log is ten seconds long, as it should be.

4. **The gravel is loud**

   Between six and eight seconds the curve gets taller. That's where the rover drives over gravel. Drag the two dashed cursors to both ends, and the line above the plot says two seconds.

5. **The same signal, sorted by frequency**

   Now click Spectrum. The app marks the highest peak for you, at 33 Hz. That's the motor. The second one is the hum from the mains, at 50.

6. **Decibels make room for weak tones**

   The scale is in decibels. Ten less means a tenth of the power, so even weak tones get some room. This one at 180 Hz comes from a bearing. The rough line below it all is noise.

7. **Read the exact numbers**

   The panel on the right has the exact peak, and how strong it is. When a log is new to me, I look at the time first and at the spectrum second.
