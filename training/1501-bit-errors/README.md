# Read a bit error curve

See how many bits a radio link loses, and pick a modulation.

[Watch the video](https://matrust.dev/course/1501-bit-errors/) (1:26)

## Files

You begin with an empty folder. [finish](finish/) shows what you have at the end.

## Steps

1. **Some bits arrive wrong**

   The rover sends its reports by radio, and noise turns some of the bits around. Our signal is 12 decibels above the noise, counted for every bit. We accept 1 wrong bit in 1000.

2. **Bit Error Rate Analysis knows the theory**

   Bit Error Rate Analysis knows how many bits get lost. We begin with PSK and 4 points, a slow but safe choice, at levels from 2 to 12 decibels.

3. **The curve falls fast**

   Add dataset draws the curve. Mind the scale: from a hundredth down to a thousandth, there are ten times fewer errors.

4. **Read the number at 12 decibels**

   The table has the exact numbers. At 12 decibels it's 9 wrong bits in a billion. That's far better than we need, so each symbol can carry more bits.

5. **Add two more curves**

   A symbol of PSK 4 carries 2 bits. QAM 16 carries 4 bits, so it's twice as fast, and QAM 64 carries 6. More points sit closer together, so noise mixes them up more often.

6. **Compare them at our level**

   QAM 64 loses about 1 bit in 100. That's too many. QAM 16 loses 1.4 in 10000, and that's inside our limit.

7. **Keep the choice in a script**

   So the rover sends with QAM 16. We write it down in link.m, with the level of the signal and the limit for wrong bits, and the next lessons start from there. That's our radio link.
