# Solve a system of equations

Find several unknowns at once with the backslash.

[Watch the video](https://matrust.dev/course/701-linear-system/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The mast pulls the weight to one side**

   Four wheels carry the rover's 30 kilograms. But the mast stands at the front left, and the battery sits further back. So what does each wheel carry?

2. **One row for each equation**

   Four unknown loads need four equations, one in each row of A. Together, the wheels carry everything. The rover doesn't tip, forwards or sideways. On a flat floor, both diagonals carry the same.

3. **b holds the right-hand sides**

   The other side of every equation goes into b. First the total weight, then the pull of the parts to the front and to the left, and a zero.

4. **The backslash solves it**

   A backslash b finds all four loads at once. Save it, press F5, and here they are, in the order of the columns. The front left wheel carries the most, 8.2 kilograms.

5. **Put the answer back in**

   Always check it. Multiply A by the answer and take away b. That's the residual. Fourteen zeros after the point, so it's only rounding.

6. **A row that adds nothing new**

   Here's a common mistake. I swap the last row for another true sentence: the rear wheels carry 14.6 together. Now the matrix is singular, and there's no answer.

7. **rank counts the useful rows**

   The rank says why. It's 3, so only three rows say something new. The load at the back already followed from the first two.

8. **The loads, seen from above**

   In two rows, our first answer looks like the rover from above. The front left wheel carries 1.4 kilograms more than the rear right one.
