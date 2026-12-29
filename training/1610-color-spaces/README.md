# Choose the right colour space

Compare RGB and HSV on photos with and without a red marker.

[Watch the video](https://matrust.dev/course/1610-color-spaces/) (1:26)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One rule for every photo**

   The limits for the marker must work on every photo we have. A colour space is a way to describe colour with numbers, and it matters which one we take.

2. **Red isn't enough**

   In RGB you'd ask for a lot of red. But a minimum of 0.7 also selects the bright ground and the bolts, because light colours contain plenty of red too.

3. **A better rule in RGB**

   Lower it to 0.6, and allow no more than 0.45 of green. That looks right.

4. **Test it on another photo**

   Photo seven has two patches of rust, but no marker at all. Yet the same limits select the rust, about 23,000 pixels.

5. **The same test in HSV**

   Switch to HSV, and set hue from 0.95 to 0.05 again, and saturation from 0.5, as we did for photo eleven. Zero pixels, which is the right answer here. Rust is orange, so its hue lies outside our range.

6. **Turn the limits into a function**

   Generate script writes the limits into a function. I'll name the file red_marker, and that's also how we call it.

7. **Use it on any photo**

   It takes a photo and returns the mask, and sum counts the pixels in it. On photo eleven it finds all 10982. So test every rule on a second photo too, one where it should find nothing. And on this one, it finds none.
