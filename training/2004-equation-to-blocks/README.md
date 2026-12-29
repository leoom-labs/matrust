# Turn an equation into blocks

Build a spring and a damper from two integrators and feedback.

[Watch the video](https://matrust.dev/course/2004-equation-to-blocks/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Say the equation in words**

   A wheel of the rover hits a stone, and I want to see how the body moves. The script suspension has the numbers. The rule is short: mass times acceleration is the push minus the damper and minus the spring.

2. **Add the forces**

   All blocks are on the canvas already. The sum block has three signs, a plus for the push and two minuses. Divide its result by the mass, and that's the acceleration.

3. **Integrate twice**

   An integrator adds up acceleration, which gives speed. The next one adds up speed, which gives height, and the scope will draw it.

4. **Bring the speed back**

   The damper pushes harder the faster the body moves, so it needs the speed. Its force runs back to one of the minus signs. That's called feedback.

5. **Bring the height back**

   The spring needs the height and takes the other minus. Now the circle is closed.

6. **Push with thirty newtons**

   The push is thirty newtons. I run two seconds and open the scope. The body goes up by one centimetre, but first it swings half as far again and needs almost a second to calm down.

7. **Compare with the script**

   From top to top it takes 0.3 seconds, a little more than three swings per second. Our script had 3.2 hertz, so it fits. If one sign were wrong, the curve would run away.
