# Shape the loop by hand

Stop the rover at one point, with one gain.

[Watch the video](https://matrust.dev/course/1809-design-loop/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Stop at one exact point**

   Next to the mast the rover has to stop at one exact point. So the controller now looks at the distance, not at the speed.

2. **From speed to distance**

   The Control System Designer needs our two numbers again. The extra zero at the end adds up the speed, and that gives the distance.

3. **What a pole tells you**

   Each square is a pole of the closed loop. A pole tells how a movement dies out, and further left means faster. The line is the root locus, all the places the poles can reach with a different gain.

4. **A small gain creeps**

   With a gain of 1, the rover needs more than a minute to get there. We can do better, so type a gain of 20. The two poles move towards each other, and it arrives after 3 seconds.

5. **Drag the pole**

   Now take one pole with the mouse and drag it upwards, away from the middle line. The app works out the gain for it, and the time falls to one and a half seconds.

6. **Too much of a good thing**

   That was better, so why not go on? Let us take a gain of 200. The poles are far from the middle line, and that means swinging. The rover rolls 31 percent too far, and it doesn't settle any sooner.

7. **Go back to the better one**

   Undo brings the earlier gain back, and with it the calm stop. More gain helps only until the poles leave the middle line, and after that you need another idea.
