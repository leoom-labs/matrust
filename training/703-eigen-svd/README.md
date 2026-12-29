# See what a matrix does

Get natural frequencies with eig, and find weak spots with svd.

[Watch the video](https://matrust.dev/course/703-eigen-svd/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A body and a wheel on springs**

   Every corner of the rover can bounce. There's a body and a wheel, with a soft spring between them, and the tyre is a second spring, much stiffer. So how fast will this corner shake by itself?

2. **Masses and springs as matrices**

   M holds the two masses. S holds the springs. The minus signs are there because the body and the wheel pull on each other.

3. **eig finds the natural movements**

   eig looks for the movements that keep their shape while they swing. The root of each eigenvalue, divided by two pi, is a frequency in hertz.

4. **Two frequencies**

   We run it. The slow one, for the body, is 3.2 hertz, and the fast one is 37. Remember that one, because the motor turns 33 times a second at full speed.

5. **The columns say who moves**

   Each column of shape is one movement. In the first, the body moves and the wheel hardly does. In the second it's the wheel.

6. **svd shows how stiff it is**

   The singular values say how strongly S answers, from the stiffest direction to the softest. Both are far from zero, so every movement meets a spring.

7. **Lift the rover off the ground**

   In the air the tyre no longer pushes, so its spring drops out. One singular value is now zero. Body and wheel can move up together, and nothing holds them. The rank says the same: 1 instead of 2.
