# Choose the kind of model

Two numbers that say what the motor is like.

[Watch the video](https://matrust.dev/course/1803-model-types/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Numbers that say nothing**

   Our first model copies the rover well. But its four numbers don't tell us anything about the motor.

2. **Start from physics**

   So we take another kind. The process model already knows how simple machines behave, and only looks for the numbers of ours. We add it to the list.

3. **Describe the machine**

   One pole stands for one thing that takes time, here the mass that has to get moving. The motor answers at once, so we take the delay out.

4. **The gain**

   The app finds the numbers at once. Kp is the gain: each volt more makes the rover 0.0522 metres per second faster.

5. **The time constant**

   Tp1 is the time constant, almost 0.2 seconds. After that time, the rover has made 63 percent of a jump in speed.

6. **Compare the two models**

   Both models reach 98 percent. The new one needs two numbers instead of four, and we know what they mean.

7. **Ask the data sheet**

   Our script rover.m gets the same two numbers from the data sheet of the motor. The gain is 0.0522, and the time constant is 0.197. The measurement agrees.

8. **Save gain and time constant**

   We export this model as well, so that the Command Window can use it. Both numbers go into motor-model.mat. When a simple model fits as well as a complicated one, take the simple one.
