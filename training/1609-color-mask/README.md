# Select one colour

Find the red marker on a photo with hue and saturation.

[Watch the video](https://matrust.dev/course/1609-color-mask/) (1:15)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Somebody marked this plate**

   Photo eleven has marks from a red pen, an arrow with a dash, and a stroke near the edge. We want a program to find such marks by their colour.

2. **Three numbers that make sense**

   A photo stores red, green and blue for every pixel. HSV describes the same colour differently: hue is the kind of colour, saturation says how strong it is, and value how bright.

3. **Hue runs in a circle**

   Hue goes from 0 to 1, and both ends are red. So start at 0.95, and stop at 0.05. The range runs across zero.

4. **Red, but too much of it**

   The marker is selected, but small specks came with it, around the bolts and along the edge of the plate. They're almost grey, and the hue of a grey pixel can be anything.

5. **Ask for a strong colour**

   Now raise the smallest saturation to 0.5. The grey pixels drop out, and only the marker is left.

6. **Read the numbers**

   That's 10982 pixels, about one percent of the photo.

7. **Look at the mask**

   The button Mask shows the selection in black and white only, the arrow, the dash and the stroke. Choose the hue first, then raise the saturation until the rest is gone.
