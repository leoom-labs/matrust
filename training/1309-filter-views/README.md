# Read phase, delay and step

See how late a signal comes out, and what becomes of a jolt.

[Watch the video](https://matrust.dev/course/1309-filter-views/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The curve shows how much, not when**

   The rover's lowpass takes the noise out of the shaking signal. This curve shows how much of each tone gets through. It doesn't show when. For that, there are more tabs.

2. **Phase: every tone comes out later**

   Open Phase. The line falls because the filter holds every tone back. Where it's straight, they all wait equally long. But it gets steeper towards 80 Hz, so those tones wait longer.

3. **Group delay: how long, in samples**

   Group delay says the same thing as a number. At 33 Hz, where the motor is, it's about 16 samples, so 16 milliseconds here. At the edge of the band, it's about twice as much.

4. **Step: what happens after a jolt**

   Step is my favourite for a machine that drives over things. The input jumps from 0 to 1. The output gets there late, and it shoots 20 % too far before it settles.

5. **Impulse: how long a knock rings on**

   Impulse sends one single knock through the filter. One knock goes in, and a whole row of waves comes out. Keep that in mind when you count knocks.

6. **Ask the saved filter for its delay**

   The same filter lies in the project as lowpass.mat, so we can ask it for numbers. We give grpdelay two frequencies, 33 and 80 Hz. About 16 and 32 samples, as in the curve.

7. **Look at the delay first**

   And that's the habit I'd keep. Before you compare a filtered signal with anything else in time, look up its delay.
