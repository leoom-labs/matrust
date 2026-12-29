# Calculate the heat in a plate

Draw the plate, let the motor heat it, and find the hottest place.

[Watch the video](https://matrust.dev/course/810-heat-plate/) (1:31)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Almost 18 watts go into the plate**

   The rover's motor sits on a plate that takes its heat. Our model says almost 18 watts, so let's plan with 20.

2. **Draw the plate, then type its size**

   The PDE Modeler solves this for any flat shape. PDE is short for partial differential equation. Draw a rectangle, no matter how big, and type the real size, 20 by 20 centimetres.

3. **A second rectangle for the motor**

   The motor covers 4 by 4 centimetres, so that's our second rectangle. Decompose cuts the drawing into faces, so each part can get its own heat, and the motor is face 2.

4. **Keep the edges at 20 degrees**

   The frame stays as cool as the hall. So the first edge of the plate gets 20 degrees, and this button gives the other three the same. So only the inside can warm up.

5. **What conducts, and what heats**

   c says how well the plate conducts. 3 millimetres of aluminium make 0.6. f is the heat that comes in. 20 watts on 16 square centimetres is 1.25, for face 2 only.

6. **Mesh first, then Solve**

   Generate mesh cuts the plate into triangles, with small ones around the motor. Solve finds the temperature at every corner.

7. **Read the hottest place**

   It's hottest right under the motor. The range ends at 30 degrees, only 10 above the hall. The motor itself is much hotter.

8. **Keep the temperatures**

   Export brings the result into the Workspace. We save all the points together with their temperatures, and the project has a new file.
