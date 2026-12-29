# Find the minimum of a function

Let a solver find the speed that needs the least energy.

[Watch the video](https://matrust.dev/course/801-optimize/) (1:27)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Three numbers describe the losses**

   How fast should the rover drive to get the most out of one battery? Our test gave us three numbers. A force of about 6 newtons, 24 more for every metre per second, and 12 watts for the computer and the lamp.

2. **Ctrl+K opens the Optimize app**

   Creeping wastes energy, and so does racing. The app Optimize looks for the best speed in between.

3. **Type the energy for one metre**

   Here goes the energy for one metre, and x is the speed. The last part is the 12 watts divided by the speed. It grows when we creep.

4. **Give the solver a place to start**

   The solver walks downhill from a start point. I take 1 metre per second, a sensible guess, and press Run.

5. **The best speed is 0.70 m/s**

   We get 0.70 metres per second, for about 40 joules a metre. A positive exit flag means that the solver is happy with it.

6. **The objective map shows the valley**

   The objective map shows why. There's one valley, and the red line marks its lowest point.

7. **A bad start gives a wrong answer**

   What happens if I start at 3, far away from the valley? The solver steps across zero, and x runs off to a huge negative speed. Now the exit flag is negative. Look at it before you believe an answer.

8. **Keep the search as a script**

   We go back to 1 and run it again. Generate script writes the whole search into a file, and we call it cost dot m. Enter saves it. Now it's part of our project.
