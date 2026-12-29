# Add a lead to gain phase

Stop faster without rolling past the point.

[Watch the video](https://matrust.dev/course/1810-lead/) (1:08)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Fast, but it rolls too far**

   The rover should stop at a point faster than before. With a gain of 100 it is quick, but it rolls 17 percent too far.

2. **The reason is in the margin**

   The phase margin is 51 degrees. The correction comes late, and the rover has already passed the point.

3. **Add a lead**

   A lead makes the controller look ahead. Besides the distance itself, it reacts to how fast that distance shrinks.

4. **One zero and one pole**

   It has a zero, where looking ahead begins, and a pole, where it ends. We choose 5 and 20, around the speed of our loop.

5. **Give the gain back**

   For slow movements, a lead with these numbers is four times weaker. So we raise the gain from 100 to 400, and slow movements are as strong as before.

6. **More margin**

   The phase margin is now 76 degrees. In the lower curve, the drop starts later than before.

7. **Look at the stop**

   The rover stops after 0.56 seconds, and it doesn't roll past the point any more.

8. **Save the lead**

   We save the gain, the zero and the pole in lead.mat. When more gain only brings more swinging, add phase first.
