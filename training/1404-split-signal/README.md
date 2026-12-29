# Split a signal into its parts

Find out what is fast and what is slow in one curve.

[Watch the video](https://matrust.dev/course/1404-split-signal/) (1:29)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Several things in one curve**

   This is the clean log of the test drive. The motor, the hum and a rest of the gravel are all in this one curve. Let's take it apart.

2. **Load the log**

   In the Signal Multiresolution Analyzer, choose the signal, clean, and enter its sample rate.

3. **Every part has its own range**

   The app uses the levels you know from the denoiser, and draws each one as a curve. D1 holds the fastest shaking, from 250 to 500 Hz. Every next part covers half of that. The last one, S4, is the slow rest.

4. **The gravel is in D2**

   Between 6 and 8 seconds D2 gets stronger. That's gravel the lowpass let through. The spikes at both ends aren't real. This method joins the end of the log to its start.

5. **The motor is cut in two**

   The energy says how much of the signal is in each part. D4 has 79 %, and S4 has 17. The border between them is at 31 Hz, right next to the motor at 33.

6. **Move the border**

   Set the level to 3 instead. Now S3 holds 97 %, and the motor is in one piece. Choose the level so that no border runs close to a tone you need.

7. **The parts add up again**

   Nothing gets lost on the way. If you add up all the parts, the largest error is 1.5e-12, and that's only rounding.

8. **Leave a part out**

   Because of that you can leave parts out. Untick D1 and D2, and the signal is built again without them, ready to export.
