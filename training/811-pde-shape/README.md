# Draw your own shape

Cut a hole for the motor shaft into the mounting plate.

[Watch the video](https://matrust.dev/course/811-pde-shape/) (1:32)

## Files

You begin with an empty folder. [finish](finish/) shows what you have at the end.

## Steps

1. **The shaft goes through the plate**

   The rover's motor sits on a plate, and its shaft goes right through it. The shaft has a radius of 1 centimetre, so the heat has to flow around a hole. We draw this shape in the PDE Modeler.

2. **Draw the plate, then type its size**

   First the plate, no matter how big. Then we type the real size, 20 by 20 centimetres, and fit the view so that we see all of it.

3. **Snap puts corners on round numbers**

   Snap pulls the mouse onto round numbers. So the place of the motor is easy to draw, and it comes out at 4 by 4.

4. **A circle for the shaft**

   A rectangle won't do for a round shaft. For a circle, start in the middle and pull outwards. The centre is at 7 and 8, right in the middle of the motor, and the radius is 1 centimetre.

5. **Plus joins, minus cuts**

   By itself the app adds up all shapes, and the hole would be filled again. The set formula changes that. Plate plus motor, minus the circle.

6. **Decompose finds the faces**

   Decompose works out which pieces are left and gives each one a number. F1 is the plate, F2 is the part under the motor. The hole has no number, because nothing is there.

7. **The mesh leaves the hole free**

   A mesh makes it visible, because the app fills only real material with triangles. Not one of them lies inside the hole.

8. **Keep the numbers of the shape**

   This app can't store a drawing, so we note its numbers. Only 12.9 square centimetres touch the motor now. We save all four, and the next calculation can start from this file.
