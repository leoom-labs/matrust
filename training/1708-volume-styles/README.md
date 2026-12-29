# Show surface or inside

Use three views of one scan and know what each one shows.

[Watch the video](https://matrust.dev/course/1708-volume-styles/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One scan, three materials**

   In this scan of a gear box there's a housing, there are gears, and there are shafts. From outside we see only the housing, so we need other views.

2. **Show the brightest voxel**

   Choose Maximum intensity, MIP for short, from the list of styles. Every point now shows the highest number along the line of sight. That's a maximum intensity projection, and the shafts shine because they're the densest part.

3. **What this view can't tell**

   While it turns, you can't tell front from back. It's good for finding things, and less good for their shape.

4. **Draw a surface**

   An isosurface is like a skin. It lies where the numbers cross one value, and here we see gears with real edges.

5. **Move the value**

   At 40 the skin lies on the housing and hides everything inside. At 220 only the two shafts are left. So the value decides which part you see.

6. **Draw a transparency curve**

   Back to volume rendering. This curve says how solid each number looks, low numbers left, high ones right. Click to add a point and pull it down, and the housing fades.

7. **The gears come out**

   Now the housing is almost clear, and the gears stay solid. Linear brings the straight line back.

8. **Which view for what**

   Look for something bright with maximum intensity, take the isosurface for shape, and use the curve when two materials should show together.
