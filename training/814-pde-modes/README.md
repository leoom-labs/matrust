# Find the modes of a membrane

See how the rover's cover can swing, and keep it off the motor.

[Watch the video](https://matrust.dev/course/814-pde-modes/) (1:34)

## Files

This lesson needs no files.

## Steps

1. **A cover of tight cloth**

   The rover gets a cover of tight cloth. The motor shakes at 33 hertz, and the cover must not swing along. So we need its modes, the shapes in which it swings.

2. **Draw the cover**

   In the PDE Modeler we draw the cover, 0.5 metres wide and 0.4 metres deep. Decompose finds its four edges.

3. **The frame holds all four edges**

   A frame holds the cloth all around. Dirichlet with 0 means that an edge can't move, and Apply to all unassigned gives the same rule to the other three.

4. **Eigen looks for the modes**

   Of the four types here, Eigen looks for the modes. For c we enter the tension divided by the weight per area, 150 here. We search the range from 0 to 50000.

5. **The first mode**

   We press Solve, the app works for a moment, and finds three modes in the range. 3-D surface shows them from the side. In the first, the whole cloth swings as one piece.

6. **The second and the third mode**

   The second mode has two halves, left and right, and they swing against each other. In the third, it's the front and the back.

7. **The third mode is as fast as the motor**

   Export brings the modes to the workspace, and this line turns them into hertz. The third one has 33, and that's the motor.

8. **Pull the cloth tighter**

   A tighter cloth swings faster. We raise c to 250, solve, export, and ask for the hertz once more. Now only one mode is left in the range, at 25.3 hertz, far from 33.
