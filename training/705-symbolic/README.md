# Let the computer do the algebra

Work with formulas first, and put the numbers in at the end.

[Watch the video](https://matrust.dev/course/705-symbolic/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A formula instead of a number**

   The rover has to climb ramps. How much force does that take? I don't know the angle yet, and the weight may change. So we work with a formula.

2. **syms makes the names symbols**

   syms turns these four names into symbols. They stand for a number without having one. On a slope the weight has two parts. One pulls the rover back, the other presses it on the ground.

3. **Run it, and formulas come back**

   We press F5, and get formulas back instead of numbers.

4. **simplify tidies up**

   A quick check. Both parts squared and added must give the full weight squared. That's hard to see in this long line. simplify knows the rule for sine and cosine, and both are gone.

5. **Add the force to roll, then diff**

   The rover also needs a little force to roll at all. That's F0, and this line adds it. diff then says how fast the force grows with the angle.

6. **Read the two results**

   We save the script and run it again. Here's the whole force, and its growth is a cosine. So on a ramp, the first degrees cost the most.

7. **Put in the numbers**

   subs puts in 30 kilograms and an angle of 10 degrees, in radians. double makes an ordinary number of it. That's 57 newtons.

8. **Check it without symbols**

   The same calculation in plain numbers gives 57 as well, so the formula is right. On the flat it's 5.9, so this ramp takes almost ten times the force.
