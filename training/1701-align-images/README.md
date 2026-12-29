# Align two images

Put two photos of the same plate exactly on top of each other.

[Watch the video](https://matrust.dev/course/1701-align-images/) (1:20)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The same plate on two days**

   The rover photographed the same plate on two days. We want to know what has changed, but the camera never stands in the same place twice.

2. **Two photos are loaded**

   Both photos are already in the Workspace, day1 and day2. Finding the movement that fits one photo onto the other is called registration.

3. **Say which photo moves**

   Day two is the moving image, the one that gets shifted. Day one is fixed and stays as it is.

4. **Allow a shift and a turn**

   Choose Rigid. That means the photo may slide and turn, but it keeps its size and shape. Then press Register.

5. **Look at the overlay**

   Before puts both photos on top of each other as they are. That's an overlay, and here every bolt shows twice. After shows them aligned, and the bolts have moved closer together.

6. **Read the movement**

   The program turned the photo by about two degrees and moved it by about eleven pixels in each direction. The correlation went up, so the photos are more alike now.

7. **Keep the numbers**

   Export puts the result into the Workspace. We save its matrix, nine plain numbers that hold the whole movement.

8. **Not quite there yet**

   Some edges still show in two colours. So before you trust an alignment, look at the corners, where errors are largest.
