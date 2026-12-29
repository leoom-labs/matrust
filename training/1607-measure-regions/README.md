# Count and measure objects

Get the number, area and shape of every object in a mask.

[Watch the video](https://matrust.dev/course/1607-measure-regions/) (1:17)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **From a picture to numbers**

   We have a mask of the plate. It still holds everything bright, the bolts and a few other things. To find out what is what, we measure.

2. **Every region gets a row**

   The app finds 15 connected regions, and lists the area of each one, in pixels.

3. **Sort by area**

   One click on the heading sorts the list. At the small end are three specks of 74 to 80 pixels. No bolt is that small.

4. **The largest one isn't a bolt**

   Another click, and the largest comes first, with almost twice the area of the next. Select its row in the table, and the picture shows what it is. That's the name plate.

5. **The rest are bolts**

   Two more clicks sort from small to large again. Scroll past the specks, and eleven regions lie close together, all around 3270 pixels. So this plate has eleven bolts, and it should have twelve.

6. **Find the gap**

   The mask shows where the bolt is missing, the second place in the bottom row. Nobody has to search the photo for it.

7. **Area isn't everything**

   A name plate as small as a bolt would fool us, so we need a second number. Eccentricity describes the shape. A circle has 0, and a long thin object comes close to 1. The bolts stay near 0.1, the name plate has 0.9.
