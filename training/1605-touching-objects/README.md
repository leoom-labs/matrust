# Separate objects that touch

Split two washers that a mask counts as one.

[Watch the video](https://matrust.dev/course/1605-touching-objects/) (1:15)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two washers, one region**

   Photo nine shows another kind of plate, with four bolts. Somebody left two washers on it, and they touch.

2. **The count is wrong**

   The usual steps have made a mask: threshold, clear the border, remove the dust. It has five regions, because the program takes the two washers for one object. Six would be right.

3. **Fill the holes first**

   Fill holes closes the openings, so each washer becomes a full disk. The next step needs that, since it looks for the middle of every object.

4. **Split with a watershed**

   Think of every object as a pond that is deepest in its middle. Water rises in all the ponds, and where two of them would meet, a wall goes up. That wall is called a watershed.

5. **A thin line divides them**

   The wall stands exactly where the washers touch. Now there are six regions.

6. **Export the mask**

   Export the mask to the Workspace, where commands can work with it.

7. **Check it with numbers**

   The command regionprops measures every region, here its area, and gives one number for each. The two large ones differ by less than one percent, as they should for equal washers.

8. **Know when it works**

   A watershed is good at round things that touch. Long or ragged shapes often break into pieces, so look at the count before and after.
