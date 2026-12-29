# Draw your own frequency response

Lift the weak end of a sensor back up with a filter of your own.

[Watch the video](https://matrust.dev/course/1313-any-shape/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The sensor gets weak at high tones**

   The rover's shaking sensor doesn't treat all tones alike. Low ones come through in full, but at 500 Hz only 38 % is left. A filter can lift that end.

2. **The filter has to do the opposite**

   We need one divided by the sensor's curve, at six frequencies from 0 to 500 Hz. So the filter leaves low tones alone and makes the highest ones 2.64 times larger.

3. **Choose Arbitrary magnitude**

   No standard shape fits that, but Arbitrary magnitude, further down, takes any curve you give it.

4. **Type the curve as two lists**

   The frequencies are already the ones we want. The amplitudes are our six numbers.

5. **Take a method without the dips**

   Between our points the curve dips by 3 dB. Least-squares follows the line much better, so I switch to it.

6. **Weigh the low tones more**

   Most of the rover's shaking lies below 100 Hz. With weights, that part counts ten times as much as the rest. Now the filter is almost flat there and then climbs steadily.

7. **Check sensor and filter together**

   We export b and a to the workspace. Sensor times filter is what comes out, so let's draw that. The sensor alone drops to 0.38. Together they stay within 5 % of 1.

8. **Keep the correction with the sensor**

   The coefficients go into a file, for every log of this sensor. One warning: the filter lifts the noise as well, so correct only as far as you need.
