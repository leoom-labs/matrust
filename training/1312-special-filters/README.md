# Get the envelope of a signal

Turn a swelling tone into one line, and see how fast it changes.

[Watch the video](https://matrust.dev/course/1312-special-filters/) (1:33)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The tone swells, and we want its outline**

   This is the tone of the rover's bearing, cut out with a bandpass. It swells and fades about three times a second. I'd like one smooth line along the top, the envelope.

2. **Choose the Hilbert transformer**

   The Filter Designer has a filter for that, the Hilbert transformer. It moves every tone by a quarter of a wave and leaves its strength alone.

3. **Set the order and the band**

   Order 40 is enough here, with a band from 100 to 400 Hz, so the bearing at 180 sits well inside. There the curve stays flat, at 0 dB.

4. **Apply it to the bearing's tone**

   The signal is called band. With filter, the result lands in y. It comes out 20 samples late, half the order.

5. **Combine both to get the envelope**

   We shift the tone by those 20 samples and join the two with hypot. Where one wave crosses zero, the other is at its peak, so the wave itself disappears. What's left is the outline.

6. **Design a second filter for the slope**

   When a bearing fails, the outline jumps, so we want its slope. I keep the first filter, because the next one is called b too. Then we choose Differentiator, with order 20, and good up to 400 Hz.

7. **See when the shaking grows**

   Export brings the coefficients, as b again. Run them over the envelope and multiply by the sample rate, for the change per second. Above zero the shaking grows, below zero it fades.

8. **Keep both filters**

   Both filters go into one file, with the envelope, which we'll watch from drive to drive.
