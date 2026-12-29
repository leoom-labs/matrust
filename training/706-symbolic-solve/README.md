# Solve equations with symbols

Turn a formula around, and write it for your report.

[Watch the video](https://matrust.dev/course/706-symbolic-solve/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **How steep may a ramp be?**

   Our motors push the rover with 204 newtons at most. What's the steepest ramp it can climb? This script has the formula for the force. Now we need the angle that goes with it.

2. **solve turns the formula around**

   Fmax is a new symbol for the strongest push. solve looks for the angle where both sides are equal. Mind the two equals signs, that's how you write an equation.

3. **There are two answers**

   The first one is what we're after. The second one adds pi, which is half a turn. No ramp looks like that, but the sine doesn't know it.

4. **Put the numbers in**

   Mass, gravity, the force to roll and those 204 newtons go in at once. The motors can do 42 degrees. On a real ramp the tyres may slip long before that.

5. **The formula for the report**

   latex writes the formula in the language of scientific papers. Copy this line into your report, and it prints as a proper fraction.

6. **From s back to time**

   Now the motor. Its answer to a voltage is often written with an s, as a Laplace transform. ilaplace turns that back into a speed over time. The part with the e fades away, and what's left is the final speed.

7. **See the curve**

   With the rover's numbers in it, fplot can draw the formula. After one second it's almost at the top speed, 1.25 metres per second.
