# Refine a mask

Clean up a mask step by step and turn the steps into a function.

[Watch the video](https://matrust.dev/course/1606-refine-mask/) (1:32)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One recipe for all twelve photos**

   One threshold fits this photo, but others have shadows. An adaptive threshold compares each pixel with its own surroundings. It also catches the rough paint, so we get 365 pieces.

2. **Morphology changes the shape**

   Morphology moves the edges of a mask with a small disk, here with a radius of 2 pixels. Close grows the mask and shrinks it back, which shuts small cracks in the bolts.

3. **Open removes what is too thin**

   Open does the opposite. Whatever the disk doesn't fit into disappears. With a radius of 22 pixels it fits into a bolt head, but not between the lines of the name plate. Eleven regions are left.

4. **Let the edge find its place**

   An active contour is a closed line that creeps towards the edge of the object. Here it grows out to the washers.

5. **Take a step back**

   That looks better, but in uneven light the line creeps too far. Undo takes the last step out of the list again, and the clean heads are back. We only want to count.

6. **Turn the steps into a file**

   Generate script writes the whole list as a function, and I'll call the file find_bolts.

7. **Let the function count**

   In the Editor, the file starts with a few notes and a call for this one photo. Replace it with a short function of our own, which returns the mask and the number of regions.

8. **Ask for the number**

   find_bolts gives 11 for this plate, the same number as the app. Try a recipe on more than one photo before you trust it.
