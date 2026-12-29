# Select an area by clicking

Mark a rust patch with one click and find the right tolerance.

[Watch the video](https://matrust.dev/course/1604-flood-fill/) (1:33)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **How much of the plate is rusty?**

   Photo seven shows rust, a large patch between two bolts and a small one further up. We want both as a mask, so the project knows how much steel is affected.

2. **Pick the colour that shows it best**

   Rust is orange, and orange contains very little blue. So take only the blue numbers of the photo, the third layer. The painted plate has plenty of blue.

3. **Now the rust is dark**

   Open the Image Segmenter and choose the new variable, blue, from the list. It looks like a grey image, and the rust stands out clearly.

4. **Add a flood fill**

   A flood fill starts at one point and spreads to every neighbour that looks alike. It asks for that point, so click into the rust, and most of the patch is selected at once.

5. **Too much tolerance spills over**

   The tolerance says how different a neighbour may be. At 0.1 some dark grains stay out. With 0.4 the fill runs across the whole plate.

6. **Find the value in between**

   0.2 takes the patch with all its grains and stops at the paint.

7. **Add the second patch**

   Add one more flood fill with the same tolerance, and click into the small patch. The two areas are joined in one mask, almost three percent of the photo.

8. **Save the rust mask**

   Export it to the Workspace, where it becomes a variable, and save it under a clear name, here rust-mask. If a click ever selects everything, lower the tolerance first.
