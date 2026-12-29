# Play with a parameter

Change the damper and see how the rover takes a bump.

[Watch the video](https://matrust.dev/course/807-ode-parameters/) (1:26)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The rover hits a bump**

   A wheel of the rover hits a bump, and the body sits 2 centimetres too high. This file has the numbers for the mass, the spring and the damper. But is the damper strong enough?

2. **The motion in one line**

   We open Solve ODE again, remove the example and type the motion as one line. Two dashes mean the acceleration, and one dash the speed. The spring and the damper bring the body back.

3. **Three parameters**

   The mass is 6.7 kilograms, and a click adds the next one. Our spring has 3000 newtons per metre, the number from the file, and the damper has 60.

4. **The start**

   We start 2 centimetres high, without any speed. One second is long enough to watch it.

5. **Hide the speed**

   The big curve is the speed. A click in the legend hides it. Now we see the height. The body drops 1 centimetre too far, and then it keeps swinging.

6. **Every swing is a turn**

   The phase plane shows height and speed in one picture. Every swing is one turn of the spiral, and in the middle the body is at rest.

7. **A stronger damper**

   We change the damper to 200, and the spiral is almost gone. Against time, the body comes down once and stays calm.

8. **Keep the answer**

   Generate script keeps all this in a file, and its name is bump.m. So the rover needs a damper more than three times as strong.
