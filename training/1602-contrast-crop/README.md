# Fix the contrast and crop

Make a dark photo readable and keep only the part you need.

[Watch the video](https://matrust.dev/course/1602-contrast-crop/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Photo five is far too dark**

   Some photos turn out too dark to use, like number five here. A bolt is missing on this plate, but it's hard to spot.

2. **The histogram shows why**

   The histogram counts how many pixels have each brightness. All of them crowd at the dark end, so there's hardly any contrast, the difference between dark and bright.

3. **Stretch the data range**

   Data range takes the darkest and the brightest value in the photo and spreads them from black to white. Better, but a few very bright pixels still hold the rest down.

4. **Let one percent go**

   Saturate 1% leaves out the most extreme one percent before it stretches. Now every bolt is there, and so is the gap in the bottom row.

5. **Look at the limits**

   These are the limits for red, green and blue. What lies below the first number turns black, and what lies above the second turns white. The photo itself stays as it was.

6. **Crop away the ground**

   We only need the plate. Choose Crop, and drag a frame inside its edge. The ground is gone. The limits follow by themselves, because now only the plate counts.

7. **Export the picture**

   Give it a short name, and send it to the Workspace, where every command can use it.

8. **Save it with the project**

   This line writes the variable into a picture file. Next we'll search that file for bolts. I always keep the original photo too, because a crop can't be undone.
