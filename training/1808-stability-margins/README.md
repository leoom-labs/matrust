# Read the stability margins

How much delay can the speed control take?.

[Watch the video](https://matrust.dev/course/1808-stability-margins/) (1:14)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Control over the radio?**

   Could the base station control the speed by radio? Every message would arrive a tenth of a second late. That is a delay, and it can make a good controller swing.

2. **The loop with and without delay**

   We multiply the controller and the motor, and get the whole way round the loop. The second one also goes through the radio. Now the Linear System Analyzer can compare them.

3. **Plenty of room without the radio**

   The lower curve says how late the answer comes, as an angle. At 180 degrees a correction would push the wrong way. We are 90 degrees away from that. This is the phase margin.

4. **The radio eats the margin**

   With the radio, only 29 degrees are left. Many engineers want 45 or more.

5. **The gain margin**

   The gain margin says how much stronger the controller may get before the loop swings for good. It is 3.4 decibels, about one and a half times. Without the radio there is no such limit.

6. **Both margins in one picture**

   Now look at the same loop in another way. A Nyquist plot draws it as one curve. This point, minus one, is where the swinging starts. The curve with the radio passes close to it.

7. **Decide where the loop lives**

   So the speed control stays on the rover, and only the target goes over the radio. Check the margins before you add a delay to a loop.
