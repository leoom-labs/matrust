# Set the edges of the plate

Hold an edge at 20 degrees or close it, and compare the heat.

[Watch the video](https://matrust.dev/course/812-pde-boundary/) (1:16)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The plate with the shaft hole**

   The mounting plate of the rover's motor has a hole for the shaft now, and its numbers wait in a file, all in centimetres. That's the plate in the PDE Modeler, with the motor's 20 watts. Only the edges are left.

2. **Dirichlet holds an edge at a value**

   Every edge needs a rule. Dirichlet means we hold the edge at a value. Here all four sides stay at 20 degrees, like the hall.

3. **Solve the first case**

   We solve this first case. The hottest place is beside the shaft hole, with 29.6 degrees.

4. **Neumann says how much heat passes**

   But the plate touches the frame only on the left and on the right. Neumann says how much heat passes through an edge. Zero means the edge is closed, and that's our rule for the top.

5. **Close the bottom and solve again**

   The bottom edge gets the same rule. We solve it again and look at the hottest place. Now it's 31.6 degrees, 2 more than before.

6. **The lines show where the heat goes**

   Contour draws lines of equal temperature. They meet the closed edges at a right angle, so no heat leaves there. It all flows to the two sides.

7. **Keep the edges with the shape**

   Edges 2 and 4 are held, edges 1 and 3 are closed. We add that to the file, and the plate is complete.
