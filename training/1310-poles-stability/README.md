# Check that a filter is stable

Find the poles, read them, and avoid a trap with rounded numbers.

[Watch the video](https://matrust.dev/course/1310-poles-stability/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A sharp filter can run away**

   The rover has a bandpass that picks out one bearing. Its edges are this steep because it feeds its own output back in. Such a filter can run away, so let's check it before we rely on it.

2. **Pole-zero shows the inside of the filter**

   Open Pole-zero. The crosses are the poles, and they belong to the feedback. The big circle is the border. While every cross lies inside it, the filter is stable.

3. **Close to the border, but inside**

   Ours sit very close to it. That's normal for a narrow band. The closer a pole gets, the sharper the filter, and the longer it rings.

4. **Info gives the answer in one word**

   If you can't tell by eye, open Info. Stable, yes.

5. **Check the coefficients in the file**

   The file holds the coefficients b and a, and the poles are the roots of a. The largest one is about 0.996 from the centre. Below 1 means stable.

6. **The trap: rounded coefficients**

   Now the trap. Say a small controller takes the numbers with four decimals only. We round a, and the largest pole moves to 1.05. It's outside.

7. **What an unstable filter does**

   We send one knock through the rounded filter. In a healthy filter, the answer dies away. This one grows and never stops.

8. **Check the numbers you really use**

   So the design was fine, and the rounding broke it. Check the poles of the numbers that end up in the machine.
