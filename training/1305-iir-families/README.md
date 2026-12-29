# Choose an IIR method

Get a much lower order, and know what you pay for it.

[Watch the video](https://matrust.dev/course/1305-iir-families/) (1:30)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The Butterworth needs order 13**

   Our lowpass keeps every limit we set, but its order is 13. That's a lot of work for every sample. Is there a cheaper method?

2. **Chebyshev I needs order 6**

   The Filter Designer still has the same limits. Pick Chebyshev I and leave the order on Minimum. It drops from 13 to 6.

3. **The price is ripple**

   Here's the price. In the part we keep, the curve waves by the 1 decibel we allowed. In return it falls faster at the edge.

4. **Elliptic needs only order 4**

   Elliptic goes one step further, and order 4 is enough. It ripples in the part we stop too, but stays under our line at 40.

5. **A steep edge delays unevenly**

   Group delay says how long a tone stays in the filter. The motor at 33 Hz comes out after 7 samples, but at 80 Hz it takes 22. That smears a sharp knock.

6. **Bessel keeps the shape**

   Bessel goes the other way. It has no minimum order, so I've set 4. Mind the scale. Every tone up to 80 Hz waits a little over 3 samples, so a knock keeps its shape.

7. **Bessel hardly stops anything here**

   Now the magnitude. It falls so gently that nearly a quarter of the bearing at 180 Hz gets through. At 120 Hz we wanted 40 decibels, and here it's about 5.

8. **Which one to take**

   So which one? Bessel when the shape of a knock matters. Elliptic for a steep edge with little work. I start with Butterworth and change when the order gets too high.
