# Find the tones in a signal

Turn a shaking curve into a few tones, and give each one a name.

[Watch the video](https://matrust.dev/course/1201-spectrum/) (1:27)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Half a second of shaking**

   Our rover shakes while it drives, and its sensor has logged ten seconds of that. Here's half a second. You can see that something shakes, but not what it is.

2. **Take the signal apart with fft**

   The function fft takes a signal apart into pure tones. Together they're called its spectrum. The 2 in front and the n at the end turn the raw result into strengths, in the unit of the sensor.

3. **Give every tone its frequency**

   The result has no scale yet. For that you need fs, the sample rate. This sensor measures 1000 times a second. Now every strength has its place in hertz, that's swings per second.

4. **Only the left half counts**

   Now plot the strength over the frequency. The right half is a mirror image of the left one. You can only measure tones up to half the sample rate, so stop reading at 500 Hz.

5. **Keep the lines in a function**

   We'll need this picture often. So I've put the same lines into a function called tones. It takes a signal and its sample rate, and it shows 0 to 100 Hz.

6. **Two tones stand out**

   Now we run it on the log of the test drive. The tallest line is at 33 Hz. That's the motor, it turns 33 times a second. The next one sits at 50, and that's hum from the mains.

7. **Look for numbers you know**

   There's a weak tone as well, at 66, twice the speed of the motor. So when something shakes, start with the numbers you know. Most lines will then have a name.
