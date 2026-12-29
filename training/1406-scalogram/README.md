# See when a tone occurs

Read a scalogram, and know which part of it you can trust.

[Watch the video](https://matrust.dev/course/1406-scalogram/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One length never fits every tone**

   This is the rover's start again. The spectrogram cut it into pieces of one length. Early on, a piece holds two or three swings, later more than a dozen. Slow tones need longer pieces.

2. **Open the Time-Frequency Analyzer**

   The Wavelet Time-Frequency Analyzer works without pieces. Choose the signal, run. Then untick normalised frequency, so the scale is in hertz, and enter the sample rate.

3. **Every tone gets its own length**

   This picture is called a scalogram. It shows how well a wavelet of each length fits at each moment. The long ones at the bottom find slow swings, the short ones at the top find fast ones.

4. **All three tones in one picture**

   You know these lines. The strong one is the motor, with twice and ten times its speed above it. This time all three are clear, and we didn't have to choose a length.

5. **Read a single moment**

   Point at the line of the motor, at 4 seconds. Down here you read the time and the frequency. It's about 19 Hz, so the motor turns 19 times a second.

6. **Don't trust the pale part**

   The pale part under the dashed line is the cone of influence. There the wavelet reaches past the start or the end of the log. This patch may be the motor, or it may not. Nobody can tell.

7. **Slow tones need a long log**

   The longer the wavelet, the wider the pale part gets. So if you're after something slower than 1 Hz, record for longer than ten seconds.
