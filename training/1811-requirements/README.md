# Design against requirements

Turn two wishes into limits you can see.

[Watch the video](https://matrust.dev/course/1811-requirements/) (1:13)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Good enough needs a number**

   When is the stop at the mast good enough? We say it has to be over within one second, and the rover may roll 5 percent too far at most.

2. **Enter the two limits**

   Tick the settling time and enter 1 second, because that is our limit for the stop. Then tick the overshoot and enter 5 percent. From now on the app checks both.

3. **The shaded part is forbidden**

   The app shades every place where a pole would break one of the limits. Only the bright part on the left is allowed.

4. **Gain alone never gets there**

   With gain alone, the poles move up and down on this line. It never touches the bright part, so no gain can do the job.

5. **Put the lead back in**

   Now we put the lead back in, with the three numbers from lead.mat. The line moves to the left, and all three poles are allowed.

6. **Read the verdict**

   Both requirements say pass. The rover stops in 0.56 seconds and doesn't roll too far.

7. **How far can we go?**

   Now drag the upper pole further up, almost to the edge of the bright part. The stop gets quicker, and both limits still hold.

8. **Save the new gain**

   We round the new gain to 600 and save it in lead.mat. Write your limits down first, and you know when to stop tuning.
