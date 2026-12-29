# Split a signal without wavelets

Let EMD and VMD find the borders in the signal itself.

[Watch the video](https://matrust.dev/course/1405-split-methods/) (1:18)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Motor and hum in one part**

   Wavelet levels have fixed borders. Here the motor and the hum from the mains share the part S3. The app has methods that take their borders from the signal.

2. **Take off the fastest swing first**

   The first one is EMD. It follows the peaks and valleys of the curve, takes off the fastest swing, and starts again with the rest. Each part is called a mode, and here it has the name IMF.

3. **EMD mixes close tones**

   But the first mode has 94 % of the energy, and its spectrum shows three tones. All three are too close together for this method.

4. **Ask for a number of tones**

   VMD works the other way round. You say how many modes you want, and it looks for that many narrow tones at once. We know three tones, so we ask for 4 and have one to spare.

5. **Every tone has its own mode**

   The first mode is the motor, at 33 Hz. The third is the hum, at 50, and the fourth is twice the motor. Only the spare one is nearly empty.

6. **Take the hum out**

   Now you can untick the hum. Grey is the log, and orange is the log without it. The slow swelling is gone too, so it came from the hum.

7. **Count first, then split**

   EMD needs no number, but it can mix tones. VMD keeps them apart, if you ask for enough modes. So count the tones in the spectrum before you split.
