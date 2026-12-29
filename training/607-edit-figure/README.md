# Change a figure without code

Fix a title, the limits and a line by hand, and take it back.

[Watch the video](https://matrust.dev/course/607-edit-figure/) (1:31)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Almost ready for the report**

   The plot of the rover's long drive goes into a report. But the title doesn't say which drive that was, and the battery curve falls through its whole panel, as if it ran empty.

2. **Click a tile name to choose a plot**

   We fix that by hand. Click the name of a tile, not the plot, and an orange frame shows what you'll change. Then open Properties.

3. **Say more in the title**

   Here's the title, and we add the date. Nothing happens in the figure until you press Apply changes.

4. **Set the limits of the voltage axis**

   The battery is next. Choose tile 3, open Properties again, and turn off the automatic limits. It's a 24 V battery, so the axis starts at 24 and ends at 26.

5. **Make the line thicker**

   The line itself is on the Series page. Tick Custom line width, and give it 3 points, so that it shows on a bad print. Then we apply both.

6. **Look at the result**

   The panel runs from 24 to 26 V now, and the battery stays well above the bottom. The title has its date as well.

7. **Undo goes back one Apply**

   Undo takes back everything from the last Apply, here the limits and the line. Redo brings both back.

8. **The star means: not saved yet**

   The star behind the name means that the figure isn't saved. The script doesn't know our changes, so if you run it again, it draws the old plot. Save the figure, and they stay.
