# Cut an object out of an image

Turn a photo into a mask that holds only the bright metal.

[Watch the video](https://matrust.dev/course/1603-segment/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The bolts have to stand alone**

   To count bolts, a program must first know which pixels belong to them. This is the cropped plate, and the bolts are clearly brighter than the paint. That difference is all we need.

2. **Set a threshold**

   The app works in steps, so add one, and take the Otsu threshold. A threshold is one brightness value, and only brighter pixels get in. Otsu's method finds a good value from the histogram by itself.

3. **The colour is the mask**

   Everything tinted is now part of the mask, a second image that knows only yes and no. It has 86 separate regions, though, and most of them are dust.

4. **Fill the holes**

   Look closely: there are dark lines inside the bolt heads. Fill holes closes every gap that has metal all around it.

5. **Remove the dust**

   The next step drops every region with fewer than 50 pixels. A bolt has more than 3000, so it's safe. Now 15 regions are left.

6. **Look at the mask alone**

   Mask only shows it in black and white. You'll find eleven bolts and one gap, but also the name plate and three small spots. We'll sort those out when we measure the regions.

7. **Keep the mask**

   Export sends the mask to the Workspace. Under a clear name it goes into the project, and every later step can start from it.
