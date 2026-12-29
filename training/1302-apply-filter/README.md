# Clean a signal with your filter

Take the noise out of a signal without shifting it in time.

[Watch the video](https://matrust.dev/course/1302-apply-filter/) (1:27)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Gravel hides the motor**

   The rover drives over gravel here, and its shaking signal shows it. In this tenth of a second, the wave of the motor is covered with jagged noise.

2. **The lowpass is ready in the Filter Designer**

   The Filter Designer already holds a lowpass for this. It's a Butterworth filter of order 4 with the cutoff at 100 Hz. The motor passes, and most of the noise doesn't.

3. **Filter the signal**

   Now we use it on the signal. Type the name, shake, and press filter. The result is in the workspace, under the name y.

4. **Give the result its own name**

   The next result will be called y as well, so we keep this one as "late". You'll soon see why.

5. **Filter again with filtfilt**

   Next to it there's filtfilt. It runs the filter twice, first forwards and then backwards. That result we call "clean".

6. **Draw all three curves**

   Let's draw the raw signal and both results. A legend tells us which is which, and light blue is the raw signal.

7. **Compare the timing**

   Both results are smooth. But the red one, from filter, comes about 4 milliseconds late, because a filter needs time. The blue one, from filtfilt, is on time. The way back takes out the delay of the way there.

8. **Save the clean signal**

   filtfilt needs the whole recording, so you can't use it while the rover is driving. For our log it's right. We save the clean signal with its time and rate, and the project has a log without the gravel noise.
