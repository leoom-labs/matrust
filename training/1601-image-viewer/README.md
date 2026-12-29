# Look into an image

Read single pixels, zoom in and measure a distance in a photo.

[Watch the video](https://matrust.dev/course/1601-image-viewer/) (1:10)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A photo of a bolted steel plate**

   The rover looks at steel plates now. This is the first of twelve photos, and one day a program should tell us where a bolt is missing. A complete plate has twelve.

2. **An image is a grid of numbers**

   Every photo is a grid of tiny squares, called pixels. Move the mouse over one, and the line below shows its row, its column and three numbers, for red, green and blue. They go from 0 to 255.

3. **Compare metal and paint**

   The bolt is bright, so all three numbers are high. On the painted plate they're lower, and blue is the largest. A program sees nothing but such differences.

4. **Zoom in with the mouse wheel**

   Now turn the wheel over a bolt. The zoom keeps the point under the mouse in place, and the small map shows which part you're looking at. Fit brings the whole photo back.

5. **Measure a distance**

   How far apart are two bolts? Choose Distance, and drag from the middle of one bolt to the middle of the next. That's about 234 pixels.

6. **Keep that number in mind**

   The zero degrees behind it tell us that this row is level. Pixels aren't millimetres, but they tell us how large a bolt is and where the next one should be. That's what our program will need.
