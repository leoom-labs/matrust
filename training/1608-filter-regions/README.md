# Keep only the objects you want

Filter regions by area and shape until only the bolts are left.

[Watch the video](https://matrust.dev/course/1608-filter-regions/) (1:01)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Fifteen regions, eleven bolts**

   The mask still holds more than bolts. There's the name plate, and there are three specks. They would spoil every count, so they have to go.

2. **Filter by area**

   Tick Area, and ask for at least 1000 pixels. The specks turn grey, which means they no longer count.

3. **Twelve is the wrong answer**

   Now the app reports 12 regions, and a complete plate has twelve bolts. But one of them is the name plate. A number can look right for the wrong reason.

4. **Filter by shape**

   So add a second filter, Eccentricity, with a maximum of 0.5. Round objects stay far below that, and the long name plate lies above it.

5. **Eleven bolts**

   That leaves 11 regions, and each of them is a bolt.

6. **Export the filtered mask**

   Give the mask its name, and export it to the Workspace.

7. **Replace the old file**

   Saved under the same name, it replaces the first version. From here on the file holds bolts and nothing else.
