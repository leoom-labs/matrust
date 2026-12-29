# Make a plot that explains itself

Give a curve its units, its names and something to compare it with.

[Watch the video](https://matrust.dev/course/601-first-plot/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A curve that leaves questions open**

   The rover drove through the hall for two hours, and this is its speed. But nothing in the picture says so. The time runs past seven thousand, but seven thousand what? And up here there's a one. One what?

2. **Show the time in minutes**

   The log counts in seconds. Divide by 60 right inside the plot command, and you get minutes.

3. **Name both axes, with the unit**

   Next, the names. xlabel writes the one at the bottom, and ylabel the one on the left. The unit goes in brackets behind the name.

4. **Run the script again with F5**

   F5 draws it again. If the figure stays behind the editor, Alt+Tab brings it up. Now the axis says minutes, and the drive ends at 120. And the one up here means one metre per second.

5. **Add the average as a second line**

   Is that fast or slow? An average would help. yline draws a flat line across the plot, and the first curve stays. Its height is the mean of the speed.

6. **Add a legend, a title and a grid**

   Two lines need a legend. The names go in the order the lines were drawn. Then a title, a grid to read values from, and some room at the top.

7. **Look at it like a stranger would**

   Once more, F5. The legend says which line is which. The average is a bit above 0.6. Most of the curve is higher, but every stop counts too.

8. **Save the script**

   The star means that these changes aren't saved, and F5 doesn't save them. So press Ctrl+S, and the star is gone. Now one short file draws the whole picture.
