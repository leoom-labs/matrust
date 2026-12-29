# Slice a volume

Cut a scan with three planes and measure a worn tooth.

[Watch the video](https://matrust.dev/course/1709-volume-slices/) (1:13)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One tooth looks short**

   In the scan of the gear box one tooth looks shorter than the others. To measure it, we cut the scan open.

2. **Tell the viewer the size**

   One voxel of this scan is half a millimetre wide. So 0.5 goes into all three fields. If the numbers differ, a round gear turns into an egg.

3. **Cut with three planes**

   Choose Slice planes. Three cuts go through the block, one from above and two from the sides.

4. **Every plane has a slider**

   On the right you see the same three cuts flat. XY is the one from above.

5. **Move one plane**

   At slice 20 we're below the gears and see only the shafts. At 32 we're in the middle of the large gear.

6. **There is the worn tooth**

   It sits at the lower right, and its tip is missing.

7. **Measure both teeth**

   The first line finds the gears in this slice, with distance and angle from the shaft. Then we take the farthest point of a good tooth and of the worn one.

8. **Two millimetres are gone**

   The good tooth reaches almost 18 millimetres, the worn one not even 16. With voxels of half a millimetre that's a clear result, and the gear has to be replaced.
